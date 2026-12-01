//! `loom brightness`: software reference luminance while HDR is active, DDC in SDR.
//!
//! A monitor that locks DDC brightness in HDR mode (the AOC U27G4XM does) leaves
//! the compositor's reference luminance as the only control, and it lives behind
//! IPC: no ddcutil round trip, no connector commit, a few milliseconds. Reference
//! luminance only affects the blend space when the connector is actually signalling
//! PQ (`hdr_active`), so hybrid/auto outputs that are currently SDR still use DDC.

use std::process::{Command, Stdio};

use serde_json::Value;

use crate::have;

pub fn run(args: &[String]) -> i32 {
    if matches!(
        args.first().map(String::as_str),
        Some("-h" | "--help" | "help")
    ) {
        print_usage(false);
        return 0;
    }

    let direction = args
        .first()
        .filter(|arg| !arg.is_empty())
        .map(String::as_str)
        .unwrap_or("up");
    if direction != "up" && direction != "down" {
        print_usage(true);
        return 2;
    }
    let percent = args.get(1).map(|arg| parse_percent(arg)).unwrap_or(5);

    let (niri_bin, outputs) = resolve_client();
    let pick = outputs.as_deref().and_then(pick_output);

    if let Some(pick) = pick
        && (pick.active || pick.mode == "on")
    {
        let reference = hdr_reference(pick.reference, direction, percent, pick.peak);
        return Command::new(&niri_bin)
            .args(["msg", "output", &pick.output, "hdr", &pick.mode])
            .arg("--reference-luminance")
            .arg(reference.to_string())
            .status()
            .map(|status| status.code().unwrap_or(1))
            .unwrap_or(1);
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
            .args(noctalia_args(direction, percent))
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
            .args(ddcutil_args(direction, percent))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        return if ok { 0 } else { 1 };
    }
    0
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
    let text = "usage: loom brightness [up|down] [percent]\n  \
                up|down   direction (default up)\n  \
                percent   step in percent (default 5)\n";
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

/// Prefer a client that reports Loom's HDR output fields. Upstream niri serialises
/// them as null (no `hdr_mode` key), which would send every press down the DDC path.
fn resolve_client() -> (String, Option<String>) {
    let mut niri_bin = std::env::var("NIRI_BIN")
        .ok()
        .filter(|value| !value.is_empty());
    let mut outputs = niri_bin
        .as_deref()
        .and_then(outputs_json)
        .filter(|json| reports_hdr_mode(json));

    if outputs.is_none() {
        for candidate in ["loom-niri", "/usr/bin/loom-niri"] {
            if !have(candidate) {
                continue;
            }
            if let Some(json) = outputs_json(candidate) {
                niri_bin = Some(candidate.to_owned());
                outputs = Some(json);
                break;
            }
        }
    }

    (niri_bin.unwrap_or_else(|| "niri".to_owned()), outputs)
}

fn outputs_json(client: &str) -> Option<String> {
    let output = Command::new(client)
        .args(["msg", "--json", "outputs"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    (!text.trim().is_empty()).then_some(text)
}

/// jq `has("hdr_mode")`: true when the key exists even with a null value.
fn reports_hdr_mode(json: &str) -> bool {
    let Ok(Value::Object(outputs)) = serde_json::from_str(json) else {
        return false;
    };
    outputs.values().any(|output| {
        output
            .as_object()
            .is_some_and(|fields| fields.contains_key("hdr_mode"))
    })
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
    fn upstream_niri_outputs_have_no_hdr_mode() {
        let upstream =
            r#"{"DP-1":{"name":"DP-1","hdr_active":null,"hdr_reference_luminance":null}}"#;
        assert!(!reports_hdr_mode(upstream));
        let loom = r#"{"DP-1":{"name":"DP-1","hdr_active":false,"hdr_mode":"auto","hdr_reference_luminance":300}}"#;
        assert!(reports_hdr_mode(loom));
        assert!(!reports_hdr_mode("not json"));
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
