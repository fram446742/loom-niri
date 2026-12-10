# Plugin system v1 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Add the runtime-neutral plugin manager from `PLUGINS.md` to loom-companion: compiled first-party plugins and external UDS services, loaded, unloaded and reloaded without restarting the daemon.

**Architecture:** `companion-core` gains the manifest/host types and a runtime-mutable `RegistryHandle`; a new `companion-plugin` workspace crate holds the manager and the compiled/service adapters; the manager is exposed as the `plugins.*` context; `companion-config` gains a `plugins` section applied on `config.reload`. Native ABI and WASM adapters stay out of v1 (experimental later).

**Tech Stack:** Rust 2024 (MSRV 1.95), serde/serde_json, Unix sockets, the existing `Context`/`Registry`/`EventBus` in `companion-core`.

**Spec:** `docs/PLUGINS.md`

## Global Constraints

- No new external dependency unless a task needs one: `serde`, `serde_json`, `libc` (peer credentials) are already used; do not add `libloading`, `wasmtime` or an ABI crate in v1.
- Every plugin action goes through the registry; every event through the single `EventBus`.
- Never call a plugin while holding a lock on core state.
- Service sockets are `0600`, requests are size-limited, and errors never kill the daemon.
- `cargo fmt --check` and `cargo clippy --all-targets` clean in `loom-companion`.
- The manifest permissions are enforced, not advisory: a plugin cannot register actions or subscribe to events outside its manifest.
- Compiled plugin *code* is not hot-swapped; hot reload means enable/disable, config changes and service reconnection without a daemon restart. This is documented in `PLUGINS.md`.

## Review Focus

1. A plugin that panics or returns a malformed response: the daemon keeps serving and the plugin is marked failed.
2. A service socket that disappears mid-call: bounded timeout, error response, reconnect; no daemon stall.
3. A plugin registering an action or event outside its manifest: refused and audited.
4. Two plugins claiming the same namespace: the second registration fails cleanly.
5. Config reload while a call is in flight: no deadlock (the registry lock is never held across a plugin call).

---

### Task 1: Manifest and host types

**Files:**
- Modify: `loom-companion/companion-core/src/lib.rs`
- Test: `loom-companion/companion-core/src/lib.rs`

**Interfaces:**
- Consumes: `serde`, `Context`, `EventBus`.
- Produces:
  - `pub enum PluginRuntime { Compiled, Service }` (serde `kebab-case`)
  - `pub struct PluginPermissions { pub actions: Vec<String>, pub events: Vec<String>, pub spawn: bool, pub input: bool, pub filesystem: bool, pub notifications: bool }` (all serde-defaulted)
  - `pub struct PluginManifest { pub id: String, pub name: String, pub version: String, pub runtime: PluginRuntime, pub permissions: PluginPermissions }`
  - `impl PluginManifest { pub fn validate(&self) -> Vec<String>; pub fn allows_action(&self, action: &str) -> bool; pub fn allows_event(&self, topic: &str) -> bool }`
  - `pub fn pattern_matches(pattern: &str, value: &str) -> bool` (exact, or trailing `*` prefix)
  - `pub enum PluginState { Loaded, Disabled, Failed(String) }`
  - `pub struct PluginStatus { pub id: String, pub name: String, pub version: String, pub runtime: PluginRuntime, pub state: PluginState }`

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn manifest_permissions_gate_actions_and_events() {
    let manifest = PluginManifest {
        id: "echo".into(),
        name: "Echo".into(),
        version: "0.1.0".into(),
        runtime: PluginRuntime::Service,
        permissions: PluginPermissions {
            actions: vec!["echo.*".into()],
            events: vec!["window.focused".into()],
            ..Default::default()
        },
    };
    assert!(manifest.validate().is_empty());
    assert!(manifest.allows_action("echo.ping"));
    assert!(!manifest.allows_action("windows.toggle-sticky"));
    assert!(manifest.allows_event("window.focused"));
    assert!(!manifest.allows_event("workspace.activated"));
}

