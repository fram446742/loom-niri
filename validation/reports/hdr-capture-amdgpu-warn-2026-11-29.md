# amdgpu DCN401 warning during an HDR-output screenshot — 2026-11-29

Found while inspecting the kernel journal around the live HDR session. This is
recorded as an open issue, not a compositor verdict.

## Observation

```
20:42:38 kernel: ------------[ cut here ]------------
20:42:38 kernel: !(false)
20:42:38 kernel: WARNING: .../display/dc/hwss/dcn401/dcn401_hwseq.c:496
                 at dcn401_set_mcm_luts+0x244/0x5f0 [amdgpu]
20:42:38 kernel: Workqueue: events_unbound commit_work
20:42:38 kernel: Call Trace:
                 dcn32_set_input_transfer_func
                 hwss_set_input_transfer_func
                 dcn401_program_pipe
                 dcn401_program_front_end_for_ctx
                 commit_planes_for_stream
                 amdgpu_dm_atomic_commit_tail
```

One occurrence on 2026-11-29 (the only `dcn401_set_mcm_luts` warning in the
journal since 2026-11-28); no panic, the session and subsequent frames were
unaffected.

## Correlation

Nearby entries (same session, PID 6551, HDR `mode="on"` on DP-1):

```
20:41:17 loom-niri: saving screenshot to /tmp/loom-hdr-capture.a7Mtcj/cap-sdr.png
20:41:17 loom-niri: updated HDR signalling ... hdr=true
20:42:36 xdg-desktop-portal: A backend call failed: Inhibiting other than idle not supported
20:42:38 kernel: WARNING ... dcn401_set_mcm_luts
20:42:49 loom-niri: saving screenshot to ~/Pictures/Screenshots/...40-42-49.png
20:42:50 loom-niri: saving screenshot to ~/Pictures/Screenshots/...40-42-50.png  (twice)
```

The warning fired two seconds after an xdg-desktop-portal screenshot call and
during an atomic plane commit programming the input transfer function, while
the output was in HDR. The capture used the SDR capture-blend path. Causality is
consistent with an HDR-active screenshot programming a degamma/MCM LUT
configuration the DCN401 code asserts on, but it is **not proven**: no isolated
reproduction was run, and one of the captures near the window was the earlier
`loom-shot` matrix.

## Root cause (source cross-check)

The kernel API and the DCN401 implementation disagree:

- `amdgpu_dm_color.c::__set_dm_plane_colorop_shaper()` sets
  `tf->type = TF_TYPE_DISTRIBUTED_POINTS` for **every** enabled shaper TF or
  shaper LUT colorop, including the named curves (`PQ_125_INV_EOTF`,
  `GAMMA22_INV`, …) that the driver advertises via
  `amdgpu_dm_supported_shaper_tfs`.
- `dcn401_hwseq.c::dcn401_set_mcm_luts()` hits `ASSERT(false)` in its
  `TF_TYPE_DISTRIBUTED_POINTS` shaper branch (the line in the WARN), then still
  converts the distributed points to a hardware PWL curve with
  `cm3_helper_translate_curve_to_hw_format(..., true)` and programs it.

So the warning is a driver placeholder assertion on a path that is actually
handled; it fires the first time a shaper colorop is committed on DCN 4.0.1.
Loom's scanout transforms use shaper encode curves (for example
`Pq125InvEotf` for SDR→PQ on an HDR output), which is why the first such
commit triggered it. The temporal proximity to the portal screenshot was
coincidental: it was simply the first shaper-enabled commit after boot.

## Classification

**DRIVER LIMITATION (benign assert), no compositor action.** Capture output was
written, HDR stayed signalled, and the compositor continued. The one-time
`WARN` does not indicate an invalid configuration from Loom. This is source
analysis, not a runtime reproduction; a rebuild/repro would be needed to
confirm the one-time behaviour.

## Follow-up (Phase 4, needs KMS/VT authorization)

1. Reproduce in the isolated Phase 4 session: HDR on → screenshot via
   ScreenshotScreen and via the portal, watch `dmesg` for the same WARN.
2. Compare with upstream niri (no HDR scanout transforms) to see whether the
   LUT programming differs.
3. Inspect `dcn401_set_mcm_luts` line 496 for which enum value hits the
   `!(false)` and whether the compositor can avoid that configuration.
4. Check whether the two DP-1 link drops at 18:23/20:53 correlate with display
   color commits in the kernel log; no link/AUX errors were found in the
   sampled window.
