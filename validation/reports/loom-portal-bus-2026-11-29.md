# loom-portal targeted the wrong compositor portal bus — 2026-11-29, Machine A

Found while auditing Loom tools for niri-name assumptions after the
`loom-shot`/`loom-settings` config-path bugs.

## Finding

`loom-portal` proxies screencast session control (the picker's
`SetSelection`/`ClearSelection`, `Close` forwarding and session-end monitoring)
to the hard-coded bus `org.freedesktop.impl.portal.desktop.niri`.

Live bus names on this Loom session:

```
org.freedesktop.impl.portal.desktop.loom        loom-portal   (external backend)
org.freedesktop.impl.portal.desktop.loom-niri   loom-niri     (built-in portal)
```

`desktop.niri` is not owned. The compositor publishes only
`identity::current().portal_bus`, which for the Loom identity is
`...desktop.loom-niri`. So the picker selection and close forwarding silently
targeted a nonexistent name; the external portal could create sessions but not
drive the compositor's selection.

Classification: **IMPLEMENTATION BUG** (cross-component), affecting portal
screencast selection under the Loom identity.

## Fix

`compositor_portal_bus()` resolves at call time: if
`org.freedesktop.impl.portal.desktop.loom-niri` has an owner, use it; otherwise
fall back to the niri name (a niri-identity session). All five proxy sites use
the resolved name, including the `NameOwnerChanged` watch that ends a session
when the compositor disappears.

## Verification

New test `screencast_selection_targets_the_loom_compositor_bus` registers the
fake compositor portal as `...desktop.loom-niri` and asserts the picker's
selection reaches it. The existing 42 tests (fake portal as `...desktop.niri`)
cover the fallback and still pass.

`cargo test` in `loom-portal` → **43 passed, 0 failed**; `cargo fmt --check`
clean.

Limitation: the installed `/usr/bin/loom-portal` and the live session still run
the old code until the package is rebuilt and the service restarted; no live
mutation was performed for this fix.
