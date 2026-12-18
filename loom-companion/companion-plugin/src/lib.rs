//! Plugin manager and adapters for `loom-companion`.
//!
//! The manager owns the plugin lifecycle (register, load, unload, reload,
//! enable, disable) and bridges plugin [`Context`] implementations into the
//! runtime-mutable [`RegistryHandle`]: first-party modules compiled into the
//! daemon and external services reached over a Unix socket. Manifest
//! permissions gate both the actions a plugin exposes and the events it
//! receives, and every call into plugin code is guarded so a panic marks that
//! plugin failed instead of unwinding through the daemon.

use std::any::Any;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use companion_core::{
    ActionInfo, Context, Event, EventBus, EventRecv, PluginManifest, PluginState, PluginStatus,
    RegistryHandle, Step, now_millis, pattern_matches,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod context;
mod service;

pub use context::Plugins;
pub use service::{ServiceClient, ServiceContext};

/// Builds a fresh context for a plugin instance.
pub type ContextFactory = Box<dyn Fn() -> Box<dyn Context> + Send + Sync>;

/// Where a plugin's context comes from.
pub enum PluginSource {
    /// First-party module compiled into the daemon.
    Compiled(ContextFactory),
    /// External process reached over a Unix socket.
    Service(PathBuf),
}

/// One decision recorded by the manager for later inspection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AuditEntry {
    /// Wall-clock time of the decision, in milliseconds since the Unix epoch.
    pub timestamp_ms: u64,
    /// Plugin id the decision applies to.
    pub plugin: String,
    /// What was attempted (`load`, `unload`, `namespace:echo`, ...).
    pub action: String,
    /// Whether the attempt was permitted.
    pub allowed: bool,
}

/// Shared failure slot between the manager and the contexts it registered.
///
/// A guarded call that panics writes the message here, so `status`/`list`
/// report `Failed` even though the registry still holds the context.
type Failure = Arc<Mutex<Option<String>>>;

fn new_failure() -> Failure {
    Arc::new(Mutex::new(None))
}

fn mark_failed(failure: &Failure, message: impl Into<String>) {
    if let Ok(mut slot) = failure.lock() {
        *slot = Some(message.into());
    }
}

fn clear_failed(failure: &Failure) {
    if let Ok(mut slot) = failure.lock() {
        *slot = None;
    }
}

fn failure_message(failure: &Failure) -> Option<String> {
    failure.lock().ok().and_then(|slot| slot.clone())
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown panic".to_owned()
    }
}

/// Runs plugin code, turning a panic into an error and a failure mark.
fn guarded<T>(
    failure: &Failure,
    plugin: &str,
    what: &str,
    body: impl FnOnce() -> T,
) -> Result<T, String> {
    match catch_unwind(AssertUnwindSafe(body)) {
        Ok(value) => Ok(value),
        Err(payload) => {
            let message = format!(
                "plugin `{plugin}` panicked in {what}: {}",
                panic_message(payload.as_ref())
            );
            mark_failed(failure, message.clone());
            Err(message)
        }
    }
}

/// Context wrapper registered in the registry for one loaded plugin.
///
/// It caches the namespace (so registry dispatch never calls into plugin code
/// just to name it) and guards every other plugin call.
struct PluginContext {
    id: String,
    namespace: String,
    inner: Arc<dyn Context>,
    failure: Failure,
}

impl PluginContext {
    fn guard<T>(&self, what: &str, body: impl FnOnce() -> T) -> Result<T, String> {
        guarded(&self.failure, &self.id, what, body)
    }
}

impl Context for PluginContext {
    fn namespace(&self) -> &str {
        &self.namespace
    }

    fn actions(&self) -> Vec<ActionInfo> {
        self.guard("actions()", || self.inner.actions())
            .unwrap_or_default()
    }

    fn call(&self, action: &str, params: &Value) -> Result<Value, String> {
        match self.guard(&format!("`{action}`"), || self.inner.call(action, params)) {
            Ok(result) => result,
            Err(message) => Err(message),
        }
    }

