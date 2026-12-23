//! `loomctl brightness`: software reference luminance while HDR is active, DDC in SDR.
//!
//! A monitor that locks DDC brightness in HDR mode (the AOC U27G4XM does) leaves
//! the compositor's reference luminance as the only control, and it lives behind
//! IPC: no ddcutil round trip, no connector commit, a few milliseconds. Reference
//! luminance only affects the blend space when the connector is actually signalling
//! PQ (`hdr_active`), so hybrid/auto outputs that are currently SDR still use DDC.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::Value;

use crate::have;

/// Repeated presses inside this window only move the luminance, not the OSD.
const OSD_WINDOW_MS: u128 = 150;

struct BrightnessArgs {
    direction: String,
    percent: u64,
    osd: bool,
}

/// Drops every `--no-osd` (wherever it sits) and keeps the positional rules:
/// first positional is the direction, second the percent step.
fn parse_args(args: &[String]) -> BrightnessArgs {
    let osd = !args.iter().any(|arg| arg == "--no-osd");
    let positional: Vec<&String> = args.iter().filter(|arg| *arg != "--no-osd").collect();
    let direction = positional
        .first()
        .filter(|arg| !arg.is_empty())
        .map(|arg| arg.as_str())
        .unwrap_or("up")
        .to_owned();
    let percent = positional.get(1).map(|arg| parse_percent(arg)).unwrap_or(5);
    BrightnessArgs {
        direction,
        percent,
        osd,
    }
}

pub fn run(args: &[String]) -> i32 {
    let args = parse_args(args);
    if matches!(args.direction.as_str(), "-h" | "--help" | "help") {
        print_usage(false);
        return 0;
    }
    if args.direction != "up" && args.direction != "down" {
        print_usage(true);
        return 2;
    }

    let (niri_bin, outputs) = crate::client::resolve_client();
    let pick = outputs.as_deref().and_then(pick_output);

    if let Some(pick) = pick
        && (pick.active || pick.mode == "on")
    {
        let reference = hdr_reference(pick.reference, &args.direction, args.percent, pick.peak);
        let status = Command::new(&niri_bin)
            .args(["msg", "output", &pick.output, "hdr", &pick.mode])
            .arg("--reference-luminance")
            .arg(reference.to_string())
            .status()
            .map(|status| status.code().unwrap_or(1))
            .unwrap_or(1);
        // Only mirror a luminance change that actually happened, and only in HDR:
        // that is the one place where the reference is the whole brightness control.
        if status == 0 && should_show_osd(args.osd, true) && have("noctalia") && throttle_osd() {
            let percent = reference_percent(reference, pick.peak);
            show_osd(&osd_text(reference, pick.peak), percent);
        }
        return status;
    }

    // SDR: the panel's DDC brightness. Noctalia's daemon owns it and answers over
    // IPC in ~15 ms, so go through it: a bare ddcutil read between its writes makes
    // the panel drop roughly one in ten transactions, and its cached level stays in
    // sync this way. ddcutil is the fallback when Noctalia is not running. Neither
    // can move the panel while it is locked in HDR, which is why the HDR branch
    // above never gets here.
    //
    // shortcut: Noctalia caches the level, so a change made outside it (the
    // monitor's own OSD) makes the first press jump; read the panel and write
    // absolute values if that matters.
    if have("noctalia") {
        let ok = Command::new("noctalia")
            .args(noctalia_args(&args.direction, args.percent))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if ok {
            return 0;
        }
    }
    if have("ddcutil") {
        // No read to clamp against: --noverify keeps this one write to ~0.2 s and
        // the monitor clamps the relative step to 0-100 itself.
        let ok = Command::new("ddcutil")
            .args(ddcutil_args(&args.direction, args.percent))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        return if ok { 0 } else { 1 };
    }
    eprintln!(
        "loomctl brightness: no HDR output and neither noctalia nor ddcutil handled the request"
    );
    1
}

/// HDR scales the reference luminance by the percent, then clamps the result to
/// 50 cd/m² and the sink's effective peak (1000 when the EDID/config peak is unknown
/// or implausibly small).
fn hdr_reference(reference: f64, direction: &str, percent: u64, peak: Option<f64>) -> i64 {
    let delta = reference * percent as f64 / 100.0;
    let value = if direction == "up" {
        reference + delta
    } else {
        reference - delta
    };
    let max = peak.filter(|peak| *peak > 50.0).unwrap_or(1000.0);
    value.trunc().clamp(50.0, max) as i64
}

/// Reference luminance as a percentage of the sink peak, with the same
/// conservative 1000 cd/m² ceiling `hdr_reference` uses when the peak is unknown.
fn reference_percent(reference: i64, peak: Option<f64>) -> u8 {
    let peak = peak.filter(|peak| *peak > 50.0).unwrap_or(1000.0);
    (reference as f64 / peak * 100.0).round().clamp(0.0, 100.0) as u8
}

