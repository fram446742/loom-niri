//! Black-box coverage for the expanded model: every catalog entry writes and
//! clears, nested blocks appear in valid order, and edits preserve bytes.

use std::path::PathBuf;

use loom_settings::{
    Bind, CATALOG, Edit, Kind, Model, RuleKind, RuleSpec, StickyOrderEntry, StickyStripKind,
    add_preset_column_width, add_rule, add_startup, add_sticky_order_entry, binds, catalog_for,
    current, default_column_width, environment, export_model, find, import_model,
    move_sticky_order_entry, nodes, patch, patch_many, preset_column_widths, remove_bind,
    remove_preset_column_width, remove_rule, remove_startup, remove_sticky_order_entry, rules,
    save, set_bind, set_default_column_width, spawn_at_startup, sticky_order_entries, unified_diff,
    validate,
};

fn sample(kind: Kind, path: &str) -> String {
    match kind {
        Kind::Float { min, .. } => format!("{}", min.max(0.5)),
        Kind::Int { min, .. } => format!("{}", min.max(10)),
        Kind::Bool { .. } | Kind::Flag => "true".to_owned(),
        Kind::Text if path.ends_with("custom-shader.path") => "/dev/null".to_owned(),
        Kind::Text => "sample value".to_owned(),
        Kind::Choice(choices) => choices[0].to_owned(),
        Kind::Raw if path.ends_with("default-column-width") => "proportion 0.5".to_owned(),
        Kind::Raw if path.ends_with("preset-column-widths") => {
            "proportion 0.5, fixed 640".to_owned()
        }
        Kind::Raw if path.ends_with("preset-window-heights") => {
            "proportion 0.5, fixed 720".to_owned()
        }
        // Each raw row is a whole node header, and creation is validated by
        // the compositor parser, so the sample must fit the node it names.
        Kind::Raw if path.ends_with("geometry") => "x=0 y=0 width=100 height=100".to_owned(),
        Kind::Raw if path.ends_with("light") => {
            "enable=true spread=80 intensity=1 threshold=0.5".to_owned()
        }
        Kind::Raw if path.ends_with("gradient") => {
            "from=\"#101010\" to=\"#202020\" angle=45".to_owned()
        }
        Kind::Raw if path.ends_with("rainbow-ripple") => {
            "enable=true speed=1.0 strength=0.75 brightness=1.0".to_owned()
        }
        Kind::Raw if path.ends_with("length") => "total-proportion=0.5".to_owned(),
        Kind::Raw if path.ends_with("spring") => {
            "damping-ratio=1.0 stiffness=800 epsilon=0.0001".to_owned()
        }
        Kind::Raw if path.ends_with("scroll-factor") => "vertical=1.0 horizontal=-2.0".to_owned(),
        Kind::Raw if path.ends_with("calibration-matrix") => "1.0 0.0 0.0 0.0 1.0 0.0".to_owned(),
        Kind::Raw if path.ends_with("modeline") => {
            "173.00 1920 2048 2248 2576 1080 1083 1088 1120 \"-hsync\" \"+vsync\"".to_owned()
        }
        Kind::Raw if path.ends_with(".mode") => "\"1920x1080@60.000\"".to_owned(),
        Kind::Raw if path.rsplit('.').next() == Some("preset") => {
            "\"saturation\" amount=0.5".to_owned()
        }
        Kind::Raw if path.ends_with("warp-mouse-to-focus") => "mode=\"center-xy\"".to_owned(),
        Kind::Raw if path == "input.focus-follows-mouse" => {
            "outputs-only=true max-scroll-amount=\"50%\"".to_owned()
        }
        Kind::Raw if path == "grid-overview.focus-follows-mouse" => "min-distance=8".to_owned(),
        Kind::Raw if path == "overview.zoom-presets" => "0.5 0.25 0.1".to_owned(),
        Kind::Raw if path == "grid-overview.padding" => "80".to_owned(),
        Kind::Raw if path == "agent.hide-seat-from" => "\"seat0\" \"seat1\"".to_owned(),
        Kind::Raw if path.ends_with("sticky-strip.custom-order.match") => {
            "app-id=\"sample\" title=\"^sample$\"".to_owned()
        }
        Kind::Raw => "x=0 y=5".to_owned(),
        Kind::Multiline => "pass {\n    path \"/tmp/pass.frag\"\n}".to_owned(),
        Kind::OneOfInt(allowed) => allowed.first().copied().unwrap_or_default().to_string(),
        Kind::Repeatable => "sample value".to_owned(),
    }
}