    fn on_event(&self, event: &Event) {
        let _ = self.guard("on_event()", || self.inner.on_event(event));
    }

    fn sequence(&self, name: &str) -> Option<Vec<Step>> {
        self.guard("sequence()", || self.inner.sequence(name))
            .ok()
            .flatten()
    }

    fn matched_steps(&self, window: Option<u64>) -> Option<Result<Vec<Step>, String>> {
        self.guard("matched_steps()", || self.inner.matched_steps(window))
            .ok()
            .flatten()
    }

    fn event_steps(
        &self,
        event: &str,
        workspace: Option<&Value>,
    ) -> Option<Result<Vec<Step>, String>> {
        self.guard("event_steps()", || self.inner.event_steps(event, workspace))
            .ok()
            .flatten()
    }
}

/// Events queued per plugin before the bus treats it as slow.
const EVENT_QUEUE: usize = 64;
/// How long the forwarding thread waits before checking its stop flag.
const EVENT_POLL: Duration = Duration::from_millis(50);

/// Owning handle for one plugin's event-forwarding thread.
///
/// Dropping it stops the thread and with it the `EventSubscription`, which
/// unsubscribes from the bus.
struct PluginSubscription {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Drop for PluginSubscription {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn subscribe_events(
    bus: &EventBus,
    topics: Vec<String>,
    context: Arc<dyn Context>,
    failure: Failure,
    id: &str,
) -> PluginSubscription {
    let subscription = bus.subscribe(topics, EVENT_QUEUE);
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let thread_id = id.to_owned();
    let handle = thread::spawn(move || {
        while !thread_stop.load(Ordering::Relaxed) {
            match subscription.recv_timeout(EVENT_POLL) {
                EventRecv::Event(event) => {
                    // `PluginContext::on_event` catches its own panic and only
                    // records it, so the failure slot is checked as well: a
                    // panicking handler must stop forwarding, not keep
                    // receiving events forever.
                    let failed = guarded(&failure, &thread_id, "on_event()", || {
                        context.on_event(&event)
                    })
                    .is_err();
                    if failed || failure_message(&failure).is_some() {
                        break;
                    }
                }
                EventRecv::Timeout => {}
                EventRecv::Closed => break,
            }
        }
    });
    PluginSubscription {
        stop,
        handle: Some(handle),
    }
}

/// One plugin known to the manager.
struct LoadedPlugin {
    manifest: PluginManifest,
    source: PluginSource,
    context: Option<Arc<dyn Context>>,
    subscription: Option<PluginSubscription>,
    state: PluginState,
    enabled: bool,
    failure: Failure,
}

/// Owns plugin lifecycles and wires them into the registry and event bus.
pub struct PluginManager {
    registry: RegistryHandle,
    bus: EventBus,
    plugins: BTreeMap<String, LoadedPlugin>,
    audit: Vec<AuditEntry>,
}

impl PluginManager {
    pub fn new(registry: RegistryHandle, bus: EventBus) -> Self {
        Self {
            registry,
            bus,
            plugins: BTreeMap::new(),
            audit: Vec::new(),
        }
    }

    /// Registers a plugin whose context is built by `factory`.
    pub fn register_compiled(
        &mut self,
        manifest: PluginManifest,
        factory: ContextFactory,
    ) -> Result<(), String> {
        self.register(manifest, PluginSource::Compiled(factory))
    }

    /// Registers a plugin served by an external process on `socket`.
    ///
    /// The service is connected and described when the plugin is loaded, not
    /// here, so registration stays cheap and a missing service only fails its
    /// own plugin.
    pub fn register_service(
        &mut self,
        manifest: PluginManifest,
        socket: PathBuf,
    ) -> Result<(), String> {
        self.register(manifest, PluginSource::Service(socket))
    }

