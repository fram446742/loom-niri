//! One entry point for the Loom tools.
//!
//! Each companion keeps its own crate and binary; this command only selects one
//! by name, so the individual CLIs can still be installed and used on their own.
//! The small helpers ship inside this binary as built-in subcommands, which take
//! precedence over any same-named program on PATH.

mod auto_hdr;
mod auto_hdr_pick;
mod brightness;
mod client;
mod doctor;

use std::ffi::OsString;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

struct Tool {
    name: &'static str,
    aliases: &'static [&'static str],
    binary: &'static str,
    /// Cargo manifest for source checkouts; `None` for built-in subcommands.
    manifest: Option<&'static str>,
    summary: &'static str,
    category: &'static str,
}

#[derive(Clone, Copy)]
enum Builtin {
    Brightness,
    AutoHdr,
    AutoHdrPick,
    Doctor,
}

fn builtin(tool: &Tool) -> Option<Builtin> {
    Some(match tool.name {
        "brightness" => Builtin::Brightness,
        "auto-hdr" => Builtin::AutoHdr,
        "auto-hdr-pick" => Builtin::AutoHdrPick,
        "doctor" => Builtin::Doctor,
        _ => return None,
    })
}

const TOOLS: &[Tool] = &[
    Tool {
        name: "companion",
        aliases: &["automation"],
        binary: "loom-companion",
        manifest: Some("loom-companion/Cargo.toml"),
        summary: "Automation, staging, scratchpads, rules and window marks",
        category: "Windows & automation",
    },
    Tool {
        name: "companion-daemon",
        aliases: &[],
        binary: "loom-companion-daemon",
        manifest: Some("loom-companion/Cargo.toml"),
        summary: "Run the companion automation daemon in the foreground",
        category: "Windows & automation",
    },
    Tool {
        name: "monitor",
        aliases: &["outputs", "displays"],
        binary: "loom-monitor",
        manifest: Some("loom-monitor/Cargo.toml"),
        summary: "Output profiles, rules and safe apply/rollback",
        category: "Display & HDR",
    },
    Tool {
        name: "brightness",
        aliases: &[],
        binary: "loom-brightness",
        manifest: None,
        summary: "Brightness keys: DDC in SDR, software reference luminance in HDR",
        category: "Display & HDR",
    },
    Tool {
        name: "auto-hdr",
        aliases: &["gamescope-hdr"],
        binary: "loom-auto-hdr",
        manifest: None,
        summary: "Run a command under gamescope SDR->HDR inverse tone mapping",
        category: "Display & HDR",
    },
    Tool {
        name: "auto-hdr-pick",
        aliases: &["pick-hdr"],
        binary: "loom-auto-hdr-pick",
        manifest: None,
        summary: "Pick a window or remove an app from per-application Auto HDR",
        category: "Display & HDR",
    },
    Tool {
        name: "shot",
        aliases: &["screenshot", "capture"],
        binary: "loom-shot",
        manifest: Some("loom-shot/Cargo.toml"),
        summary: "Capture, recording, annotations, OCR and pins",
        category: "Capture",
    },
    Tool {
        name: "session",
        aliases: &["sessions"],
        binary: "loom-session",
        manifest: Some("loom-session/Cargo.toml"),
        summary: "Save and restore work contexts",
        category: "Sessions",
    },
    Tool {
        name: "wallpaper",
        aliases: &[],
        binary: "loom-wallpaper",
        manifest: Some("loom-wallpaper/Cargo.toml"),
        summary: "Scenes and per-workspace wallpapers",
        category: "Desktop",
    },
    Tool {
        name: "sidepanels",
        aliases: &["panels"],
        binary: "loom-sidepanels",
        manifest: Some("loom-sidepanels/Cargo.toml"),
        summary: "Layer-shell utility panel with workspaces and quick actions",
        category: "Desktop",
    },
    Tool {
        name: "sidepanels-stack",
        aliases: &["stack"],
        binary: "loom-sidepanels-stack",
        manifest: Some("loom-sidepanels/stack/Cargo.toml"),
        summary: "Floating left/right window stacks (the niri-sidepanels workflow)",
        category: "Desktop",
    },
    Tool {
        name: "audio",
        aliases: &["sound"],
        binary: "loom-audio",
        manifest: Some("loom-audio/Cargo.toml"),
        summary: "PipeWire routing by application and window",
        category: "Desktop",
    },
    Tool {
        name: "settings",
        aliases: &["gui", "config-gui"],
        binary: "loom-settings",
        manifest: Some("loom-settings/Cargo.toml"),
        summary: "Graphical settings",
        category: "Configuration",
    },
    Tool {
        name: "settingsctl",
        aliases: &["config", "settings-cli"],
        binary: "loom-settingsctl",
        manifest: Some("loom-settings/Cargo.toml"),
        summary: "Read, validate and patch the Loom config from the terminal",
        category: "Configuration",
    },
    Tool {
        name: "portal",
        aliases: &[],
        binary: "loom-portal",
        manifest: Some("loom-portal/Cargo.toml"),
        summary: "Desktop portal backend",
        category: "Portal",
    },
    Tool {
        name: "portal-picker",
        aliases: &[],
        binary: "loom-portal-picker",
        manifest: Some("loom-portal/Cargo.toml"),
        summary: "Portal selection UI",
        category: "Portal",
    },
    Tool {
        name: "doctor",
        aliases: &["health", "check"],
        binary: "loom-doctor",
        manifest: None,
        summary: "Check compositor, config, tools, HDR, services and portal health",
        category: "Diagnostics",
    },
    Tool {
        name: "tui",
        aliases: &["dashboard"],
        binary: "loom-tui",
        manifest: Some("loom-tui/Cargo.toml"),
        summary: "Dashboard for outputs, workspaces and windows",
        category: "Dashboard",
    },
];

