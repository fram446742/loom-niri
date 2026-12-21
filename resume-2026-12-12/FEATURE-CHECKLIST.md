# Feature checklist - plans delivered in the 2026-12-21 session

One row per Review Focus item for every plan delivered this session. `AUTOMATED`
names the test that exercises the item; `MANUAL`/`HARDWARE` gives the reason no
automated test exists.

Legend:

- **AUTOMATED** - a committed test asserts the behaviour.
- **MANUAL** - no stable automated check; the reason is given.
- **HARDWARE** - needs a real GPU/display/audio device.

Plans covered: settings-gui-coverage, plugin-system, sticky-overview-strip,
wallpaper-scene-editor, settings-plugins-page, sidepanels-full-gui,
nsticky-parity, cli-completions-help. No Review Focus item of these plans is
hardware-dependent, so there are no HARDWARE rows.

## settings-gui-coverage (`docs/superpowers/plans/2026-12-09-settings-gui-coverage.md`)

| # | Review Focus item | Verification |
|---|-------------------|--------------|
| 1 | Repeated siblings: two `pass {}` children or duplicated preset names - editing one must not delete the other | AUTOMATED: `loom-settings/src/catalog.rs::tests::pass_children_collapse_into_the_pass_chain_row`, `duplicate_preset_names_are_reported_instead_of_collapsed`; `loom-settings/src/lib.rs::tests::repeated_region_shaders_are_edited_as_one_fragment`, `repeated_settings_are_patched_as_one_ordered_list`; GUI `loom-settings/src/gui/mod.rs::gui_workflows` (`duplicate_preset_names_disable_the_row`, `shader_preset_remove_targets_the_owning_file`) |
| 2 | Empty config: pages build and saves write nothing | AUTOMATED: `loom-settings/src/gui/mod.rs::gui_workflows` (`headless_control_center_builds_every_page` builds every page from an empty config and asserts no row is dirty) |
| 3 | Node properties: `geometry x=0 y=0` edited as raw - invalid text rejected before save | AUTOMATED: `loom-settings/src/lib.rs::tests::raw_creation_validates_the_header`, `set_block_header_rejects_headers_the_compositor_would_reject`, `normalize_validates_and_canonicalizes` |
| 4 | Missing tool or no compositor socket - the GUI shows the error, never a fake success | AUTOMATED: `loom-settings/src/integrations.rs::tests::missing_tools_degrade_instead_of_failing`, `command_failures_include_stderr`; GUI `gui_workflows` (`automation_plugins_group` renders an error row for an unreachable companion) |
| 5 | Included config files: a value defined in an include is saved to that file, not the root | AUTOMATED: `loom-settings/src/configset.rs::tests::edits_are_written_to_the_owning_file_and_preserve_other_bytes`; GUI `gui_workflows` (`saving_edits_writes_the_owning_include_and_not_the_root`) |

## plugin-system (`docs/superpowers/plans/2026-12-10-plugin-system.md`)

| # | Review Focus item | Verification |
|---|-------------------|--------------|
| 1 | A plugin that panics or returns a malformed response: daemon keeps serving, plugin marked failed | AUTOMATED: `loom-companion/companion-plugin/src/lib.rs::tests::a_panicking_plugin_does_not_kill_the_manager`, `a_panicking_event_handler_stops_the_forwarder`; `service.rs::tests::a_malformed_response_is_an_error_and_the_service_reconnects` (added), `oversized_service_response_is_an_error`, `service_errors_are_returned_to_the_caller`, `an_unreachable_service_marks_the_plugin_failed` |
| 2 | A service socket that disappears mid-call: bounded timeout, error response, reconnect; no daemon stall | AUTOMATED: `service.rs::tests::a_dropped_service_connection_is_an_error_not_a_stall`, `service_context_redescribes_after_reconnect`, `service_event_forwarder_reconnects_and_resubscribes`, `service_client_sets_read_and_write_timeouts`, `a_trickling_service_cannot_outlive_the_request_deadline` |
| 3 | A plugin registering an action or event outside its manifest: refused and audited | AUTOMATED: `service.rs::tests::service_context_rejects_actions_outside_the_manifest`, `service_context_checks_the_manifest_before_calling`; `companion-core/src/lib.rs::tests::manifest_permissions_gate_actions_and_events`; `companion-plugin/src/lib.rs::tests::status_and_explain_report_state_and_audit` |
| 4 | Two plugins claiming the same namespace: the second registration fails cleanly | AUTOMATED: `companion-plugin/src/lib.rs::tests::a_second_plugin_cannot_claim_a_registered_namespace`, `a_plugin_cannot_claim_another_namespace`; `companion-core/src/lib.rs::tests::registry_handle_checked_registration_rejects_duplicates` |
| 5 | Config reload while a call is in flight: no deadlock (registry lock never held across a plugin call) | AUTOMATED: `companion-core/src/lib.rs::tests::a_context_may_reenter_the_registry_while_called` (proves the lock is released before dispatch); `companion-daemon/src/lib.rs::tests::config_reload_loads_and_unloads_a_service_plugin` |