    fn register(&mut self, manifest: PluginManifest, source: PluginSource) -> Result<(), String> {
        let problems = manifest.validate();
        if !problems.is_empty() {
            return Err(format!(
                "invalid plugin manifest `{}`: {}",
                manifest.id,
                problems.join("; ")
            ));
        }
        if self.plugins.contains_key(&manifest.id) {
            return Err(format!("plugin `{}` is already registered", manifest.id));
        }
        self.plugins.insert(
            manifest.id.clone(),
            LoadedPlugin {
                manifest,
                source,
                context: None,
                subscription: None,
                state: PluginState::Disabled,
                enabled: true,
                failure: new_failure(),
            },
        );
        Ok(())
    }

    /// Loads a registered plugin into the registry and subscribes its events.
    ///
    /// A disabled plugin is refused; [`Self::enable`] is the way to load one.
    pub fn load(&mut self, id: &str) -> Result<(), String> {
        let registry = self.registry.clone();
        let bus = self.bus.clone();
        let outcome = match self.plugins.get_mut(id) {
            Some(plugin) if !plugin.enabled => Err(format!("plugin `{id}` is disabled")),
            Some(plugin) => load_plugin(plugin, &registry, &bus),
            None => Err(format!("unknown plugin `{id}`")),
        };
        match &outcome {
            Ok(()) => self.record(id, "load", true),
            Err(message) => self.record(id, format!("load: {message}"), false),
        }
        outcome
    }

    /// Unloads a plugin: stops event forwarding and removes its namespace.
    pub fn unload(&mut self, id: &str) -> Result<(), String> {
        let registry = self.registry.clone();
        let outcome = match self.plugins.get_mut(id) {
            Some(plugin) => {
                let namespace = plugin
                    .context
                    .as_ref()
                    .map(|context| context.namespace().to_owned());
                plugin.subscription = None;
                if let Some(namespace) = namespace {
                    registry.unregister(&namespace);
                }
                plugin.context = None;
                clear_failed(&plugin.failure);
                plugin.state = PluginState::Disabled;
                Ok(())
            }
            None => Err(format!("unknown plugin `{id}`")),
        };
        if outcome.is_ok() {
            self.record(id, "unload", true);
        }
        outcome
    }

    /// Unloads then loads a plugin, rebuilding its context.
    pub fn reload(&mut self, id: &str) -> Result<(), String> {
        self.unload(id)?;
        self.load(id)
    }

    /// Unloads a plugin and forgets it entirely.
    ///
    /// After this the id can be registered again with a different manifest or
    /// socket, which is how config reload reconfigures a plugin.
    pub fn unregister(&mut self, id: &str) -> Result<(), String> {
        if !self.plugins.contains_key(id) {
            return Err(format!("unknown plugin `{id}`"));
        }
        self.unload(id)?;
        self.plugins.remove(id);
        self.record(id, "unregister", true);
        Ok(())
    }

    /// The manifest a registered plugin was created with.
    pub fn manifest(&self, id: &str) -> Option<&PluginManifest> {
        self.plugins.get(id).map(|plugin| &plugin.manifest)
    }

    /// The service socket of a registered plugin, when it runs out of process.
    pub fn service_socket(&self, id: &str) -> Option<&Path> {
        match &self.plugins.get(id)?.source {
            PluginSource::Service(socket) => Some(socket),
            PluginSource::Compiled(_) => None,
        }
    }

    /// Enables a plugin and loads it.
    pub fn enable(&mut self, id: &str) -> Result<(), String> {
        match self.plugins.get_mut(id) {
            Some(plugin) => plugin.enabled = true,
            None => return Err(format!("unknown plugin `{id}`")),
        }
        self.load(id)
    }

    /// Disables a plugin and unloads it.
    pub fn disable(&mut self, id: &str) -> Result<(), String> {
        match self.plugins.get_mut(id) {
            Some(plugin) => plugin.enabled = false,
            None => return Err(format!("unknown plugin `{id}`")),
        }
        self.unload(id)
    }

    /// Every registered plugin, sorted by id.
    pub fn list(&self) -> Vec<PluginStatus> {
        self.plugins.values().map(plugin_status).collect()
    }