fn find_tool(name: &str) -> Option<&'static Tool> {
    TOOLS
        .iter()
        .find(|tool| tool.name == name || tool.aliases.contains(&name))
}

fn binary_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// `command -v`, including absolute paths and anything on PATH.
pub(crate) fn have(program: &str) -> bool {
    if program.contains('/') {
        is_executable(Path::new(program))
    } else {
        binary_on_path(program).is_some()
    }
}

/// A tool is available when its installed binary is on PATH, its Cargo manifest is
/// present in a checkout, or it is built into this binary. Installed packages only
/// have the first case for Rust tools; built-ins always resolve.
fn tool_available(tool: &Tool) -> bool {
    builtin(tool).is_some()
        || binary_on_path(tool.binary).is_some()
        || tool
            .manifest
            .is_some_and(|manifest| repo_path(manifest).is_file())
}

fn usage() -> String {
    let mut text = String::from(
        "Loom tools\n\n\
         Usage: loomctl <tool> [args...]\n\
         \x20      loomctl help [tool]        (aliases: -h, --help)\n\
         \x20      loomctl search <term>\n\
         \x20      loomctl completions <bash|zsh|fish>\n\
         \x20      loomctl list [--all]       (aliases: --list, --list-all)\n\
         \x20      loomctl version            (aliases: -V, --version)\n\n\
         Commands:\n\
         \x20 help [tool]          Show this help, or a tool's own help\n\
         \x20 search <term>        Search tool names, aliases, summaries and categories\n\
         \x20 completions <shell>  Print shell completions (bash, zsh or fish)\n\
         \x20 list [--all|-a]      List the available tools\n\
         \x20 version              Print the version\n\
         \x20 <tool>               Run a Loom tool (see the groups below)\n\n",
    );
    let installed: Vec<&Tool> = TOOLS.iter().filter(|tool| tool_available(tool)).collect();
    let mut categories: Vec<&str> = installed.iter().map(|tool| tool.category).collect();
    categories.sort_unstable();
    categories.dedup();
    for category in categories {
        text.push_str(category);
        text.push_str(":\n");
        let width = installed
            .iter()
            .filter(|tool| tool.category == category)
            .map(|tool| tool.name.len())
            .max()
            .unwrap_or(0);
        for tool in installed.iter().filter(|tool| tool.category == category) {
            text.push_str(&format!(
                "  {:<width$}  {}",
                tool.name,
                tool.summary,
                width = width
            ));
            if !tool.aliases.is_empty() {
                text.push_str(&format!(" (aliases: {})", tool.aliases.join(", ")));
            }
            text.push('\n');
        }
        text.push('\n');
    }
    text.push_str(
        "Examples:\n\
         \x20 loomctl shot record --codec h264\n\
         \x20 loomctl search audio\n\
         \x20 loomctl completions fish\n\
         \x20 loomctl list --all\n\n",
    );
    text.push_str("Run `loomctl <tool> --help` for that tool's own options.\n");
    text
}