fn edit_for(kind: Kind, path: &str, value: &str) -> Edit {
    match kind {
        Kind::Flag => Edit::flag(path, value != "false"),
        Kind::Raw => Edit::raw(path, value),
        Kind::Multiline => Edit::raw(path, value),
        Kind::Repeatable => Edit::new(path, value),
        Kind::Text | Kind::Choice(_) => Edit::string(path, value),
        _ => Edit::new(path, value),
    }
}

#[test]
fn every_catalog_setting_writes_reads_and_clears() {
    for spec in CATALOG {
        let value = sample(spec.kind, spec.path);
        let edit = edit_for(spec.kind, spec.path, &value);
        let patched = patch("", &edit).unwrap_or_else(|err| {
            panic!(
                "{} failed to write: {err}\n{patched}",
                spec.path,
                patched = ""
            )
        });
        let got = current(&patched, spec.path).unwrap();
        assert!(got.is_some(), "{} did not read back:\n{patched}", spec.path);
        if spec.kind == Kind::Raw && !spec.path.ends_with("preset-column-widths") {
            assert_eq!(
                got.as_deref().map(str::trim),
                Some(value.as_str()),
                "{} raw value",
                spec.path
            );
        }
        // Re-applying the same edit is a byte-identical no-op.
        assert_eq!(
            patch(&patched, &edit).unwrap(),
            patched,
            "{} is not idempotent",
            spec.path
        );
        if spec.kind == Kind::Flag {
            let cleared = patch(&patched, &Edit::flag(spec.path, false)).unwrap();
            assert_eq!(
                current(&cleared, spec.path).unwrap(),
                None,
                "{} did not clear",
                spec.path
            );
        }
    }
}

#[test]
fn argument_and_property_rows_keep_their_values() {
    let text = include_str!("fixtures/niri-maximal.kdl");
    for (path, expected, changed) in [
        (
            "gestures.hot-corners.top-right",
            "grid-overview",
            "overview",
        ),
        (
            "input.warp-mouse-to-focus",
            "mode=\"center-xy\"",
            "mode=\"center-xy-always\"",
        ),
        (
            "input.focus-follows-mouse",
            "outputs-only=true max-scroll-amount=\"50%\"",
            "outputs-only=false max-scroll-amount=\"0%\"",
        ),
    ] {
        let spec = find(text, path).unwrap_or_else(|| panic!("{path} is not catalogued"));
        let shown = current(text, path).unwrap().expect("the fixture sets it");
        assert_eq!(shown, expected, "{path} display value");

        // Writing back the displayed value is a byte-identical no-op, so an
        // edit never drops the argument or properties the fixture carries.
        let keep = edit_for(spec.kind, path, &shown);
        let written = patch(text, &keep).unwrap();
        assert_eq!(written, text, "{path} changed when re-written");

        // A different value is written and read back.
        let edit = edit_for(spec.kind, path, changed);
        let edited = patch(&written, &edit).unwrap();
        assert_eq!(current(&edited, path).unwrap().as_deref(), Some(changed));

        // Clearing removes the row, and writing it again restores it.
        let cleared = loom_settings::remove_key(&edited, path).unwrap();
        assert_eq!(current(&cleared, path).unwrap(), None);
        let restored = patch(&cleared, &edit).unwrap();
        assert_eq!(current(&restored, path).unwrap().as_deref(), Some(changed));
    }

    // Hot corners offer both actions rather than a bare flag.
    let corners = find(text, "gestures.hot-corners.top-right").unwrap();
    assert!(matches!(
        corners.kind,
        Kind::Choice(choices) if choices.contains(&"overview") && choices.contains(&"grid-overview")
    ));
}