    /// One plugin's status, if it is registered.
    pub fn status(&self, id: &str) -> Option<PluginStatus> {
        self.plugins.get(id).map(plugin_status)
    }

    /// Every audit decision recorded so far, oldest first.
    pub fn audit_log(&self) -> Vec<AuditEntry> {
        self.audit.clone()
    }

    /// Audit decisions for one plugin, oldest first.
    ///
    /// Filtering happens before cloning so a large audit log is not copied
    /// just to report one plugin.
    pub fn audit_for(&self, plugin: &str) -> Vec<AuditEntry> {
        self.audit
            .iter()
            .filter(|entry| entry.plugin == plugin)
            .cloned()
            .collect()
    }

    fn record(&mut self, plugin: &str, action: impl Into<String>, allowed: bool) {
        self.audit.push(AuditEntry {
            timestamp_ms: now_millis(),
            plugin: plugin.to_owned(),
            action: action.into(),
            allowed,
        });
    }
}

fn plugin_status(plugin: &LoadedPlugin) -> PluginStatus {
    PluginStatus {
        id: plugin.manifest.id.clone(),
        name: plugin.manifest.name.clone(),
        version: plugin.manifest.version.clone(),
        runtime: plugin.manifest.runtime,
        state: effective_state(plugin),
        enabled: plugin.enabled,
    }
}

fn effective_state(plugin: &LoadedPlugin) -> PluginState {
    match failure_message(&plugin.failure) {
        Some(message) => PluginState::Failed(message),
        None => plugin.state.clone(),
    }
}

fn load_plugin(
    plugin: &mut LoadedPlugin,
    registry: &RegistryHandle,
    bus: &EventBus,
) -> Result<(), String> {
    let id = plugin.manifest.id.clone();
    if plugin.context.is_some() {
        // Already loaded and healthy: nothing to do. A recorded failure (for
        // example a panicking action) keeps the context registered, so it is
        // dropped and rebuilt instead of returning Ok with a stale failure.
        if matches!(plugin.state, PluginState::Loaded) && failure_message(&plugin.failure).is_none()
        {
            return Ok(());
        }
        let namespace = plugin
            .context
            .as_ref()
            .map(|context| context.namespace().to_owned());
        plugin.subscription = None;
        if let Some(namespace) = namespace {
            registry.unregister(&namespace);
        }
        plugin.context = None;
    }
    clear_failed(&plugin.failure);
    plugin.state = PluginState::Disabled;

    let inner: Arc<dyn Context> = match &plugin.source {
        PluginSource::Compiled(factory) => {
            let boxed = match guarded(&plugin.failure, &id, "factory()", factory) {
                Ok(context) => context,
                Err(message) => {
                    plugin.state = PluginState::Failed(message.clone());
                    return Err(message);
                }
            };
            Arc::from(boxed)
        }
        PluginSource::Service(socket) => {
            let context =
                match ServiceContext::new(plugin.manifest.clone(), socket.clone(), bus.clone()) {
                    Ok(context) => context,
                    Err(message) => {
                        plugin.state = PluginState::Failed(message.clone());
                        return Err(message);
                    }
                };
            context.attach_failure(Arc::clone(&plugin.failure));
            Arc::new(context)
        }
    };

    let namespace = match guarded(&plugin.failure, &id, "namespace()", || {
        inner.namespace().to_owned()
    }) {
        Ok(namespace) => namespace,
        Err(message) => {
            plugin.state = PluginState::Failed(message.clone());
            return Err(message);
        }
    };
    let actions = match guarded(&plugin.failure, &id, "actions()", || inner.actions()) {
        Ok(actions) => actions,
        Err(message) => {
            plugin.state = PluginState::Failed(message.clone());
            return Err(message);
        }
    };
    if let Err(message) = check_permissions(&plugin.manifest, &namespace, &actions) {
        plugin.state = PluginState::Failed(message.clone());
        return Err(message);
    }

    let context: Arc<dyn Context> = Arc::new(PluginContext {
        id: id.clone(),
        namespace,
        inner,
        failure: Arc::clone(&plugin.failure),
    });
    if let Err(message) = registry.register_checked(Arc::clone(&context)) {
        plugin.state = PluginState::Failed(message.clone());
        return Err(message);
    }

    let topics = plugin.manifest.permissions.events.clone();
    if !topics.is_empty() {
        plugin.subscription = Some(subscribe_events(
            bus,
            topics,
            Arc::clone(&context),
            Arc::clone(&plugin.failure),
            &id,
        ));
    }
    plugin.context = Some(context);
    plugin.state = PluginState::Loaded;
    Ok(())
}

/// Checks that the manifest covers the namespace and every action in it.
fn check_permissions(
    manifest: &PluginManifest,
    namespace: &str,
    actions: &[ActionInfo],
) -> Result<(), String> {
    if namespace.trim().is_empty() {
        return Err(format!(
            "plugin `{}` declares an empty namespace",
            manifest.id
        ));
    }
    // The namespace itself is checked too: a manifest that grants no action
    // in it must not claim it, even when the context declares no actions.
    if !namespace_covered(manifest, namespace) {
        return Err(format!(
            "plugin `{}` may not use namespace `{namespace}`: its action permissions do not cover it",
            manifest.id
        ));
    }
    for action in actions {
        let name = format!("{namespace}.{}", action.name);
        if !manifest.allows_action(&name) {
            return Err(format!(
                "plugin `{}` may not expose `{name}` in namespace `{namespace}`: \
                 the action is not permitted by its manifest",
                manifest.id
            ));
        }
    }
    Ok(())
}

fn namespace_covered(manifest: &PluginManifest, namespace: &str) -> bool {
    let probe = format!("{namespace}.");
    manifest.permissions.actions.iter().any(|pattern| {
        let prefix = pattern.strip_suffix('*').unwrap_or(pattern);
        pattern_matches(pattern, namespace)
            || prefix.starts_with(&probe)
            || probe.starts_with(prefix)
    })
}

#[cfg(test)]
// The task brief's tests construct the unit context with `default()`.
#[allow(clippy::default_constructed_unit_structs)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use companion_core::{
        ActionInfo, Context, Event, EventBus, PluginManifest, PluginPermissions, PluginRuntime,
        PluginState, Registry,
    };
    use serde_json::{Value, json};