fn search(term: &str) -> i32 {
    let term = term.to_ascii_lowercase();
    let mut found = false;
    for tool in TOOLS.iter().filter(|tool| tool_available(tool)) {
        let haystack = format!(
            "{} {} {} {}",
            tool.name,
            tool.aliases.join(" "),
            tool.summary,
            tool.category
        )
        .to_ascii_lowercase();
        if haystack.contains(&term) {
            found = true;
            println!("{:<18} {}", tool.name, tool.summary);
        }
    }
    if found { 0 } else { 1 }
}

fn repo_path(relative: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join(relative)
}

fn bare_help(tool: &Tool) -> bool {
    matches!(
        tool.name,
        "companion"
            | "monitor"
            | "shot"
            | "session"
            | "wallpaper"
            | "settingsctl"
            | "audio"
            | "sidepanels"
    )
}

fn run(tool: &Tool, args: &[OsString]) -> ! {
    if let Some(builtin) = builtin(tool) {
        let code = match builtin {
            Builtin::AutoHdr => auto_hdr::run(args),
            Builtin::Brightness => brightness::run(&string_args(args)),
            Builtin::AutoHdrPick => auto_hdr_pick::run(&string_args(args)),
            Builtin::Doctor => doctor::run(&string_args(args)),
        };
        exit(code);
    }
    exit(run_external(tool, args));
}

fn string_args(args: &[OsString]) -> Vec<String> {
    args.iter()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect()
}

fn run_external(tool: &Tool, args: &[OsString]) -> i32 {
    let mut args = args.to_vec();
    if args.is_empty() && bare_help(tool) {
        args.push(OsString::from("--help"));
    }
    let args = &args[..];
    match Command::new(tool.binary).args(args).status() {
        Ok(status) => return status.code().unwrap_or(1),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => {
            eprintln!("loomctl: cannot run {}: {err}", tool.binary);
            return 1;
        }
    }

    let Some(manifest) = tool.manifest else {
        eprintln!(
            "loomctl: {} is not installed and has no source fallback",
            tool.binary
        );
        return 127;
    };

    // Source checkouts do not put the companion workspaces on PATH, so fall
    // back to their manifests. Installed packages always take the branch above.
    let manifest = repo_path(manifest);
    if !manifest.is_file() {
        eprintln!("loomctl: {} is not installed", tool.binary);
        return 127;
    }

    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    match Command::new(cargo)
        .args(["run", "--quiet", "--manifest-path"])
        .arg(&manifest)
        .arg("--bin")
        .arg(tool.binary)
        .arg("--")
        .args(args)
        .status()
    {
        Ok(status) => status.code().unwrap_or(1),
        Err(err) => {
            eprintln!("loomctl: cannot start cargo for {}: {err}", tool.binary);
            1
        }
    }
}

fn command_names() -> Vec<String> {
    let mut names = Vec::new();
    for tool in TOOLS.iter().filter(|tool| tool_available(tool)) {
        names.push(tool.name.to_owned());
        names.extend(tool.aliases.iter().map(|alias| (*alias).to_owned()));
    }
    names.push("help".to_owned());
    names.push("search".to_owned());
    names.push("completions".to_owned());
    names.push("list".to_owned());
    names.push("version".to_owned());
    names
}