#[test]
fn vrr_on_demand_survives_edits_and_never_creates_vrr_when_turned_off() {
    let path = "output \"eDP-1\".variable-refresh-rate.on-demand";
    let text = "output \"eDP-1\" {\n    variable-refresh-rate on-demand=true\n}\n";

    // The property is read from the node header and has a catalog row.
    assert_eq!(current(text, path).unwrap().as_deref(), Some("true"));
    assert!(
        find(text, path).is_some(),
        "the on-demand row is catalogued"
    );

    // Writing the other value keeps the node and only flips the property.
    let off = patch(text, &Edit::new(path, "false")).unwrap();
    assert_eq!(
        off,
        "output \"eDP-1\" {\n    variable-refresh-rate on-demand=false\n}\n"
    );
    assert_eq!(current(&off, path).unwrap().as_deref(), Some("false"));
    assert_eq!(patch(&off, &Edit::new(path, "true")).unwrap(), text);

    // A bare node means on-demand=false; enabling adds the property.
    let bare = "output \"eDP-1\" {\n    variable-refresh-rate\n}\n";
    assert_eq!(current(bare, path).unwrap().as_deref(), Some("false"));
    assert_eq!(patch(bare, &Edit::new(path, "false")).unwrap(), bare);
    assert_eq!(
        patch(bare, &Edit::new(path, "true")).unwrap(),
        "output \"eDP-1\" {\n    variable-refresh-rate on-demand=true\n}\n"
    );

    // Without a VRR node, turning on-demand off is a no-op: a bare node would
    // enable always-on VRR, the opposite of what the switch means.
    let empty = "output \"eDP-1\" {\n    scale 1.5\n}\n";
    assert_eq!(current(empty, path).unwrap(), None);
    assert_eq!(patch(empty, &Edit::new(path, "false")).unwrap(), empty);
    assert_eq!(
        patch(empty, &Edit::new(path, "true")).unwrap(),
        "output \"eDP-1\" {\n    scale 1.5\n    variable-refresh-rate on-demand=true\n}\n"
    );

    // Enabling the flag row on an existing node keeps on-demand.
    assert_eq!(
        patch(
            text,
            &Edit::flag("output \"eDP-1\".variable-refresh-rate", true)
        )
        .unwrap(),
        text,
        "enabling VRR must not drop on-demand"
    );
}

#[test]
fn every_output_setting_writes_reads_and_clears() {
    let text = "output \"eDP-1\" {\n    scale 1.5\n}\n";
    let settings: Vec<_> = catalog_for(text)
        .into_iter()
        .filter(|spec| spec.path.starts_with("output \"eDP-1\"."))
        .collect();
    assert!(settings.len() >= 18, "expected output coverage");
    for spec in settings {
        let value = sample(spec.kind, &spec.path);
        let edit = edit_for(spec.kind, &spec.path, &value);
        let patched = patch(text, &edit).unwrap();
        assert!(
            current(&patched, &spec.path).unwrap().is_some(),
            "{} did not read back:\n{patched}",
            spec.path
        );
        assert_eq!(
            patch(&patched, &edit).unwrap(),
            patched,
            "{} is not idempotent",
            spec.path
        );
        if spec.kind == Kind::Flag {
            let cleared = patch(&patched, &Edit::flag(spec.path.clone(), false)).unwrap();
            assert_eq!(current(&cleared, &spec.path).unwrap(), None);
        }
    }
}

#[test]
fn quoting_keeps_kdl_tokens_safe() {
    // Numbers and identifiers stay bare.
    assert_eq!(loom_settings::quote_if_needed("1.5"), "1.5");
    assert_eq!(loom_settings::quote_if_needed("-16"), "-16");
    assert_eq!(loom_settings::quote_if_needed("two-finger"), "two-finger");
    assert_eq!(
        loom_settings::quote_if_needed("ease-out-expo"),
        "ease-out-expo"
    );
    // Paths, colors, modes and anything with spaces are quoted.
    assert_eq!(
        loom_settings::quote_if_needed("~/Pictures/Screenshots"),
        "\"~/Pictures/Screenshots\""
    );
    assert_eq!(loom_settings::quote_if_needed("#003300"), "\"#003300\"");
    assert_eq!(
        loom_settings::quote_if_needed("1920x1080@120.030"),
        "\"1920x1080@120.030\""
    );
    assert_eq!(loom_settings::quote_if_needed("a:b"), "\"a:b\"");
}

#[test]
fn nested_blocks_are_created_outer_before_inner() {
    let patched = patch("", &Edit::new("input.touchpad.dwt", "true")).unwrap();
    assert_eq!(
        patched,
        "input {\n    touchpad {\n        dwt true\n    }\n}"
    );

    let patched = patch(
        "layout {\n    gaps 16\n}\n",
        &Edit::new("layout.focus-ring.width", "4"),
    )
    .unwrap();
    assert_eq!(
        patched,
        "layout {\n    gaps 16\n    focus-ring {\n        width 4\n    }\n}\n"
    );

    let patched = patch("", &Edit::new("output \"DP-2\".layout.gaps", "8")).unwrap();
    assert_eq!(
        patched,
        "output \"DP-2\" {\n    layout {\n        gaps 8\n    }\n}"
    );
}