    use super::PluginManager;

    fn manifest(id: &str, actions: &[&str]) -> PluginManifest {
        PluginManifest {
            id: id.to_owned(),
            name: id.to_owned(),
            version: "0.1.0".to_owned(),
            runtime: PluginRuntime::Compiled,
            permissions: PluginPermissions {
                actions: actions.iter().map(|action| (*action).to_owned()).collect(),
                ..PluginPermissions::default()
            },
        }
    }

    #[derive(Default)]
    struct EchoContext;

    impl Context for EchoContext {
        fn namespace(&self) -> &str {
            "echo"
        }

        fn actions(&self) -> Vec<ActionInfo> {
            vec![ActionInfo::new("say", "Echoes its parameters")]
        }

        fn call(&self, action: &str, params: &Value) -> Result<Value, String> {
            match action {
                "say" => Ok(params.clone()),
                other => Err(format!("unknown action `echo.{other}`")),
            }
        }
    }

    struct EventContext {
        seen: Arc<Mutex<Vec<String>>>,
    }

    impl Context for EventContext {
        fn namespace(&self) -> &str {
            "events"
        }

        fn actions(&self) -> Vec<ActionInfo> {
            Vec::new()
        }

        fn call(&self, _action: &str, _params: &Value) -> Result<Value, String> {
            Ok(Value::Null)
        }

        fn on_event(&self, event: &Event) {
            self.seen.lock().unwrap().push(event.event.clone());
        }
    }

    struct PanickingContext;

    impl Context for PanickingContext {
        fn namespace(&self) -> &str {
            "boom"
        }