fn completions(shell: &str) -> i32 {
    match render_completions(shell) {
        Ok(text) => {
            print!("{text}");
            0
        }
        Err(message) => {
            eprintln!("{message}");
            2
        }
    }
}

/// Same shape as `packaging/completions/*`: commands plus top-level flags.
/// The packaged files are generated centrally; keep both lists in step when a
/// tool or alias is added.
fn render_completions(shell: &str) -> Result<String, String> {
    let names = command_names();
    let commands = names.join(" ");
    let options = ["--list", "--all", "--list-all", "--version", "--help"];
    match shell {
        "bash" => {
            let options = options.join(" ");
            Ok(format!(
                r#"_loomctl() {{
    local cur prev cmd
    COMPREPLY=()
    cur="${{COMP_WORDS[COMP_CWORD]}}"
    prev="${{COMP_WORDS[COMP_CWORD-1]}}"
    local commands="{commands}"
    local options="{options}"

    if [[ $cur == -* ]]; then
        COMPREPLY=($(compgen -W "$options" -- "$cur"))
        return 0
    fi
    if [[ $COMP_CWORD -eq 1 ]]; then
        COMPREPLY=($(compgen -W "$commands" -- "$cur"))
        return 0
    fi
    cmd="${{COMP_WORDS[1]}}"
    COMPREPLY=($(compgen -f -- "$cur"))
}}
complete -F _loomctl loomctl
"#
            ))
        }
        "fish" => {
            let mut text = String::from("complete -c loomctl -f\n");
            for option in options {
                text.push_str(&format!("complete -c loomctl -l {}\n", &option[2..]));
            }
            for name in &names {
                text.push_str(&format!(
                    "complete -c loomctl -n '__fish_use_subcommand' -a '{name}'\n"
                ));
            }
            Ok(text)
        }
        "zsh" => {
            let mut commands = String::new();
            for name in &names {
                commands.push_str(&format!("        '{name}'\n"));
            }
            Ok(format!(
                r#"#compdef loomctl
_loomctl() {{
    local -a commands
    commands=(
{commands}    )
    if (( CURRENT == 2 )); then
        _describe 'command' commands
    else
        _files
    fi
}}
_loomctl "$@"
"#
            ))
        }
        other => Err(format!(
            "loomctl: unsupported shell `{other}` (use bash, zsh or fish)"
        )),
    }
}