#[test]
fn editing_preserves_comments_blank_lines_and_line_endings() {
    let config = "// top comment\nlayout {\n    /* inner */\n    gaps 16 // tail\n\n    struts {\n        left 4\n    }\n}\n\nbinds {\n    Mod+Left { focus-column-left; }\n}\n";
    let patched = patch(config, &Edit::new("layout.gaps", "24")).unwrap();
    assert!(patched.contains("// top comment"));
    assert!(patched.contains("/* inner */"));
    assert!(patched.contains("gaps 24 // tail"));
    assert!(patched.contains("Mod+Left { focus-column-left; }"));
    let before: Vec<_> = config
        .lines()
        .filter(|line| !line.contains("gaps"))
        .collect();
    let after: Vec<_> = patched
        .lines()
        .filter(|line| !line.contains("gaps"))
        .collect();
    assert_eq!(before, after);

    let crlf = "layout {\r\n    gaps 16\r\n}\r\n";
    let patched = patch(crlf, &Edit::new("layout.gaps", "24")).unwrap();
    assert_eq!(patched, "layout {\r\n    gaps 24\r\n}\r\n");
}

#[test]
fn no_op_patches_are_byte_identical() {
    let config = "layout {\n    gaps 16\n    default-column-width { proportion 0.5; }\n}\n\noutput \"eDP-1\" {\n    scale 1.5\n    variable-refresh-rate on-demand=true\n}\n\nspawn-at-startup \"waybar\"\n";
    for spec in catalog_for(config) {
        let Some(value) = current(config, &spec.path).unwrap() else {
            continue;
        };
        let edit = match spec.kind {
            Kind::Flag => Edit::flag(spec.path.clone(), true),
            Kind::Raw => Edit::raw(spec.path.clone(), value),
            _ => Edit::new(spec.path.clone(), value),
        };
        assert_eq!(
            patch(config, &edit).unwrap(),
            config,
            "{} changed on a no-op patch",
            spec.path
        );
    }
}

#[test]
fn bind_round_trip_with_all_flags_and_several_actions() {
    let bind = Bind {
        repeat: Some(false),
        cooldown_ms: Some(750),
        allow_when_locked: Some(true),
        allow_inhibiting: Some(false),
        hotkey_overlay_title: Some("Toggle \"dark\" mode".to_owned()),
        ..Bind::new(
            "Mod+Shift+D",
            vec![
                "spawn \"some-script\" \"--flag\"".to_owned(),
                "focus-column-right".to_owned(),
            ],
        )
    };
    let text = "binds {\n    Mod+Left { focus-column-left; }\n}\n";
    let patched = set_bind(text, &bind).unwrap();
    let parsed = binds(&patched);
    assert_eq!(parsed.len(), 2);
    assert_eq!(parsed[1], bind);
    assert_eq!(remove_bind(&patched, "Mod+Shift+D").unwrap(), text);

    // Creating the binds block is also supported.
    let created = set_bind("layout {\n    gaps 16\n}\n", &bind).unwrap();
    assert!(created.contains("binds {"));
    assert_eq!(binds(&created), vec![bind]);
}

#[test]
fn rule_and_startup_lists_round_trip() {
    let text = "layout {\n    gaps 16\n}\n";
    let rule = RuleSpec::window(
        vec!["app-id=\"Alacritty\"".to_owned()],
        vec!["open-floating true".to_owned(), "opacity 0.95".to_owned()],
    );
    let patched = add_rule(text, &rule).unwrap();
    assert_eq!(rules(&patched, RuleKind::Window), vec![rule]);
    assert_eq!(remove_rule(&patched, RuleKind::Window, 0).unwrap(), text);

    let layer = RuleSpec::layer(
        vec!["namespace=\"waybar\"".to_owned()],
        vec!["opacity 0.9".to_owned()],
    );
    let patched = add_rule(text, &layer).unwrap();
    assert_eq!(rules(&patched, RuleKind::Layer), vec![layer]);

    let patched = add_startup(text, &["waybar".to_owned(), "-s".to_owned()]).unwrap();
    assert_eq!(
        spawn_at_startup(&patched),
        vec![vec!["waybar".to_owned(), "-s".to_owned()]]
    );
    assert_eq!(remove_startup(&patched, 0).unwrap(), text);

    let inline = "window-rule { match app-id=\"x\"; open-floating true; }\n";
    let parsed = rules(inline, RuleKind::Window);
    assert_eq!(parsed.len(), 1);
    assert_eq!(
        parsed[0].lines,
        vec!["match app-id=\"x\"", "open-floating true"]
    );
}