## sticky-overview-strip (`docs/superpowers/plans/2026-12-11-sticky-overview-strip.md`)

| # | Review Focus item | Verification |
|---|-------------------|--------------|
| 1 | A sticky window minimized, closed mid-drag, or created after the runtime custom order was seeded | AUTOMATED (2 of 3 cases): `src/layout/tests.rs::sticky_strip_drag_of_the_only_tile_keeps_its_position` (sticky space emptied mid-drag); `src/layout/sticky_order.rs::tests::a_window_created_after_the_runtime_order_was_seeded_is_not_dropped` (added). Minimized: a sticky window is not in a workspace, so `set_window_minimized` is a no-op for it; the drag tests run `verify_invariants()`, but there is no sticky-specific minimized assertion. |
| 2 | Both blocks and repeated `custom-order` blocks: merge order is deterministic | AUTOMATED: `niri-config/src/misc.rs::tests::custom_order_blocks_extend_in_merge_order` (added), `parses_both_sticky_strip_blocks` |
| 3 | Strip taller than the working area or extreme window aspect: layout stays inside the rectangle | AUTOMATED: `src/layout/sticky_strip.rs::tests::height_is_clamped_to_the_area`, `extreme_aspect_stays_inside_the_strip`, `no_visible_rect_escapes_the_strip`; proptest `layout_strip_keeps_tiles_inside_and_in_order` |
| 4 | Dragging with the strip disabled never moves the window to another workspace or monitor | AUTOMATED: `src/layout/tests.rs::sticky_drag_without_strip_clamps_to_focused_workspace` |
| 5 | Runtime override + config reload: the override is transient, the config wins after reload | AUTOMATED: `src/layout/tests.rs::sticky_strip_drag_reorders_and_switches_to_custom` (drags, then `reset_runtime_order` restores the configured order) |

## wallpaper-scene-editor (`docs/superpowers/plans/2026-12-11-wallpaper-scene-editor.md`)

| # | Review Focus item | Verification |
|---|-------------------|--------------|
| 1 | A scene with only legacy keys/playlist: resolution is unchanged | AUTOMATED: `loom-wallpaper/src/lib.rs::tests::legacy_scene_playlist_is_the_last_fallback`, `resolves_named_and_default_images` |
| 2 | The same workspace on two monitors with different targets: each output gets its own image | AUTOMATED: `loom-wallpaper/src/lib.rs::tests::resolution_prefers_the_most_specific_target`, `plan_for_outputs_resolves_each_active_workspace`, `workspace_plan_resolves_every_output_from_niri` |
| 3 | A target with both an image and a playlist: the documented priority applies | AUTOMATED: `loom-wallpaper/src/lib.rs::tests::an_image_target_beats_a_playlist_at_the_same_target` (added; image wins, playlist applies once the image is removed) |
| 4 | Multi-select with one file vs several: image vs playlist, and the other kind is cleared | AUTOMATED: `loom-settings/src/gui/pages/wallpaper.rs::tests::one_picked_file_sets_the_image_and_clears_the_playlist`, `several_picked_files_fill_the_playlist_and_clear_the_image` |
| 5 | Save with one failing CLI step: the error is reported per step and the rest of the draft is not silently lost | AUTOMATED: `loom-settings/src/gui/pages/wallpaper.rs::tests::a_failed_step_does_not_stop_the_later_ones`; `loom-settings/src/integrations.rs::tests::wallpaper_scene_actions_report_cli_errors` |

## settings-plugins-page (`docs/superpowers/plans/2026-12-17-settings-plugins-page.md`)