fn main() {
    let mut args = std::env::args_os();
    let _program = args.next();
    let Some(command) = args.next() else {
        print!("{}", usage());
        return;
    };

    let command = command.to_string_lossy();
    if command == "--help" || command == "-h" || command == "help" {
        if let Some(tool) = args.next() {
            let name = tool.to_string_lossy();
            if name == "--help" || name == "-h" {
                print!("{}", usage());
                return;
            }
            let Some(tool) = find_tool(&name) else {
                eprintln!("loomctl: unknown tool `{name}`");
                exit(2);
            };
            let mut help_args: Vec<OsString> = args.collect();
            help_args.insert(0, OsString::from("--help"));
            run(tool, &help_args);
        }
        print!("{}", usage());
        return;
    }
    if command == "--version" || command == "-V" || command == "version" {
        println!("loomctl {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    if command == "--list" || command == "list" || command == "--list-all" {
        let mut all = command == "--list-all";
        for arg in args {
            let arg = arg.to_string_lossy();
            match arg.as_ref() {
                "--all" | "-a" => all = true,
                "--help" | "-h" => {
                    print!("{}", usage());
                    return;
                }
                other => {
                    eprintln!("loomctl: unknown argument `{other}` for --list");
                    exit(2);
                }
            }
        }
        for tool in TOOLS {
            if all {
                if tool_available(tool) {
                    println!("{}", tool.name);
                } else {
                    println!("{} [not installed]", tool.name);
                }
            } else if tool_available(tool) {
                println!("{}", tool.name);
            }
        }
        return;
    }
    if command == "search" {
        let Some(term) = args.next() else {
            eprintln!("loomctl: search needs a term");
            exit(2);
        };
        let term = term.to_string_lossy();
        if term == "--help" || term == "-h" {
            print!("{}", usage());
            return;
        }
        if let Some(extra) = args.next() {
            if extra == "--help" || extra == "-h" {
                print!("{}", usage());
                return;
            }
            eprintln!("loomctl: search takes one term");
            exit(2);
        }
        exit(search(&term));
    }
    if command == "completions" {
        let Some(shell) = args.next() else {
            eprintln!("loomctl: completions needs a shell (bash, zsh or fish)");
            exit(2);
        };
        let shell = shell.to_string_lossy();
        if shell == "--help" || shell == "-h" {
            print!("{}", usage());
            return;
        }
        if let Some(extra) = args.next() {
            if extra == "--help" || extra == "-h" {
                print!("{}", usage());
                return;
            }
            eprintln!("loomctl: completions takes one shell");
            exit(2);
        }
        exit(completions(&shell));
    }

    let Some(tool) = find_tool(&command) else {
        eprintln!("loomctl: unknown tool `{command}`\n");
        eprint!("{}", usage());
        exit(2);
    };
    if !tool_available(tool) {
        eprintln!(
            "loomctl: {} is not installed (no `{}` on PATH)",
            tool.name, tool.binary
        );
        exit(127);
    }

    let rest: Vec<OsString> = args.collect();
    run(tool, &rest);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_visible_tool_resolves_to_its_binary() {
        assert_eq!(find_tool("shot").unwrap().binary, "loom-shot");
        assert_eq!(find_tool("companion").unwrap().binary, "loom-companion");
        assert_eq!(
            find_tool("companion-daemon").unwrap().binary,
            "loom-companion-daemon"
        );
        assert_eq!(find_tool("monitor").unwrap().binary, "loom-monitor");
        assert_eq!(
            find_tool("auto-hdr-pick").unwrap().binary,
            "loom-auto-hdr-pick"
        );
        // The compositor is the desktop itself, not a helper: `loomctl` never wraps or proxies it.
        assert!(find_tool("niri").is_none());
        assert!(find_tool("loom-niri").is_none());
    }

    #[test]
    fn helpers_are_built_in_and_always_available() {
        for name in ["brightness", "auto-hdr", "auto-hdr-pick", "doctor"] {
            let tool = find_tool(name).unwrap();
            assert!(builtin(tool).is_some(), "{name} is not a built-in");
            assert!(tool_available(tool), "{name} is not available");
            assert!(tool.manifest.is_none(), "{name} has a manifest fallback");
        }
    }

    #[test]
    fn aliases_resolve() {
        assert_eq!(find_tool("config").unwrap().binary, "loom-settingsctl");
        assert_eq!(find_tool("outputs").unwrap().binary, "loom-monitor");
        assert_eq!(find_tool("pick-hdr").unwrap().binary, "loom-auto-hdr-pick");
    }

    #[test]
    fn usage_lists_every_tool_and_category() {
        let text = usage();
        for tool in TOOLS {
            assert!(text.contains(tool.name), "missing {}", tool.name);
            assert!(
                text.contains(tool.category),
                "missing category {}",
                tool.category
            );
        }
    }

    #[test]
    fn usage_lists_every_alias_and_helper() {
        let text = usage();
        for tool in TOOLS {
            for alias in tool.aliases {
                assert!(text.contains(alias), "missing alias {alias}");
            }
        }
        for helper in ["help", "search", "completions", "list", "version"] {
            assert!(text.contains(helper), "missing helper {helper}");
        }
    }

    #[test]
    fn completions_include_command_words() {
        let names = command_names();
        for name in ["help", "search", "completions", "list", "version"] {
            assert!(names.iter().any(|entry| entry == name), "missing {name}");
        }
    }

    #[test]
    fn completions_include_tools_aliases_and_top_level_flags() {
        let bash = render_completions("bash").unwrap();
        assert!(bash.contains("auto-hdr-pick"));
        assert!(bash.contains("pick-hdr"));
        assert!(bash.contains("help"));
        assert!(bash.contains("--list-all"));
        assert!(render_completions("nope").is_err());
    }
}