#[test]
fn column_width_settings_round_trip() {
    let text = "layout {\n    gaps 16\n}\n";
    let patched = set_default_column_width(text, "fixed 640").unwrap();
    assert_eq!(default_column_width(&patched).as_deref(), Some("fixed 640"));
    let patched = add_preset_column_width(&patched, "proportion 0.5").unwrap();
    let patched = add_preset_column_width(&patched, "fixed 800").unwrap();
    assert_eq!(
        preset_column_widths(&patched),
        vec!["proportion 0.5", "fixed 800"]
    );
    let patched = remove_preset_column_width(&patched, 0).unwrap();
    assert_eq!(preset_column_widths(&patched), vec!["fixed 800"]);

    // An empty default-column-width block is meaningful and must not be
    // mistaken for "remove the setting".
    let empty = set_default_column_width(text, "").unwrap();
    assert!(empty.contains("default-column-width {}"), "{empty}");
    assert_eq!(default_column_width(&empty).as_deref(), Some(""));
    let removed = loom_settings::remove_key(&empty, "layout.default-column-width").unwrap();
    assert_eq!(removed, text);
}

#[test]
fn export_import_json_is_deterministic() {
    let config = "layout {\n    gaps 16\n}\n\nbinds {\n    Mod+Left { focus-column-left; }\n}\n\nwindow-rule {\n    match app-id=\"Alacritty\"\n    open-floating true\n}\n\nlayer-rule {\n    match namespace=\"waybar\"\n    opacity 0.9\n}\n\nspawn-at-startup \"waybar\"\nenvironment {\n    QT_QPA_PLATFORM \"wayland\"\n}\n";
    let model = export_model(config);
    let first = serde_json::to_string_pretty(&model).unwrap();
    let second = serde_json::to_string_pretty(&export_model(config)).unwrap();
    assert_eq!(first, second);
    let parsed: Model = serde_json::from_str(&first).unwrap();
    let rebuilt = import_model("", &parsed).unwrap();
    let again = export_model(&rebuilt);
    assert_eq!(again.settings, model.settings);
    assert_eq!(again.binds, model.binds);
    assert_eq!(again.window_rules, model.window_rules);
    assert_eq!(again.layer_rules, model.layer_rules);
    assert_eq!(again.spawn_at_startup, model.spawn_at_startup);
    assert_eq!(environment(&rebuilt), model.environment);
    assert!(rebuilt.contains("layer-rule {\n    match namespace=\"waybar\""));
    assert!(!rebuilt.contains("window-rule {\n    match namespace"));
}

#[test]
fn validation_reports_malformed_configs() {
    for broken in [
        "layout {\n    gaps 16\n",
        "layout {\n    gaps \"unterminated\n}\n",
        "}\n",
        "/* never closed\nlayout {\n}\n",
    ] {
        let report = validate(broken);
        assert!(!report.ok(), "expected failure for {broken:?}");
        assert!(!report.errors.is_empty());
    }
    let good = "layout {\n    gaps 16\n}\n";
    assert!(validate(good).ok());
}

