//! `loomctl auto-hdr`: launch an SDR application under gamescope's inverse tone mapping.
//!
//! Loom itself does not synthesize HDR from SDR content. gamescope implements the
//! SDR->HDR inverse tone mapping; run the client inside it so the host sees an
//! HDR-tagged surface, which Loom's hybrid/on mode can present.

use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::process::Command;

pub fn run(args: &[OsString]) -> i32 {
    if args.len() == 1 && matches!(args[0].to_str(), Some("-h" | "--help")) {
        println!("usage: loomctl auto-hdr COMMAND [ARGS...]");
        return 0;
    }
    if args.is_empty() {
        eprintln!("usage: loomctl auto-hdr COMMAND [ARGS...]");
        return 2;
    }

    let sdr_nits = env_or("LOOM_ITM_SDR_NITS", "100");
    let target_nits = env_or("LOOM_ITM_TARGET_NITS", "1000");

    let error = Command::new("gamescope")
        .args([
            "--hdr-enabled",
            "--hdr-itm-enabled",
            "--hdr-itm-sdr-nits",
            &sdr_nits,
            "--hdr-itm-target-nits",
            &target_nits,
            "--",
        ])
        .args(args)
        .exec();
    eprintln!("loomctl auto-hdr: cannot run gamescope: {error}");
    1
}

fn env_or(name: &str, default: &str) -> String {
    std::env::var(name)
        .ok()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| default.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_command_is_a_usage_error() {
        assert_eq!(run(&[]), 2);
    }

    #[test]
    fn help_is_not_executed() {
        assert_eq!(run(&[OsString::from("--help")]), 0);
    }
}
