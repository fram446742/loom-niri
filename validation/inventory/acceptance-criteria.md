# Loom acceptance criteria

These are the observable criteria a feature must satisfy before it can be called
verified. Capability detection alone is never sufficient. A criterion may have
separate configuration, pipeline and physical-output evidence levels; the
report must state which level was actually demonstrated.

Tolerances are fixed before execution. They come from Wayland/DRM protocol
requirements, the upstream reference behaviour, or a measured baseline — never
from "it looked right".

| ID | Feature area | Acceptance criterion | Evidence |
|---|---|---|---|
| A1 | HDR activation | During HDR presentation the connector reports BT.2020/PQ and nonzero HDR metadata, the output JSON reports HDR active, and the scanout buffer is 10-bit. After the HDR surface closes, all three return to SDR. | DRM/KMS state, output JSON, logs, frame format |
| A2 | HDR correctness | A known test pattern (PQ code values + BT.2020 primaries) captured through the SDR capture path matches the reference within a pre-declared ΔE tolerance. Physical panel accuracy is recorded separately and requires a colorimeter. | PNG/reference diff; colorimeter if available |
| A3 | Tone mapping | Known PQ code values map to expected relative luminance under the EDID peak and under an explicit `peak-luminance` override, within a declared tolerance. | Pixel readback / capture |
| A4 | Vulkan path | The renderer plan selects Vulkan; a known scene rendered with Vulkan matches the GLES reference within tolerance; forcing an invalid Vulkan driver falls back to GLES with a logged reason. | Renderer plan, pixel readback, logs |
| A5 | Shader pipeline | Every scope (global, region, window, output, focus-ring) changes the expected pixels; multipass and feedback produce the expected frame-dependent result; editing the watched file changes the next frame; capture inclusion/exclusion behaves as configured. | Golden PNGs/hashes, timestamps |
| A6 | Explicit sync | A client submits buffers with DRM syncobj fences; buffer release and presentation complete without validation errors, and disabling syncobj only changes the path, not correctness. | Client probe, kernel log |
| A7 | Tearing/FIFO | Capability and activation are asserted from the client protocol state. Effective tearing requires presentation evidence or high-speed capture; if unavailable, the case is marked manual, not passed. | Client probe, presentation feedback, manual |
| A8 | Commit timing | A client requests a target presentation time; the actual `wp_presentation_feedback` timestamp is within the declared tolerance (target refresh interval + scheduling margin). | Wayland presentation probe |
| A9 | Direct scanout | A fullscreen eligible buffer uses the expected KMS plane; enabling a compositor effect causes the expected fallback to composition. | KMS plane state (drm_info/debugfs) |
| A10 | Layout and outputs | A sequence of IPC actions produces the exact expected window, workspace and output JSON, including hidden, virtual, isolated, sticky and float-above-fullscreen cases. | Before/after JSON snapshots |
| A11 | Input | Injected key/pointer events produce the expected focus, binding action and layout state; per-keyboard configuration switches correctly on device change. | Agent seat/client probe + IPC state |
| A12 | Portals and capture | D-Bus Screenshot/PickColor/ScreenCast calls return valid data; a cast frame is decodable with expected dimensions and colour; blocked content is absent from every capture path. | Private-bus D-Bus trace, PipeWire probe, frame hash |
| A13 | KDE interoperability | Screenshot and ScreenShot2 calls return a valid image or file descriptor; output order and colour picker replies match the request. | D-Bus client |
| A14 | Tools | CLI exits 0, emits the documented JSON envelope, writes only to the isolated config/state directories, is idempotent on repeat, and `--dry-run` changes nothing. | CLI output, filesystem diff |
| A15 | Performance | Fixed workloads produce reproducible frame-interval, CPU, GPU, RSS and VRAM/GTT measurements against a recorded baseline; no unbounded growth over the declared duration. | CSV/JSON metrics |
| A16 | Regression | The case set passes at the current commit with no undeclared behaviour change against the approved baseline; binary, commit, machine and config hashes match. | Baseline diff |

## Layers per criterion

| ID | Static | Unit | Integration | E2E | Graphics | Hardware | Performance |
|---|---|---|---|---|---|---|---|
| A1 | | | | | ✓ | ✓ | |
| A2 | | | | | ✓ | ✓ | |
| A3 | | ✓ | | | ✓ | ✓ | |
| A4 | ✓ | ✓ | | | ✓ | ✓ | |
| A5 | | ✓ | | | ✓ | | |
| A6 | | | ✓ | | ✓ | ✓ | |
| A7 | | | ✓ | | ✓ | ✓ | |
| A8 | | | ✓ | | ✓ | ✓ | |
| A9 | | | | ✓ | ✓ | ✓ | |
| A10 | | ✓ | ✓ | ✓ | | | |
| A11 | | ✓ | ✓ | ✓ | | | |
| A12 | | ✓ | ✓ | ✓ | | | |
| A13 | | ✓ | ✓ | ✓ | | | |
| A14 | | ✓ | ✓ | ✓ | | | |
| A15 | | | | | | ✓ | ✓ |
| A16 | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |

## Evidence levels

For HDR, and for any presentation claim, report the highest level actually
observed:

1. **Configuration** — the compositor accepted HDR settings.
2. **Pipeline** — DRM/KMS uses the expected properties, formats and buffers.
3. **Physical output** — the panel reproduces the expected signal. Without a
   colorimeter, level 3 is explicitly unverified; EDID is advertised capability,
   not measurement.

The same distinction applies to direct scanout (eligibility vs. actual plane),
explicit sync (support vs. completed fences) and tearing (mode set vs. observed
presentation).