#[test]
fn save_dry_run_does_not_write_and_real_save_backs_up() {
    let dir: PathBuf = std::env::temp_dir().join(format!(
        "loom-settings-integration-{}-save",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("config.kdl");
    std::fs::write(&path, "layout {\n    gaps 16\n}\n").unwrap();

    assert!(
        save(&path, "layout {\n    gaps 24\n}\n", true)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "layout {\n    gaps 16\n}\n"
    );

    let backup = save(&path, "layout {\n    gaps 24\n}\n", false)
        .unwrap()
        .expect("backup");
    assert!(backup.exists());
    assert_eq!(
        std::fs::read_to_string(&backup).unwrap(),
        "layout {\n    gaps 16\n}\n"
    );
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        "layout {\n    gaps 24\n}\n"
    );
}

#[test]
fn diff_preview_is_empty_for_equal_text_and_shows_changes() {
    assert_eq!(unified_diff("a\n", "a\n", "a", "b"), "");
    let diff = unified_diff(
        "layout {\n    gaps 16\n}\n",
        "layout {\n    gaps 24\n}\n",
        "a/config.kdl",
        "b/config.kdl",
    );
    assert!(diff.starts_with("--- a/config.kdl\n+++ b/config.kdl\n"));
    assert!(diff.contains("-    gaps 16\n+    gaps 24\n"));
}

#[test]
fn node_scanner_handles_inline_and_multiline_blocks() {
    let text = "layout {\n    default-column-width { proportion 0.5; }\n    preset-column-widths {\n        proportion 0.33333\n    }\n}\nbinds { Mod+Left { focus-column-left; } }\n";
    let all = nodes(text);
    assert!(
        all.iter()
            .any(|node| node.name == "default-column-width" && node.inline)
    );
    assert!(
        all.iter()
            .any(|node| node.name == "preset-column-widths" && node.block)
    );
    assert!(
        all.iter()
            .any(|node| node.name == "Mod+Left" && node.inline)
    );
    assert!(all.iter().any(|node| node.name == "focus-column-left"));
}

#[test]
fn patch_many_keeps_the_config_valid_and_idempotent() {
    let config = "// keep me\nlayout {\n    gaps 16\n}\noutput \"eDP-1\" {\n    scale 1.5\n}\n";
    let edits = [
        Edit::new("layout.gaps", "24"),
        Edit::new("layout.border.width", "2"),
        Edit::new("output \"eDP-1\".transform", "90"),
        Edit::new("input.touchpad.natural-scroll", "true"),
        Edit::flag("prefer-no-csd", true),
    ];
    let patched = patch_many(config, &edits).unwrap();
    assert!(validate(&patched).ok(), "{:?}", validate(&patched).errors);
    assert_eq!(patch_many(&patched, &edits).unwrap(), patched);
    assert!(patched.contains("// keep me"));
}

#[test]
fn choice_and_text_values_are_quoted_strings() {
    // niri's string and enum arguments are decoded from string literals, so
    // identifier- and number-shaped values must be quoted (`"90"`, `"us"`).
    let patched = patch(
        "layout {\n    gaps 16\n}\n",
        &Edit::string("layout.main-axis", "horizontal"),
    )
    .unwrap();
    assert!(patched.contains("main-axis \"horizontal\""), "{patched}");
    // Re-applying the same value is a byte-identical no-op.
    assert_eq!(
        patch(&patched, &Edit::string("layout.main-axis", "horizontal")).unwrap(),
        patched
    );

    let output = "output \"eDP-1\" {\n    scale 1.5\n}\n";
    let rotated = patch(output, &Edit::string("output \"eDP-1\".transform", "90")).unwrap();
    assert!(rotated.contains("transform \"90\""), "{rotated}");

    let keyboard =
        "input {\n    keyboard {\n        xkb {\n            layout \"de\"\n        }\n    }\n}\n";
    let quoted = patch(keyboard, &Edit::string("input.keyboard.xkb.layout", "us")).unwrap();
    assert!(quoted.contains("layout \"us\""), "{quoted}");
}

#[test]
fn named_keyboard_blocks_are_edited_in_place() {
    let config = "input {\n    keyboard \"logitech\" {\n        repeat-delay 200\n    }\n}\n";
    let patched = patch(
        config,
        &Edit::new(r#"input.keyboard "logitech".repeat-delay"#, "300"),
    )
    .unwrap();
    assert_eq!(
        patched,
        "input {\n    keyboard \"logitech\" {\n        repeat-delay 300\n    }\n}\n"
    );
    assert_eq!(
        current(&patched, r#"input.keyboard "logitech".repeat-delay"#)
            .unwrap()
            .as_deref(),
        Some("300")
    );
}

#[test]
fn hdr_header_property_and_luminance_patch_one_block() {
    let config =
        "output \"eDP-1\" {\n    hdr mode=\"on\" {\n        reference-luminance 203\n    }\n}\n";
    assert_eq!(
        current(config, "output \"eDP-1\".hdr.mode")
            .unwrap()
            .as_deref(),
        Some("on")
    );
    let mode = patch(config, &Edit::string("output \"eDP-1\".hdr.mode", "hybrid")).unwrap();
    assert_eq!(
        mode,
        "output \"eDP-1\" {\n    hdr mode=\"hybrid\" {\n        reference-luminance 203\n    }\n}\n"
    );
    let luminance = patch(
        &mode,
        &Edit::new("output \"eDP-1\".hdr.reference-luminance", "300"),
    )
    .unwrap();
    assert_eq!(
        luminance,
        "output \"eDP-1\" {\n    hdr mode=\"hybrid\" {\n        reference-luminance 300\n    }\n}\n"
    );
    assert_eq!(luminance.matches("hdr ").count(), 1);

    // A childless node becomes a block instead of gaining a second `hdr`.
    let childless = "output \"eDP-1\" {\n    hdr mode=\"on\"\n}\n";
    let expanded = patch(
        childless,
        &Edit::new("output \"eDP-1\".hdr.reference-luminance", "300"),
    )
    .unwrap();
    assert_eq!(
        expanded,
        "output \"eDP-1\" {\n    hdr mode=\"on\" {\n        reference-luminance 300\n    }\n}\n"
    );
}

#[test]
fn patched_choice_text_and_hdr_config_parses_with_the_compositor() {
    // The loom-settings validator is structural only; this cross-checks the
    // exact bytes against the compositor's config parser when one is
    // installed (CI images usually have neither binary, so this skips).
    let mut text = "output \"eDP-1\" {\n    scale 1.5\n    hdr mode=\"auto\" {\n        reference-luminance 203\n    }\n}\n".to_owned();
    text = patch(&text, &Edit::string("output \"eDP-1\".transform", "90")).unwrap();
    text = patch(&text, &Edit::string("output \"eDP-1\".hdr.mode", "hybrid")).unwrap();
    text = patch(
        &text,
        &Edit::new("output \"eDP-1\".hdr.reference-luminance", "300"),
    )
    .unwrap();
    text = patch(&text, &Edit::string("layout.main-axis", "horizontal")).unwrap();
    text = patch(&text, &Edit::string("input.keyboard.xkb.layout", "us")).unwrap();

    let path = std::env::temp_dir().join(format!(
        "loom-settings-parse-{}-{}.kdl",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::write(&path, &text).unwrap();

    let binary = ["loom-niri", "niri"].into_iter().find(|binary| {
        std::process::Command::new(binary)
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok()
    });
    let Some(binary) = binary else {
        let _ = std::fs::remove_file(&path);
        return;
    };
    let output = std::process::Command::new(binary)
        .args(["validate", "--config"])
        .arg(&path)
        .output()
        .expect("run the compositor validator");
    let _ = std::fs::remove_file(&path);
    assert!(
        output.status.success(),
        "{binary} rejected the patched config:\n{text}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn animation_forms_replace_each_other() {
    let text = "animations {\n    workspace-switch {\n        spring damping-ratio=1.0 stiffness=1000 epsilon=0.0001\n    }\n}\n";
    let eased = patch(
        text,
        &Edit::new("animations.workspace-switch.duration-ms", "200"),
    )
    .unwrap();
    assert!(!eased.contains("spring"), "{eased}");
    assert!(eased.contains("duration-ms 200"), "{eased}");

    let back = patch(
        &eased,
        &Edit::raw(
            "animations.workspace-switch.spring",
            "damping-ratio=1.0 stiffness=900 epsilon=0.0001",
        ),
    )
    .unwrap();
    assert!(!back.contains("duration-ms"), "{back}");
    assert!(
        back.contains("spring damping-ratio=1.0 stiffness=900 epsilon=0.0001"),
        "{back}"
    );
}

#[test]
fn cubic_bezier_curves_round_trip() {
    let text = "animations {\n    window-resize {\n        curve \"cubic-bezier\" 0.4 0.0 0.2 1.0\n    }\n}\n";
    let shown = current(text, "animations.window-resize.curve")
        .unwrap()
        .expect("the fixture sets it");
    assert_eq!(shown, "\"cubic-bezier\" 0.4 0.0 0.2 1.0");

    // Writing the displayed value back is byte-identical, coordinates included.
    let edit = Edit::string("animations.window-resize.curve", &shown);
    assert_eq!(patch(text, &edit).unwrap(), text);

    // A named curve still becomes one quoted string.
    let linear = patch(
        text,
        &Edit::string("animations.window-resize.curve", "linear"),
    )
    .unwrap();
    assert!(linear.contains("curve \"linear\""), "{linear}");

    // Choosing bare cubic-bezier writes a valid default curve, not a value
    // niri rejects for missing coordinates.
    let defaulted = patch(
        text,
        &Edit::string("animations.window-resize.curve", "cubic-bezier"),
    )
    .unwrap();
    assert!(
        defaulted.contains("curve \"cubic-bezier\" 0.4 0.0 0.2 1.0"),
        "{defaulted}"
    );
}

#[test]
fn custom_shader_path_and_inline_stay_distinct() {
    let path_form =
        "animations {\n    window-open {\n        custom-shader path=\"/dev/null\"\n    }\n}\n";
    assert_eq!(
        current(path_form, "animations.window-open.custom-shader").unwrap(),
        None
    );
    assert_eq!(
        current(path_form, "animations.window-open.custom-shader.path")
            .unwrap()
            .as_deref(),
        Some("/dev/null")
    );
    assert!(
        patch(
            path_form,
            &Edit::string("animations.window-open.custom-shader", "vec4(1.0)")
        )
        .is_err(),
        "an inline edit must not rewrite a path reference"
    );

    let inline = "animations {\n    window-open {\n        custom-shader \"vec4(1.0)\"\n    }\n}\n";
    assert_eq!(
        current(inline, "animations.window-open.custom-shader.path").unwrap(),
        None
    );
    assert_eq!(
        current(inline, "animations.window-open.custom-shader")
            .unwrap()
            .as_deref(),
        Some("vec4(1.0)")
    );
    assert!(
        patch(
            inline,
            &Edit::string("animations.window-open.custom-shader.path", "/dev/null")
        )
        .is_err(),
        "a path edit must not rewrite inline source"
    );

    // With no node yet, either row creates its own form.
    let created = patch(
        "",
        &Edit::string("animations.window-open.custom-shader.path", "/dev/null"),
    )
    .unwrap();
    assert!(
        created.contains("custom-shader path=\"/dev/null\""),
        "{created}"
    );
}

#[test]
fn sticky_custom_order_entries_round_trip() {
    let text = "overview {\n    sticky-strip {\n        custom-order {\n            match app-id=\"zen\" title=\"^pip$\"\n            match app-id=\"mpv\" floating=true\n        }\n    }\n}\n";
    let entries = sticky_order_entries(text, StickyStripKind::Overview);
    assert_eq!(entries.len(), 2);
    assert_eq!(entries[0].app_id, "zen");
    assert_eq!(entries[0].title.as_deref(), Some("^pip$"));
    assert_eq!(entries[1].floating, Some(true));
    // The grid strip keeps its own list.
    assert!(sticky_order_entries(text, StickyStripKind::GridOverview).is_empty());

    // Adding appends after the existing entries, which stay positional.
    let added = add_sticky_order_entry(
        text,
        StickyStripKind::Overview,
        &StickyOrderEntry {
            app_id: "foot".to_owned(),
            exclude_title: Some("^scratch$".to_owned()),
            output: Some("eDP-1".to_owned()),
            ..StickyOrderEntry::default()
        },
    )
    .unwrap();
    let entries = sticky_order_entries(&added, StickyStripKind::Overview);
    assert_eq!(entries.len(), 3);
    assert_eq!(entries[2].app_id, "foot");
    assert_eq!(entries[2].exclude_title.as_deref(), Some("^scratch$"));
    assert_eq!(entries[2].output.as_deref(), Some("eDP-1"));

    // Reordering swaps positions and keeps the block's indentation.
    let moved = move_sticky_order_entry(&added, StickyStripKind::Overview, 2, 0).unwrap();
    let entries = sticky_order_entries(&moved, StickyStripKind::Overview);
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.app_id.as_str())
            .collect::<Vec<_>>(),
        vec!["foot", "zen", "mpv"]
    );
    assert!(
        moved.contains("\n            match app-id=\"foot\""),
        "{moved}"
    );

    // Removing drops exactly one entry and leaves the block in place.
    let removed = remove_sticky_order_entry(&moved, StickyStripKind::Overview, 1).unwrap();
    let entries = sticky_order_entries(&removed, StickyStripKind::Overview);
    assert_eq!(
        entries
            .iter()
            .map(|entry| entry.app_id.as_str())
            .collect::<Vec<_>>(),
        vec!["foot", "mpv"]
    );
    assert_eq!(removed.lines().count(), moved.lines().count() - 1);
}

#[test]
fn sticky_custom_order_creates_blocks_and_refuses_inline_ones() {
    let created = add_sticky_order_entry(
        "layout {\n    gaps 16\n}\n",
        StickyStripKind::GridOverview,
        &StickyOrderEntry {
            app_id: "zen".to_owned(),
            floating: Some(false),
            ..StickyOrderEntry::default()
        },
    )
    .unwrap();
    assert!(
        created.contains(
            "grid-overview {\n    sticky-strip {\n        custom-order {\n            match app-id=\"zen\" floating=false"
        ),
        "{created}"
    );
    assert_eq!(
        sticky_order_entries(&created, StickyStripKind::GridOverview).len(),
        1
    );
    assert!(sticky_order_entries(&created, StickyStripKind::Overview).is_empty());

    // An entry with no fields would match every window: refuse it.
    assert!(
        add_sticky_order_entry("", StickyStripKind::Overview, &StickyOrderEntry::default())
            .is_err()
    );

    // An inline custom-order block is refused instead of rewriting its siblings.
    let inline = "overview {\n    sticky-strip { custom-order { match app-id=\"zen\"; } }\n}\n";
    let entry = StickyOrderEntry {
        app_id: "mpv".to_owned(),
        ..StickyOrderEntry::default()
    };
    assert!(add_sticky_order_entry(inline, StickyStripKind::Overview, &entry).is_err());
    assert!(move_sticky_order_entry(inline, StickyStripKind::Overview, 0, 0).is_err());
    assert!(remove_sticky_order_entry(inline, StickyStripKind::Overview, 0).is_err());
}