#[test]
fn pattern_matches_supports_a_trailing_star() {
    assert!(pattern_matches("echo.*", "echo.ping"));
    assert!(pattern_matches("*", "anything"));
    assert!(!pattern_matches("echo.*", "echos.ping"));
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-core manifest_permissions_gate_actions_and_events`
Expected: FAIL (types not defined).

- [ ] **Step 3: Implement the types and helpers**

Use serde derives and `#[serde(default)]` on every optional permission. `validate` reports empty ids/names/versions and action/event patterns that are empty or contain whitespace. `pattern_matches` splits on a single trailing `*`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-core`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-companion/companion-core/src/lib.rs
git commit -m "feat(companion): plugin manifest and host types"
```

---

### Task 2: Runtime-mutable registry

**Files:**
- Modify: `loom-companion/companion-core/src/lib.rs`
- Test: `loom-companion/companion-core/src/lib.rs`

**Interfaces:**
- Consumes: `Context`, `EventSubscription`.
- Produces:
  - `#[derive(Clone)] pub struct RegistryHandle(Arc<RwLock<BTreeMap<String, Arc<dyn Context>>>>)`
  - `impl Registry { pub fn handle(&self) -> RegistryHandle }`
  - `impl RegistryHandle { pub fn register(&self, context: impl Context + 'static); pub fn register_checked(&self, context: impl Context + 'static) -> Result<(), String>; pub fn unregister(&self, namespace: &str) -> bool; pub fn contains(&self, namespace: &str) -> bool; pub fn namespaces(&self) -> Vec<String> }`
  - `Context::namespace(&self) -> &str` (was `&'static str`, needed by runtime-named service plugins; every existing impl returning a literal still compiles)
  - `Registry::register(&self, …)` and `Registry::call(&self, …)` keep working through the shared map.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn registry_handle_registers_and_unregisters_at_runtime() {
    let registry = Registry::new();
    let handle = registry.shared_handle();
    handle.register(EchoContext::default());
    assert!(handle.contains("echo"));
    let namespaces = registry.namespaces();
    assert!(namespaces.contains(&"echo".to_owned()));
    assert!(handle.unregister("echo"));
    assert!(!handle.contains("echo"));
    assert!(!handle.unregister("echo"));
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-core registry_handle_registers_and_unregisters_at_runtime`
Expected: FAIL (`RegistryHandle` not defined).

- [ ] **Step 3: Implement**

Move the context map into `Arc<RwLock<BTreeMap<String, Arc<dyn Context>>>>`; `Registry` keeps `observer`, `recorder`, `started` and `socket`. `register` inserts by namespace and returns `()`; `register_checked` returns `Err` when the namespace already exists (used by the plugin manager to honour Review Focus 4). Dispatch clones the `Arc<dyn Context>` under a short read lock and **releases the lock before calling**, so a context may call back into the registry (the `plugins.*` context does exactly that) without deadlocking - this satisfies Review Focus 5. Change `Context::namespace` to return `&str` and fix the few places that assume `'static`.

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-core`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-companion/companion-core/src/lib.rs
git commit -m "feat(companion): runtime-mutable registry handle"
```

---

### Task 3: Plugin manager and compiled adapter

**Files:**
- Create: `loom-companion/companion-plugin/Cargo.toml`, `loom-companion/companion-plugin/src/lib.rs`
- Modify: `loom-companion/Cargo.toml` (workspace members)
- Test: `loom-companion/companion-plugin/src/lib.rs`

**Interfaces:**
- Consumes: `PluginManifest`, `PluginStatus`, `PluginState`, `RegistryHandle`, `EventBus`, `Context`.
- Produces:
  - `pub type ContextFactory = Box<dyn Fn() -> Box<dyn Context> + Send + Sync>`
  - `enum PluginSource { Compiled(ContextFactory) }` (Task 4 extends it with `Service(PathBuf)`)
  - `pub struct PluginManager`
  - `impl PluginManager { pub fn new(registry: RegistryHandle, bus: EventBus) -> Self; pub fn register_compiled(&mut self, manifest: PluginManifest, factory: ContextFactory) -> Result<(), String>; pub fn load(&mut self, id: &str) -> Result<(), String>; pub fn unload(&mut self, id: &str) -> Result<(), String>; pub fn reload(&mut self, id: &str) -> Result<(), String>; pub fn enable(&mut self, id: &str) -> Result<(), String>; pub fn disable(&mut self, id: &str) -> Result<(), String>; pub fn list(&self) -> Vec<PluginStatus>; pub fn status(&self, id: &str) -> Option<PluginStatus> }`
  - `pub fn audit_log(&self) -> Vec<AuditEntry>` and `pub struct AuditEntry { pub timestamp_ms: u64, pub plugin: String, pub action: String, pub allowed: bool }`

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn compiled_plugin_loads_and_unloads() {
    let registry = Registry::new();
    let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
    manager.register_compiled(manifest("echo", &["echo.*"]), Box::new(|| Box::new(EchoContext::default()))).unwrap();
    manager.load("echo").unwrap();
    assert!(registry.shared_handle().contains("echo"));
    assert_eq!(manager.status("echo").unwrap().state, PluginState::Loaded);
    manager.unload("echo").unwrap();
    assert!(!registry.shared_handle().contains("echo"));
    assert_eq!(manager.status("echo").unwrap().state, PluginState::Disabled);
}

#[test]
fn a_plugin_cannot_claim_another_namespace() {
    let registry = Registry::new();
    let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
    manager.register_compiled(manifest("echo", &["other.*"]), Box::new(|| Box::new(EchoContext::default()))).unwrap();
    let err = manager.load("echo").unwrap_err();
    assert!(err.contains("namespace"), "{err}");
    assert!(!registry.shared_handle().contains("echo"));
}

#[test]
fn a_panicking_plugin_does_not_kill_the_manager() {
    let registry = Registry::new();
    let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
    manager.register_compiled(manifest("boom", &["boom.*"]), Box::new(|| Box::new(PanickingContext))).unwrap();
    manager.load("boom").unwrap();
    let err = registry.shared_handle().call("boom", "explode", &json!({}));
    assert!(err.is_err());
    assert!(matches!(manager.status("boom").unwrap().state, PluginState::Failed(_)));
    manager.unload("boom").unwrap();
}
```

- [ ] **Step 2: Run the tests to verify they fail**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-plugin`
Expected: FAIL to compile (crate and types do not exist).

- [ ] **Step 3: Implement**

`PluginManager` keeps `BTreeMap<String, LoadedPlugin>` where `LoadedPlugin { manifest, factory, context: Option<Arc<dyn Context>>, subscription: Option<EventSubscription>, state: PluginState, enabled: bool }`. `load` builds the context, checks `manifest.allows_action("<namespace>.<action>")` for every action it declares (and the namespace itself), registers it through `RegistryHandle::register_checked`, subscribes to `manifest.permissions.events`, and records the audit entry. Calls are wrapped in `std::panic::catch_unwind(AssertUnwindSafe(...))`; a panic marks the plugin `Failed` and returns an error instead of unwinding through the daemon. `unload` drops the subscription and unregisters. `reload` = unload + load. `enable`/`disable` set `enabled` and load/unload. Event forwarding calls an additive `Context::on_event(&self, _event: &Event)` default method (add it to `companion-core`).

- [ ] **Step 4: Run the tests to verify they pass**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-plugin`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-companion/Cargo.toml loom-companion/companion-plugin loom-companion/companion-core/src/lib.rs
git commit -m "feat(plugin): manager and compiled adapter"
```

---

### Task 4: UDS service adapter

**Files:**
- Create: `loom-companion/companion-plugin/src/service.rs`
- Test: `loom-companion/companion-plugin/src/service.rs`

**Interfaces:**
- Consumes: `PluginManifest`, `Context`, `ActionInfo`, `EventBus`.
- Produces:
  - `pub struct ServiceClient { pub fn connect(socket: &Path) -> Result<Self, String>; pub fn describe(&mut self) -> Result<Vec<ActionInfo>, String>; pub fn call(&mut self, action: &str, params: &Value) -> Result<Value, String> }`
  - `pub struct ServiceContext` implementing `Context` (namespace = manifest id), with `pub fn new(manifest: PluginManifest, socket: PathBuf, bus: EventBus) -> Result<Self, String>`
  - `PluginSource::Service(PathBuf)` and `PluginManager::register_service(&mut self, manifest: PluginManifest, socket: PathBuf) -> Result<(), String>`
  - Wire protocol (JSON lines over UDS, version 1): request `{"kind":"describe"}` → `{"kind":"description","protocol":"loom-plugin","version":1,"actions":[…]}`; `{"kind":"call","id":N,"action":"ns.action","params":{}}` → `{"kind":"value","id":N,"value":…}` or `{"kind":"error","id":N,"code":"…","message":"…"}`; `{"kind":"subscribe","topics":[…]}` → events `{"kind":"event","topic":"…","payload":{…}}`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn service_context_forwards_calls_over_uds() {
    let dir = std::env::temp_dir().join(format!("loom-plugin-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let socket = dir.join("echo.sock");
    spawn_fake_service(&socket, |request| match request["kind"].as_str() {
        Some("describe") => json!({"kind":"description","protocol":"loom-plugin","version":1,"actions":[{"name":"ping","description":"Ping","params":[],"permissions":[]}]}),
        Some("call") => json!({"kind":"value","id":request["id"],"value":{"pong":true}}),
        _ => json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}),
    });
    let manifest = manifest("echo", &["echo.*"]);
    let mut context = ServiceContext::new(manifest, socket, EventBus::new()).unwrap();
    assert_eq!(context.actions()[0].name, "ping");
    assert_eq!(context.call("ping", &json!({})).unwrap(), json!({"pong":true}));
}

#[test]
fn a_dropped_service_connection_is_an_error_not_a_stall() {
    // Connect to a fake service, then stop it before the call.
    // The call must return Err within the read timeout, never block.
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-plugin service_context_forwards_calls_over_uds`
Expected: FAIL (`ServiceClient`/`ServiceContext` not defined).

- [ ] **Step 3: Implement**

The client sets a read/write timeout (2 s), caps a response line at 1 MiB, and maps protocol errors to `Err`. `ServiceContext::call` prefixes the action with its namespace and checks the manifest. A background reconnect thread re-establishes the connection and re-subscribes on `EventBus` topics; a failed service marks the plugin `Failed` and leaves the daemon usable.

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-plugin service_context_forwards_calls_over_uds`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-companion/companion-plugin
git commit -m "feat(plugin): UDS service adapter"
```

---

### Task 5: `plugins.*` diagnostics and control

**Files:**
- Create: `loom-companion/companion-plugin/src/context.rs`
- Test: `loom-companion/companion-plugin/src/context.rs`

**Interfaces:**
- Consumes: `PluginManager`, `Context`, `ActionInfo`.
- Produces: `pub struct Plugins` implementing `Context` (namespace `plugins`) with actions `list`, `status <id>`, `enable <id>`, `disable <id>`, `reload <id?>`, `explain <id>`; `pub fn new(manager: Arc<Mutex<PluginManager>>) -> Self`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn plugins_context_lists_and_toggles() {
    let registry = Registry::new();
    let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
    manager.register_compiled(manifest("echo", &["echo.*"]), Box::new(|| Box::new(EchoContext::default()))).unwrap();
    let context = Plugins::new(Arc::new(Mutex::new(manager)));
    let listed = context.call("list", &json!({})).unwrap();
    assert_eq!(listed["plugins"][0]["id"], "echo");
    context.call("enable", &json!({"id":"echo"})).unwrap();
    assert!(registry.shared_handle().contains("echo"));
    context.call("disable", &json!({"id":"echo"})).unwrap();
    assert!(!registry.shared_handle().contains("echo"));
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-plugin plugins_context_lists_and_toggles`
Expected: FAIL (`Plugins` not defined).

- [ ] **Step 3: Implement**

Each action validates its `id` argument and returns a JSON object; unknown ids are an `Err` with the id in the message. Mutating actions take the manager lock, call the manager and release it before any event publication.

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-plugin plugins_context_lists_and_toggles`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-companion/companion-plugin
git commit -m "feat(plugin): plugins context"
```

---

### Task 6: Config section and reload report

**Files:**
- Modify: `loom-companion/companion-config/src/lib.rs`
- Test: `loom-companion/companion-config/src/lib.rs`

**Interfaces:**
- Consumes: `PluginPermissions`.
- Produces:
  - `pub struct PluginConfig { pub enabled: bool, pub socket: Option<PathBuf>, pub permissions: PluginPermissions }` (serde defaults; `enabled` defaults true)
  - `ConfigFile { …, #[serde(default)] pub plugins: BTreeMap<String, PluginConfig> }`
  - `ConfigTarget::apply_plugins(&self, plugins: &BTreeMap<String, PluginConfig>) -> Result<usize, String>`
  - `ReloadReport { …, pub plugins: usize }`

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn parses_and_validates_the_plugins_section() {
    let file: ConfigFile = serde_json::from_str(r#"{"plugins":{"echo":{"socket":"/run/user/1000/echo.sock","permissions":{"actions":["echo.*"],"events":["window.*"]}}}}"#).unwrap();
    assert!(file.validate().is_empty());
    assert_eq!(file.plugins["echo"].permissions.actions, vec!["echo.*"]);

    let bad: ConfigFile = serde_json::from_str(r#"{"plugins":{"":{"socket":""}}}"#).unwrap();
    assert!(!bad.validate().is_empty());
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-config parses_and_validates_the_plugins_section`
Expected: FAIL (no `plugins` field).

- [ ] **Step 3: Implement**

Add the field with `#[serde(default)]`, validate ids and patterns, and extend `ReloadReport` (count applied plugins). `apply_plugins` is a new required method on `ConfigTarget`; update every implementor (daemon target and test doubles).

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-config`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-companion/companion-config/src/lib.rs
git commit -m "feat(companion): plugins config section"
```

---

### Task 7: Daemon wiring and hot reload

**Files:**
- Modify: `loom-companion/companion-daemon/src/lib.rs`, `loom-companion/companion-daemon/Cargo.toml`
- Test: `loom-companion/companion-daemon/src/lib.rs`

**Interfaces:**
- Consumes: `PluginManager`, `Plugins`, `PluginConfig`, `RegistryHandle`, `EventBus`.
- Produces: `Runtime.plugins: Arc<Mutex<PluginManager>>`; `DaemonConfigTarget::apply_plugins`; startup `apply_plugins_startup`.

- [ ] **Step 1: Write the failing test**

```rust
#[test]
fn config_reload_loads_and_unloads_a_service_plugin() {
    // Extend the existing config test (companion-daemon/src/lib.rs:714) and reuse
    // its temp_socket/runtime helpers: write a config with
    // {"plugins":{"echo":{"enabled":false,"socket":"<temp socket>"}}}, apply it, and
    // assert registry.shared_handle().contains("echo") is false. Rewrite with enabled:true,
    // apply again, and assert report.plugins == 1 and the namespace is present.
}
```

- [ ] **Step 2: Run the test to verify it fails**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-daemon config_reload_loads_and_unloads_a_service_plugin`
Expected: FAIL (no plugins wiring).

- [ ] **Step 3: Implement**

`build_registry_with_bus` creates the manager over `registry.shared_handle()` and the bus, registers the `plugins` context, and stores the manager in `Runtime`. `DaemonConfigTarget::apply_plugins` diffs the config map against the manager (new ids load, removed ids unload, changed socket/permissions reload, `enabled` toggles) and returns the applied count. The daemon unloads every plugin on shutdown.

- [ ] **Step 4: Run the test to verify it passes**

Run: `cargo test --manifest-path loom-companion/Cargo.toml -p companion-daemon`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add loom-companion/companion-daemon
git commit -m "feat(companion): wire plugins into the daemon"
```

---

### Task 8: Docs and full verification

**Files:**
- Modify: `docs/PLUGINS.md`, `loom-companion/README.md`

- [ ] **Step 1: Update the docs**

Add the v1 status to `PLUGINS.md` (manager, compiled and UDS adapters, `plugins.*`, config section; native/WASM still experimental/not implemented), the `plugins` config example to the companion README, and the `plugins.*` actions to its context list.

- [ ] **Step 2: Run the full verification**

```sh
cargo test --manifest-path loom-companion/Cargo.toml --workspace
cargo fmt --check --manifest-path loom-companion/Cargo.toml
cargo clippy --manifest-path loom-companion/Cargo.toml --all-targets
```

Expected: all pass.

- [ ] **Step 3: Commit**

```bash
git add docs/PLUGINS.md loom-companion/README.md
git commit -m "docs: record the plugin system v1"
```
