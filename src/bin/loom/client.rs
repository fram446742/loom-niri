//! Compositor client and socket selection shared by the built-in helpers.

use std::process::{Command, Stdio};

use serde_json::Value;

use crate::have;

/// Sets `NIRI_SOCKET` from the shared discovery when the shell did not inherit
/// it, so the CLI clients can reach the running compositor.
pub(crate) fn ensure_socket_env() {
    if std::env::var_os("NIRI_SOCKET").is_some_and(|value| !value.is_empty())
        || std::env::var_os("LOOM_NIRI_SOCKET").is_some_and(|value| !value.is_empty())
    {
        return;
    }
    if let Some(path) = loom_state::default_socket_path() {
        // SAFETY: called at startup before the helper spawns threads.
        unsafe { std::env::set_var("NIRI_SOCKET", path) };
    }
}

/// Prefer a client that reports Loom's HDR output fields. Upstream niri
/// serialises them as null (no `hdr_mode` key), which would send every press
/// down the DDC path.
pub(crate) fn resolve_client() -> (String, Option<String>) {
    ensure_socket_env();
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
pub(crate) fn reports_hdr_mode(json: &str) -> bool {
    let Ok(Value::Object(outputs)) = serde_json::from_str(json) else {
        return false;
    };
    outputs.values().any(|output| {
        output
            .as_object()
            .is_some_and(|fields| fields.contains_key("hdr_mode"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_niri_outputs_have_no_hdr_mode() {
        let upstream =
            r#"{"DP-1":{"name":"DP-1","hdr_active":null,"hdr_reference_luminance":null}}"#;
        assert!(!reports_hdr_mode(upstream));
        let loom = r#"{"DP-1":{"name":"DP-1","hdr_active":false,"hdr_mode":"auto","hdr_reference_luminance":300}}"#;
        assert!(reports_hdr_mode(loom));
        assert!(!reports_hdr_mode("not json"));
    }
}