        fn actions(&self) -> Vec<ActionInfo> {
            vec![ActionInfo::new("explode", "Panics")]
        }

        fn call(&self, _action: &str, _params: &Value) -> Result<Value, String> {
            panic!("boom context exploded")
        }
    }

    struct PanickingEventContext;

    impl Context for PanickingEventContext {
        fn namespace(&self) -> &str {
            "events"
        }

        fn actions(&self) -> Vec<ActionInfo> {
            Vec::new()
        }

        fn call(&self, _action: &str, _params: &Value) -> Result<Value, String> {
            Ok(Value::Null)
        }

        fn on_event(&self, _event: &Event) {
            panic!("event handler exploded")
        }
    }

    #[test]
    fn compiled_plugin_loads_and_unloads() {
        let registry = Registry::new();
        let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        manager.load("echo").unwrap();
        assert!(registry.shared_handle().contains("echo"));
        assert_eq!(manager.status("echo").unwrap().state, PluginState::Loaded);
        manager.unload("echo").unwrap();
        assert!(!registry.shared_handle().contains("echo"));
        assert_eq!(manager.status("echo").unwrap().state, PluginState::Disabled);
    }

    #[test]
    fn a_plugin_can_be_unregistered_and_registered_again() {
        let registry = Registry::new();
        let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        manager.load("echo").unwrap();
        assert_eq!(manager.manifest("echo").unwrap().id, "echo");
        assert_eq!(manager.service_socket("echo"), None);

        manager.unregister("echo").unwrap();
        assert!(!registry.shared_handle().contains("echo"));
        assert!(manager.status("echo").is_none());
        assert!(manager.unregister("echo").is_err());

        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        manager.load("echo").unwrap();
        assert!(registry.shared_handle().contains("echo"));
        manager.unregister("echo").unwrap();
    }

    #[test]
    fn a_plugin_cannot_claim_another_namespace() {
        let registry = Registry::new();
        let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("echo", &["other.*"]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        let err = manager.load("echo").unwrap_err();
        assert!(err.contains("namespace"), "{err}");
        assert!(!registry.shared_handle().contains("echo"));
    }

    #[test]
    fn a_panicking_plugin_does_not_kill_the_manager() {
        let registry = Registry::new();
        let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("boom", &["boom.*"]),
                Box::new(|| Box::new(PanickingContext)),
            )
            .unwrap();
        manager.load("boom").unwrap();
        let err = registry.shared_handle().call("boom", "explode", &json!({}));
        assert!(err.is_err());
        assert!(matches!(
            manager.status("boom").unwrap().state,
            PluginState::Failed(_)
        ));
        manager.unload("boom").unwrap();
    }