| # | Review Focus item | Verification |
|---|-------------------|--------------|
| 1 | The companion daemon is not running: the group shows an error row, not an empty success | AUTOMATED: `loom-settings/src/gui/mod.rs::gui_workflows` (`automation_plugins_group` builds the app with an unreachable companion and asserts the "Plugins unavailable" row) |
| 2 | A plugin in `Failed` state: shown with its error, and the Reload button works | AUTOMATED: `gui_workflows` (`automation_plugins_group` asserts the `Failed: timeout` chip and the Reload call); `loom-settings/src/integrations.rs::tests::parses_the_plugins_context` |
| 3 | A config reload changes the plugin list: Refresh re-reads it | AUTOMATED: `gui_workflows` (`automation_plugins_group` clicks Refresh and asserts a second `plugins list` call) |
| 4 | Enable/disable on an unknown id: the companion's error is shown verbatim | AUTOMATED: `loom-settings/src/integrations.rs::tests::companion_errors_forward_the_daemon_message` |
| 5 | The GUI never writes `loom-companion/config.json` | AUTOMATED: `loom-settings/src/integrations.rs::tests::plugin_helpers_only_talk_to_the_companion_cli` (added; the plugin helpers' only side channel is the companion CLI) |

## sidepanels-full-gui (`docs/superpowers/plans/2026-12-17-sidepanels-full-gui.md`)

| # | Review Focus item | Verification |
|---|-------------------|--------------|
| 1 | A config with unknown/future fields: editing one panel field leaves the rest byte-identical | AUTOMATED: `loom-settings/src/integrations.rs::tests::sidepanels_panel_writer_edits_scalars_and_keeps_unknown_fields`, `sidepanels_row_writer_edits_structured_fields_as_raw_json` |
| 2 | A v1 legacy config (bare panel object): read and migrated display without data loss | AUTOMATED: `loom-settings/src/integrations.rs::tests::parses_sidepanels_config_v2_and_v1`, `sidepanels_full_reads_v1_legacy_panel` |
| 3 | Two outputs with overrides: editing one leaves the other alone | AUTOMATED: `loom-settings/src/integrations.rs::tests::sidepanels_output_writer_sets_and_removes_overrides` (asserts `HDMI-1` is untouched while `DP-1` is edited) |
| 4 | A panel with many rows and module actions: reorder/add/remove keeps every row | AUTOMATED: `loom-settings/src/integrations.rs::tests::sidepanels_row_writer_adds_removes_and_moves_rows`; GUI `gui_workflows` (`sidepanels_rows_tab`) |
| 5 | A malformed config: the page shows an error row and writes nothing | AUTOMATED: `loom-settings/src/integrations.rs::tests::sidepanels_full_malformed_file_is_an_error`; GUI `gui_workflows` (`sidepanels_panels_tab` now builds the page from a malformed file and asserts the error row, no editor, unchanged bytes and no backup) |

## nsticky-parity (`docs/superpowers/plans/2026-12-18-nsticky-parity.md`)

| # | Review Focus item | Verification |
|---|-------------------|--------------|
| 1 | A rule with a window trigger fires once per opened window, not once per event batch | AUTOMATED: `loom-companion/companion-rules/src/lib.rs::tests::a_window_trigger_fires_once_per_opened_window` (opened + title change records one run) |
| 2 | A rule that matches floating-only windows does not fire for tiled ones | AUTOMATED: `loom-companion/companion-rules/src/lib.rs::tests::window_triggered_rules_match_only_the_declared_event`, `a_window_trigger_fires_once_per_opened_window` |
| 3 | The picker with an empty stage lot exits cleanly | AUTOMATED: `loom-companion/companion-niri/src/stage.rs::tests::pick_with_an_empty_lot_does_not_run_the_menu` |
| 4 | Cross-output sticky follow keeps the window on exactly one output | AUTOMATED: `src/layout/tests.rs::sticky_follow_focused_moves_sticky_to_the_focused_output` (asserts exactly one monitor owns the window), `sticky_follow_own_output_keeps_sticky_on_its_output` |
| 5 | A config with no window-triggered rules behaves exactly as before | AUTOMATED: `loom-companion/companion-rules/src/lib.rs::tests::workspace_event_rules_explain_and_run_in_stable_order` (pre-existing trigger path), plus the unchanged matcher tests `matches_workspace_index_and_output`, `rules_match_window_marks` |

## cli-completions-help (`docs/superpowers/plans/2026-12-18-cli-completions-help.md`)

| # | Review Focus item | Verification |
|---|-------------------|--------------|
| 1 | An option that takes a value (`--path PATH`): the next word is not completed as a command | AUTOMATED: `packaging/scripts/test_generate_completions.py::ValueOptionTest::test_bash_and_zsh_skip_the_word_after_a_value_option`, `test_fish_does_not_use_a_positional_shortcut_that_mistakes_a_value` (added) |
| 2 | Nested subcommands (`loomctl shot record --codec <TAB>`): the options of the deepest command are offered | AUTOMATED: `packaging/scripts/test_generate_completions.py::NestedCommandTest::test_bash_offers_the_deepest_commands_choices`, `test_zsh_offers_the_deepest_commands_choices`, `test_fish_conditions_on_every_ancestor` (added) |
| 3 | A command alias or repeated flag: completed once, without duplicates | AUTOMATED: `packaging/scripts/test_generate_completions.py::NormalizationTest::test_repeated_options_and_commands_are_kept_once`, `DeduplicationTest::test_rendered_shells_emit_each_option_and_command_once` (added) |
| 4 | A CLI whose parser gained a command but whose spec did not: the audit step must catch it | MANUAL: the audit is a per-parser review step (each binary's `--help` against its JSON spec); there is no machine-readable parser inventory to diff against, and the per-CLI help tests live in the owning Rust workspaces. The `--check` gate catches stale generated files, not a missing spec entry. |
| 5 | Descriptions with quotes/spaces: fish/zsh output stays valid shell | AUTOMATED: `packaging/scripts/test_generate_completions.py::QuotingTest::test_fish_escapes_the_single_quote`, `test_every_rendered_shell_parses` (runs `bash -n`, `fish -n`, `zsh -n`; added) |

## Suite results

All counts are from `cargo test` on the tree after the tests above were added.

| Suite | Command | Result |
|-------|---------|--------|
| Compositor (root workspace) | `cargo test --workspace` | PASS - 1163 passed, 0 failed |
| niri-config | `cargo test -p niri-config` | PASS - 158 passed + 1 `wiki-parses` |
| niri-ipc | `cargo test -p niri-ipc` | PASS - 13 passed + 1 doctest (root workspace run also green) |
| Companion | `cargo test --workspace` (in `loom-companion`) | PASS - 345 passed, 0 failed |
| Settings (GTK, Xvfb) | `xvfb-run -a cargo test --manifest-path loom-settings/Cargo.toml` | PASS - 257 passed, 0 failed |
| Wallpaper | `cargo test --workspace` (in `loom-wallpaper`) | PASS - 120 passed, 0 failed |
| Monitor | `cargo test --workspace` (in `loom-monitor`) | PASS - 104 passed, 0 failed |
| Session | `cargo test --workspace` (in `loom-session`) | PASS - 61 passed, 0 failed |
| Shot | `cargo test --workspace` (in `loom-shot`) | PASS - 142 passed, 0 failed |
| Audio | `cargo test --workspace` (in `loom-audio`) | PASS - 56 passed, 0 failed |
| Sidepanels | `cargo test --workspace` (in `loom-sidepanels`) | PASS - 81 passed, 0 failed |
| TUI | `cargo test --workspace` (in `loom-tui`) | PASS - 7 passed, 0 failed |
| Portal | `cargo test --workspace` (in `loom-portal`) | PASS - 52 passed, 0 failed |
| Completions (generated files) | `python3 packaging/scripts/generate-completions.py --check` | PASS - 45 files up to date |
| Completions (generator tests) | `python3 packaging/scripts/test_generate_completions.py` | PASS - 13 tests |

No suite failed, so there is no pre-existing failure to excuse (the EGL
golden-image flake did not appear in these runs).

## Tests added

| File | Test(s) |
|------|---------|
| `niri-config/src/misc.rs` | `custom_order_blocks_extend_in_merge_order` |
| `src/layout/sticky_order.rs` | `a_window_created_after_the_runtime_order_was_seeded_is_not_dropped` |
| `loom-wallpaper/src/lib.rs` | `an_image_target_beats_a_playlist_at_the_same_target` |
| `loom-companion/companion-plugin/src/service.rs` | `a_malformed_response_is_an_error_and_the_service_reconnects` |
| `loom-settings/src/integrations.rs` | `plugin_helpers_only_talk_to_the_companion_cli` |
| `loom-settings/src/gui/mod.rs` | malformed-config assertions in `sidepanels_panels_tab` (inside `gui_workflows`) |
| `packaging/scripts/test_generate_completions.py` | 13 stdlib `unittest` tests: normalization/dedupe, value-option skipping, nested commands, quoting/shell syntax, `--check` gate and `--bin` |

## Concerns

- Sticky Review Focus 1: minimized sticky windows have no sticky-specific
  assertion (a sticky window is not in a workspace, so minimize is a no-op);
  the other two cases are covered.
- Completion Review Focus 4 stays MANUAL: no automated parser-vs-spec audit
  exists, only the `--check` staleness gate.
- `cargo test -p niri-ipc --all-features` does not compile on this tree
  (pre-existing E0277 in the lib, unrelated to this task); the default-feature
  and workspace runs are green.