fn osd_text(reference: i64, peak: Option<f64>) -> String {
    format!("{reference} nits ({}%)", reference_percent(reference, peak))
}

fn throttle_allows(now_ms: u128, last_ms: Option<u128>, window_ms: u128) -> bool {
    match last_ms {
        None => true,
        Some(last) => now_ms.saturating_sub(last) >= window_ms,
    }
}

fn should_show_osd(osd: bool, hdr_active: bool) -> bool {
    osd && hdr_active
}

fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_millis())
        .unwrap_or(0)
}

/// tmpfs only: the stamp is ephemeral state in the runtime dir, never on disk.
fn osd_stamp_path() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(|dir| PathBuf::from(dir).join("loom").join("brightness-osd.stamp"))
}

/// True when the OSD may show now; records the press when it does. Without a
/// runtime dir there is nowhere to throttle, so every press shows.
fn throttle_osd() -> bool {
    let Some(path) = osd_stamp_path() else {
        return true;
    };
    let now = now_ms();
    let last = std::fs::read_to_string(&path)
        .ok()
        .and_then(|text| text.trim().parse::<u128>().ok());
    if !throttle_allows(now, last, OSD_WINDOW_MS) {
        return false;
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(&path, now.to_string());
    true
}

/// Noctalia renders the arbitrary text; the native slider is the fallback and
/// only knows the percentage.
fn show_osd(text: &str, percent: u8) {
    let shown = Command::new("noctalia")
        .args(["msg", "osd-show", "brightness", text])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    if !shown {
        let _ = Command::new("noctalia")
            .args(["msg", "brightness-osd", &format!("{percent}%")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn noctalia_args(direction: &str, percent: u64) -> [String; 3] {
    [
        "msg".to_owned(),
        format!("brightness-{direction}"),
        percent.to_string(),
    ]
}

fn ddcutil_args(direction: &str, percent: u64) -> [String; 7] {
    let sign = if direction == "up" { "+" } else { "-" };
    [
        "--sleep-multiplier".to_owned(),
        "0.1".to_owned(),
        "--noverify".to_owned(),
        "setvcp".to_owned(),
        "10".to_owned(),
        format!("{sign}{percent}"),
        "--brief".to_owned(),
    ]
}

fn print_usage(to_stderr: bool) {
    let text = "usage: loomctl brightness [up|down] [percent] [--no-osd]\n  \
                up|down   direction (default up)\n  \
                percent   step in percent (default 5)\n  \
                --no-osd  do not show the HDR brightness OSD\n";
    if to_stderr {
        eprint!("{text}");
    } else {
        print!("{text}");
    }
}

/// Percent step: default 5, clamped to 1..=100; non-numeric and 0 use the default.
fn parse_percent(step: &str) -> u64 {
    if step.is_empty() || !step.bytes().all(|byte| byte.is_ascii_digit()) {
        return 5;
    }
    match step.parse::<u64>() {
        Ok(value) if value > 0 => value.min(100),
        _ => 5,
    }
}

struct Pick {
    output: String,
    active: bool,
    mode: String,
    reference: f64,
    peak: Option<f64>,
}

/// jq priority: `hdr_active == true`, then `hdr_mode == "on"`, then the first output.
fn pick_output(json: &str) -> Option<Pick> {
    let Value::Object(outputs) = serde_json::from_str(json).ok()? else {
        return None;
    };
    let active = outputs
        .iter()
        .find(|(_, output)| output.get("hdr_active").and_then(Value::as_bool) == Some(true))
        .or_else(|| {
            outputs
                .iter()
                .find(|(_, output)| output.get("hdr_mode").and_then(Value::as_str) == Some("on"))
        })
        .or_else(|| outputs.iter().next());
    let (output, value) = active?;
    Some(Pick {
        output: output.clone(),
        active: value
            .get("hdr_active")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        mode: value
            .get("hdr_mode")
            .and_then(Value::as_str)
            .unwrap_or("auto")
            .to_owned(),
        reference: value
            .get("hdr_reference_luminance")
            .and_then(Value::as_f64)
            .unwrap_or(203.0),
        peak: value.get("hdr_peak_luminance").and_then(Value::as_f64),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_defaults_to_five_and_clamps_to_one_hundred() {
        assert_eq!(parse_percent("20"), 20);
        assert_eq!(parse_percent("150"), 100);
        assert_eq!(parse_percent("0"), 5);
        assert_eq!(parse_percent(""), 5);
        assert_eq!(parse_percent("abc"), 5);
        assert_eq!(parse_percent("-5"), 5);
        assert_eq!(parse_percent("+5"), 5);
        assert_eq!(parse_percent("007"), 7);
    }

    #[test]
    fn hdr_reference_scales_by_percent_then_clamps() {
        assert_eq!(hdr_reference(300.0, "up", 5, None), 315);
        assert_eq!(hdr_reference(300.0, "down", 5, None), 285);
        assert_eq!(hdr_reference(995.0, "up", 5, None), 1000);
        assert_eq!(hdr_reference(52.0, "down", 5, None), 50);
        assert_eq!(hdr_reference(300.0, "down", 100, None), 50);
    }

    #[test]
    fn hdr_reference_uses_the_sink_peak() {
        // The AOC reports ~1083 cd/m²: 1000 + 10% would reach 1100, held at the panel peak.
        assert_eq!(hdr_reference(1000.0, "up", 10, Some(1083.0)), 1083);
        assert_eq!(hdr_reference(1083.0, "up", 5, Some(1083.0)), 1083);
        assert_eq!(hdr_reference(480.0, "up", 5, Some(400.0)), 400);
        // No peak, or an implausible one, keeps the conservative 1000 ceiling.
        assert_eq!(hdr_reference(995.0, "up", 5, None), 1000);
        assert_eq!(hdr_reference(995.0, "up", 5, Some(0.0)), 1000);
        assert_eq!(hdr_reference(995.0, "up", 5, Some(40.0)), 1000);
        assert_eq!(hdr_reference(995.0, "up", 5, Some(50.0)), 1000);
    }

    #[test]
    fn sdr_commands_carry_the_explicit_step() {
        assert_eq!(
            noctalia_args("up", 20),
            ["msg", "brightness-up", "20"].map(str::to_owned)
        );
        assert_eq!(
            noctalia_args("down", 5),
            ["msg", "brightness-down", "5"].map(str::to_owned)
        );
        let up = ddcutil_args("up", 20);
        assert_eq!(up[4], "10");
        assert_eq!(up[5], "+20");
        let down = ddcutil_args("down", 15);
        assert_eq!(down[5], "-15");
    }

    #[test]
    fn osd_text_mixes_nits_and_peak_percent() {
        assert_eq!(osd_text(259, Some(1100.0)), "259 nits (24%)");
        assert_eq!(osd_text(1100, Some(1100.0)), "1100 nits (100%)");
        assert_eq!(osd_text(50, Some(1100.0)), "50 nits (5%)");
        // No peak, or an implausible one: the same 1000 ceiling hdr_reference uses.
        assert_eq!(osd_text(259, None), "259 nits (26%)");
        assert_eq!(osd_text(259, Some(0.0)), "259 nits (26%)");
    }

    #[test]
    fn throttle_allows_the_first_press_then_one_per_window() {
        assert!(throttle_allows(1000, None, 150));
        assert!(!throttle_allows(1100, Some(1000), 150));
        assert!(throttle_allows(1150, Some(1000), 150));
    }

    #[test]
    fn osd_only_fires_for_hdr_and_when_enabled() {
        assert!(should_show_osd(true, true));
        assert!(!should_show_osd(false, true));
        assert!(!should_show_osd(true, false));
        assert!(!should_show_osd(false, false));
    }

    #[test]
    fn parse_args_accepts_no_osd_anywhere_and_keeps_the_step() {
        let args = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(parse_args(&args(&["up"])).osd, true);
        assert_eq!(parse_args(&args(&["down", "--no-osd"])).osd, false);
        assert_eq!(parse_args(&args(&["--no-osd", "down", "20"])).osd, false);
        assert_eq!(parse_args(&args(&["--no-osd", "down", "20"])).percent, 20);
        assert_eq!(parse_args(&args(&["up", "20", "--no-osd"])).percent, 20);
    }

    #[test]
    fn pick_prefers_active_then_mode_on_then_first() {
        let json = r#"{
            "HDMI-A-1": {"hdr_active": false, "hdr_mode": "auto", "hdr_reference_luminance": 250},
            "DP-1": {"hdr_active": false, "hdr_mode": "on", "hdr_reference_luminance": 300},
            "DP-2": {"hdr_active": true, "hdr_mode": "hybrid", "hdr_reference_luminance": 320}
        }"#;
        let pick = pick_output(json).unwrap();
        assert_eq!(pick.output, "DP-2");
        assert!(pick.active);
        assert_eq!(pick.mode, "hybrid");
        assert_eq!(pick.reference, 320.0);

        let on_only = r#"{
            "A": {"hdr_active": false, "hdr_mode": "auto"},
            "B": {"hdr_active": false, "hdr_mode": "on", "hdr_reference_luminance": 400}
        }"#;
        let pick = pick_output(on_only).unwrap();
        assert_eq!(pick.output, "B");
        assert_eq!(pick.reference, 400.0);

        let fallback =
            r#"{"A": {"hdr_active": null, "hdr_mode": null, "hdr_reference_luminance": null}}"#;
        let pick = pick_output(fallback).unwrap();
        assert_eq!(pick.output, "A");
        assert!(!pick.active);
        assert_eq!(pick.mode, "auto");
        assert_eq!(pick.reference, 203.0);
    }
}