    #[test]
    fn subscribed_events_reach_the_plugin_context() {
        let registry = Registry::new();
        let bus = EventBus::new();
        let mut manager = PluginManager::new(registry.shared_handle(), bus.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let factory_seen = Arc::clone(&seen);
        let mut event_manifest = manifest("events", &["events.*"]);
        event_manifest.permissions.events = vec!["ping".to_owned()];
        manager
            .register_compiled(
                event_manifest,
                Box::new(move || {
                    Box::new(EventContext {
                        seen: Arc::clone(&factory_seen),
                    })
                }),
            )
            .unwrap();
        manager.load("events").unwrap();
        assert_eq!(bus.subscriber_count(), 1);

        bus.publish(Event::new("ping", json!({"n": 1})));
        for _ in 0..100 {
            if !seen.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*seen.lock().unwrap(), vec!["ping".to_owned()]);

        manager.unload("events").unwrap();
        assert_eq!(bus.subscriber_count(), 0);
    }

    #[test]
    fn prefix_event_permissions_reach_the_plugin_context() {
        let registry = Registry::new();
        let bus = EventBus::new();
        let mut manager = PluginManager::new(registry.shared_handle(), bus.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let factory_seen = Arc::clone(&seen);
        let mut event_manifest = manifest("events", &["events.*"]);
        event_manifest.permissions.events = vec!["window-*".to_owned()];
        manager
            .register_compiled(
                event_manifest,
                Box::new(move || {
                    Box::new(EventContext {
                        seen: Arc::clone(&factory_seen),
                    })
                }),
            )
            .unwrap();
        manager.load("events").unwrap();

        // The bus uses the same prefix rule as the manifest permission check.
        bus.publish(Event::new("window-focused", json!({"window": 7})));
        for _ in 0..100 {
            if !seen.lock().unwrap().is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(*seen.lock().unwrap(), vec!["window-focused".to_owned()]);

        manager.unload("events").unwrap();
    }

    #[test]
    fn loading_a_failed_plugin_again_rebuilds_it_and_clears_the_failure() {
        let registry = Registry::new();
        let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("boom", &["boom.*"]),
                Box::new(|| Box::new(PanickingContext)),
            )
            .unwrap();
        manager.load("boom").unwrap();
        assert!(
            registry
                .shared_handle()
                .call("boom", "explode", &json!({}))
                .is_err()
        );
        assert!(matches!(
            manager.status("boom").unwrap().state,
            PluginState::Failed(_)
        ));

        // A load must not report Ok while the recorded failure still stands.
        manager.load("boom").unwrap();
        assert_eq!(manager.status("boom").unwrap().state, PluginState::Loaded);
        assert!(registry.shared_handle().contains("boom"));
        manager.unload("boom").unwrap();
    }

    #[test]
    fn a_disabled_plugin_is_not_loaded_and_status_reports_enabled() {
        let registry = Registry::new();
        let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        assert!(manager.status("echo").unwrap().enabled);

        manager.disable("echo").unwrap();
        assert!(!manager.status("echo").unwrap().enabled);
        let error = manager.load("echo").unwrap_err();
        assert!(error.contains("disabled"), "{error}");
        assert!(!registry.shared_handle().contains("echo"));

        manager.enable("echo").unwrap();
        assert!(manager.status("echo").unwrap().enabled);
        assert!(registry.shared_handle().contains("echo"));
        manager.unload("echo").unwrap();
    }

    #[test]
    fn a_panicking_event_handler_stops_the_forwarder() {
        let registry = Registry::new();
        let bus = EventBus::new();
        let mut manager = PluginManager::new(registry.shared_handle(), bus.clone());
        let mut event_manifest = manifest("events", &["events.*"]);
        event_manifest.permissions.events = vec!["ping".to_owned()];
        manager
            .register_compiled(event_manifest, Box::new(|| Box::new(PanickingEventContext)))
            .unwrap();
        manager.load("events").unwrap();
        assert_eq!(bus.subscriber_count(), 1);

        bus.publish(Event::new("ping", json!({})));
        for _ in 0..100 {
            if bus.subscriber_count() == 0 {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            bus.subscriber_count(),
            0,
            "the forwarder must stop after the handler panicked"
        );
        assert!(matches!(
            manager.status("events").unwrap().state,
            PluginState::Failed(_)
        ));
        manager.unload("events").unwrap();
    }

    #[test]
    fn a_second_plugin_cannot_claim_a_registered_namespace() {
        let registry = Registry::new();
        let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("first", &["echo.*"]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        manager
            .register_compiled(
                manifest("second", &["echo.*"]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        manager.load("first").unwrap();
        let error = manager.load("second").unwrap_err();
        assert!(error.contains("already registered"), "{error}");
        assert!(matches!(
            manager.status("second").unwrap().state,
            PluginState::Failed(_)
        ));
        manager.unload("first").unwrap();
    }

    #[test]
    fn no_event_permission_means_no_subscription() {
        let registry = Registry::new();
        let bus = EventBus::new();
        let mut manager = PluginManager::new(registry.shared_handle(), bus.clone());
        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        manager.load("echo").unwrap();
        // An empty topic list would mean "every topic" on the bus, so a plugin
        // without event permissions must not subscribe at all.
        assert_eq!(bus.subscriber_count(), 0);
        manager.unload("echo").unwrap();
    }
}
