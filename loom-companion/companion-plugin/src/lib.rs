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
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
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
///
/// Shared rather than boxed so a load can clone it, release the manager lock
/// while the context is built, and still keep the source registered.
pub type ContextFactory = Arc<dyn Fn() -> Box<dyn Context> + Send + Sync>;

/// Where a plugin's context comes from.
#[derive(Clone)]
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

/// A plugin-owned context whose destructor is guarded.
///
/// A plugin's `Drop` is plugin code: a panic while it is torn down must not
/// unwind through the manager (poisoning its lock) or through the daemon, so
/// the last reference is dropped inside `catch_unwind`.
struct OwnedContext(Option<Arc<dyn Context>>);

impl OwnedContext {
    fn new(context: Arc<dyn Context>) -> Self {
        Self(Some(context))
    }

    fn get(&self) -> &Arc<dyn Context> {
        self.0
            .as_ref()
            .expect("the context is only taken when it is dropped")
    }
}

impl Drop for OwnedContext {
    fn drop(&mut self) {
        let Some(context) = self.0.take() else {
            return;
        };
        if thread::panicking() {
            // A panic in a destructor that runs while another panic unwinds
            // aborts the process, and `catch_unwind` cannot prevent that.
            // Leaking the context is the lesser evil: a failed plugin must
            // never take the daemon down.
            std::mem::forget(context);
        } else {
            let _ = catch_unwind(AssertUnwindSafe(move || drop(context)));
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
    inner: OwnedContext,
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
        self.guard("actions()", || self.inner.get().actions())
            .unwrap_or_default()
    }

    fn call(&self, action: &str, params: &Value) -> Result<Value, String> {
        match self.guard(&format!("`{action}`"), || {
            self.inner.get().call(action, params)
        }) {
            Ok(result) => result,
            Err(message) => Err(message),
        }
    }

    fn on_event(&self, event: &Event) {
        let _ = self.guard("on_event()", || self.inner.get().on_event(event));
    }

    fn sequence(&self, name: &str) -> Option<Vec<Step>> {
        self.guard("sequence()", || self.inner.get().sequence(name))
            .ok()
            .flatten()
    }

    fn matched_steps(&self, window: Option<u64>) -> Option<Result<Vec<Step>, String>> {
        self.guard("matched_steps()", || self.inner.get().matched_steps(window))
            .ok()
            .flatten()
    }

    fn event_steps(
        &self,
        event: &str,
        workspace: Option<&Value>,
    ) -> Option<Result<Vec<Step>, String>> {
        self.guard("event_steps()", || {
            self.inner.get().event_steps(event, workspace)
        })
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
    /// Token of an in-flight load, if any.
    ///
    /// The context is built outside the manager lock; the token lets the
    /// finishing load notice that an unload or disable happened meanwhile.
    loading: Option<u64>,
    /// Bumped by every unload/disable so a load that is building its context
    /// outside the lock knows its result is no longer wanted.
    generation: u64,
}

impl LoadedPlugin {
    /// Resources whose teardown (joining worker threads) can block.
    ///
    /// Returned instead of dropped so the caller can release the manager lock
    /// before dropping them.
    fn detach(&mut self) -> (Option<PluginSubscription>, Option<Arc<dyn Context>>) {
        self.generation += 1;
        self.loading = None;
        let subscription = self.subscription.take();
        let context = self.context.take();
        clear_failed(&self.failure);
        self.state = PluginState::Disabled;
        (subscription, context)
    }
}

struct ManagerState {
    plugins: BTreeMap<String, LoadedPlugin>,
    audit: Vec<AuditEntry>,
    /// Source of load tokens.
    next_load: u64,
}

/// Owns plugin lifecycles and wires them into the registry and event bus.
///
/// Interior mutability is deliberate: a load or unload can block for seconds
/// (connecting to a service, describing it, joining its workers), and the
/// manager stays reachable while that happens. The lock below is only held
/// for bookkeeping; slow work runs on data detached from it.
pub struct PluginManager {
    registry: RegistryHandle,
    bus: EventBus,
    state: Mutex<ManagerState>,
}

impl PluginManager {
    pub fn new(registry: RegistryHandle, bus: EventBus) -> Self {
        Self {
            registry,
            bus,
            state: Mutex::new(ManagerState {
                plugins: BTreeMap::new(),
                audit: Vec::new(),
                next_load: 0,
            }),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, ManagerState>, String> {
        self.state
            .lock()
            .map_err(|_| "the plugin manager lock is poisoned".to_owned())
    }

    /// Registers a plugin whose context is built by `factory`.
    pub fn register_compiled(
        &self,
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
        &self,
        manifest: PluginManifest,
        socket: PathBuf,
    ) -> Result<(), String> {
        self.register(manifest, PluginSource::Service(socket))
    }

    fn register(&self, manifest: PluginManifest, source: PluginSource) -> Result<(), String> {
        let problems = manifest.validate();
        if !problems.is_empty() {
            return Err(format!(
                "invalid plugin manifest `{}`: {}",
                manifest.id,
                problems.join("; ")
            ));
        }
        let mut state = self.lock()?;
        if state.plugins.contains_key(&manifest.id) {
            return Err(format!("plugin `{}` is already registered", manifest.id));
        }
        state.plugins.insert(
            manifest.id.clone(),
            LoadedPlugin {
                manifest,
                source,
                context: None,
                subscription: None,
                state: PluginState::Disabled,
                enabled: true,
                failure: new_failure(),
                loading: None,
                generation: 0,
            },
        );
        Ok(())
    }

    /// Loads a registered plugin into the registry and subscribes its events.
    ///
    /// A disabled plugin is refused; [`Self::enable`] is the way to load one.
    /// The manager lock is not held while the context is built (a service
    /// connection and description can block) or while an old context is torn
    /// down (its workers are joined).
    pub fn load(&self, id: &str) -> Result<(), String> {
        // Claim the load and detach any previous context.
        let (manifest, source, failure, token, generation, teardown) = {
            let mut state = self.lock()?;
            let token = state.next_load;
            state.next_load += 1;
            let plugin = state
                .plugins
                .get_mut(id)
                .ok_or_else(|| format!("unknown plugin `{id}`"))?;
            if !plugin.enabled {
                return Err(format!("plugin `{id}` is disabled"));
            }
            if plugin.loading.is_some() {
                return Err(format!("plugin `{id}` is already loading"));
            }
            let mut teardown = None;
            if plugin.context.is_some() {
                // Already loaded and healthy: nothing to do. A recorded
                // failure (for example a panicking action) keeps the context
                // registered, so it is dropped and rebuilt instead of
                // returning Ok with a stale failure.
                if matches!(plugin.state, PluginState::Loaded)
                    && failure_message(&plugin.failure).is_none()
                {
                    return Ok(());
                }
                if let Some(namespace) = plugin
                    .context
                    .as_ref()
                    .map(|context| context.namespace().to_owned())
                {
                    self.registry.unregister(&namespace);
                }
                teardown = Some(plugin.detach());
            }
            plugin.state = PluginState::Disabled;
            plugin.loading = Some(token);
            let generation = plugin.generation;
            (
                plugin.manifest.clone(),
                plugin.source.clone(),
                Arc::clone(&plugin.failure),
                token,
                generation,
                teardown,
            )
        };
        // Joining the old workers happens without the manager lock.
        drop(teardown);

        // Build the context without the manager lock. It is owned from the
        // start so every drop below, including the error paths, is guarded.
        let built: Result<OwnedContext, String> = match &source {
            PluginSource::Compiled(factory) => guarded(&failure, id, "factory()", || factory())
                .map(|boxed| OwnedContext::new(Arc::from(boxed) as Arc<dyn Context>)),
            PluginSource::Service(socket) => {
                ServiceContext::new(manifest.clone(), socket.clone(), self.bus.clone()).map(
                    |context| {
                        context.attach_failure(Arc::clone(&failure));
                        OwnedContext::new(Arc::new(context) as Arc<dyn Context>)
                    },
                )
            }
        };
        let prepared = built.and_then(|inner| {
            let namespace = guarded(&failure, id, "namespace()", || {
                inner.get().namespace().to_owned()
            })?;
            let actions = guarded(&failure, id, "actions()", || inner.get().actions())?;
            check_permissions(&manifest, &namespace, &actions)?;
            Ok(Arc::new(PluginContext {
                id: id.to_owned(),
                namespace,
                inner,
                failure: Arc::clone(&failure),
            }) as Arc<dyn Context>)
        });

        // Install only if nothing unloaded or disabled the plugin meanwhile.
        let mut rejected = None;
        let outcome = {
            let mut state = self.lock()?;
            let cancelled = state.plugins.get(id).is_none_or(|plugin| {
                plugin.loading != Some(token) || plugin.generation != generation || !plugin.enabled
            });
            if cancelled {
                rejected = prepared.ok();
                Err(format!("plugin `{id}` was unloaded while loading"))
            } else {
                let (outcome, audit) = {
                    let plugin = state.plugins.get_mut(id).expect("checked above");
                    plugin.loading = None;
                    match prepared {
                        Ok(context) => match self.registry.register_checked(Arc::clone(&context)) {
                            Ok(()) => {
                                let topics = plugin.manifest.permissions.events.clone();
                                if !topics.is_empty() {
                                    plugin.subscription = Some(subscribe_events(
                                        &self.bus,
                                        topics,
                                        Arc::clone(&context),
                                        Arc::clone(&plugin.failure),
                                        id,
                                    ));
                                }
                                plugin.context = Some(context);
                                plugin.state = PluginState::Loaded;
                                (Ok(()), Some(("load".to_owned(), true)))
                            }
                            Err(message) => {
                                plugin.state = PluginState::Failed(message.clone());
                                let audit = (format!("load: {message}"), false);
                                // The context's workers are joined outside
                                // the lock, like any other teardown.
                                rejected = Some(context);
                                (Err(message), Some(audit))
                            }
                        },
                        Err(message) => {
                            plugin.state = PluginState::Failed(message.clone());
                            let audit = (format!("load: {message}"), false);
                            (Err(message), Some(audit))
                        }
                    }
                };
                if let Some((action, allowed)) = audit {
                    Self::record(&mut state, id, action, allowed);
                }
                outcome
            }
        };
        // A context built for a cancelled load is torn down outside the lock.
        drop(rejected);
        outcome
    }

    /// Unloads a plugin: stops event forwarding and removes its namespace.
    ///
    /// The worker teardown runs after the manager lock is released.
    pub fn unload(&self, id: &str) -> Result<(), String> {
        let teardown = {
            let mut state = self.lock()?;
            let plugin = state
                .plugins
                .get_mut(id)
                .ok_or_else(|| format!("unknown plugin `{id}`"))?;
            if let Some(namespace) = plugin
                .context
                .as_ref()
                .map(|context| context.namespace().to_owned())
            {
                self.registry.unregister(&namespace);
            }
            let teardown = plugin.detach();
            Self::record(&mut state, id, "unload", true);
            teardown
        };
        drop(teardown);
        Ok(())
    }

    /// Unloads then loads a plugin, rebuilding its context.
    pub fn reload(&self, id: &str) -> Result<(), String> {
        self.unload(id)?;
        self.load(id)
    }

    /// Unloads a plugin and forgets it entirely.
    ///
    /// After this the id can be registered again with a different manifest or
    /// socket, which is how config reload reconfigures a plugin.
    pub fn unregister(&self, id: &str) -> Result<(), String> {
        let teardown = {
            let mut state = self.lock()?;
            let plugin = state
                .plugins
                .get_mut(id)
                .ok_or_else(|| format!("unknown plugin `{id}`"))?;
            if let Some(namespace) = plugin
                .context
                .as_ref()
                .map(|context| context.namespace().to_owned())
            {
                self.registry.unregister(&namespace);
            }
            let teardown = plugin.detach();
            Self::record(&mut state, id, "unload", true);
            state.plugins.remove(id);
            Self::record(&mut state, id, "unregister", true);
            teardown
        };
        drop(teardown);
        Ok(())
    }

    /// The manifest a registered plugin was created with.
    pub fn manifest(&self, id: &str) -> Option<PluginManifest> {
        self.state
            .lock()
            .ok()?
            .plugins
            .get(id)
            .map(|plugin| plugin.manifest.clone())
    }

    /// The service socket of a registered plugin, when it runs out of process.
    pub fn service_socket(&self, id: &str) -> Option<PathBuf> {
        match &self.state.lock().ok()?.plugins.get(id)?.source {
            PluginSource::Service(socket) => Some(socket.clone()),
            PluginSource::Compiled(_) => None,
        }
    }

    /// Enables a plugin and loads it.
    pub fn enable(&self, id: &str) -> Result<(), String> {
        {
            let mut state = self.lock()?;
            let plugin = state
                .plugins
                .get_mut(id)
                .ok_or_else(|| format!("unknown plugin `{id}`"))?;
            plugin.enabled = true;
        }
        self.load(id)
    }

    /// Disables a plugin and unloads it.
    pub fn disable(&self, id: &str) -> Result<(), String> {
        {
            let mut state = self.lock()?;
            let plugin = state
                .plugins
                .get_mut(id)
                .ok_or_else(|| format!("unknown plugin `{id}`"))?;
            plugin.enabled = false;
        }
        self.unload(id)
    }

    /// Every registered plugin, sorted by id.
    pub fn list(&self) -> Vec<PluginStatus> {
        self.state
            .lock()
            .map(|state| state.plugins.values().map(plugin_status).collect())
            .unwrap_or_default()
    }

    /// One plugin's status, if it is registered.
    pub fn status(&self, id: &str) -> Option<PluginStatus> {
        self.state.lock().ok()?.plugins.get(id).map(plugin_status)
    }

    /// Every audit decision recorded so far, oldest first.
    pub fn audit_log(&self) -> Vec<AuditEntry> {
        self.state
            .lock()
            .map(|state| state.audit.clone())
            .unwrap_or_default()
    }

    /// Audit decisions for one plugin, oldest first.
    ///
    /// Filtering happens before cloning so a large audit log is not copied
    /// just to report one plugin.
    pub fn audit_for(&self, plugin: &str) -> Vec<AuditEntry> {
        self.state
            .lock()
            .map(|state| {
                state
                    .audit
                    .iter()
                    .filter(|entry| entry.plugin == plugin)
                    .cloned()
                    .collect()
            })
            .unwrap_or_default()
    }

    fn record(state: &mut ManagerState, plugin: &str, action: impl Into<String>, allowed: bool) {
        state.audit.push(AuditEntry {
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

    struct PanickingDropContext;

    impl Context for PanickingDropContext {
        fn namespace(&self) -> &str {
            "dropboom"
        }

        fn actions(&self) -> Vec<ActionInfo> {
            Vec::new()
        }

        fn call(&self, _action: &str, _params: &Value) -> Result<Value, String> {
            Ok(Value::Null)
        }
    }

    impl Drop for PanickingDropContext {
        fn drop(&mut self) {
            panic!("context destructor exploded");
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
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Arc::new(|| Box::new(EchoContext::default())),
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
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Arc::new(|| Box::new(EchoContext::default())),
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
                Arc::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        manager.load("echo").unwrap();
        assert!(registry.shared_handle().contains("echo"));
        manager.unregister("echo").unwrap();
    }

    #[test]
    fn a_plugin_cannot_claim_another_namespace() {
        let registry = Registry::new();
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("echo", &["other.*"]),
                Arc::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        let err = manager.load("echo").unwrap_err();
        assert!(err.contains("namespace"), "{err}");
        assert!(!registry.shared_handle().contains("echo"));
    }

    #[test]
    fn a_panicking_plugin_does_not_kill_the_manager() {
        let registry = Registry::new();
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("boom", &["boom.*"]),
                Arc::new(|| Box::new(PanickingContext)),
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
    fn a_panicking_context_drop_does_not_kill_the_manager() {
        let registry = Registry::new();
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("dropboom", &["dropboom.*"]),
                Arc::new(|| Box::new(PanickingDropContext)),
            )
            .unwrap();
        manager.load("dropboom").unwrap();
        // The teardown joins the subscription and drops the context; a panic in
        // the plugin's `Drop` must not unwind through the manager.
        manager.unload("dropboom").unwrap();
        assert_eq!(
            manager.status("dropboom").unwrap().state,
            PluginState::Disabled
        );

        // The manager is still usable afterwards.
        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Arc::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        manager.load("echo").unwrap();
        manager.unload("echo").unwrap();
    }

    #[test]
    fn a_panicking_context_drop_during_a_rejected_load_is_contained() {
        let registry = Registry::new();
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        // The manifest does not cover the context's namespace, so the built
        // context is dropped without ever being registered.
        manager
            .register_compiled(
                manifest("dropboom", &["other.*"]),
                Arc::new(|| Box::new(PanickingDropContext)),
            )
            .unwrap();
        let error = manager.load("dropboom").unwrap_err();
        assert!(error.contains("namespace"), "{error}");
        assert!(manager.status("dropboom").is_some());
    }

    #[test]
    fn subscribed_events_reach_the_plugin_context() {
        let registry = Registry::new();
        let bus = EventBus::new();
        let manager = PluginManager::new(registry.shared_handle(), bus.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let factory_seen = Arc::clone(&seen);
        let mut event_manifest = manifest("events", &["events.*"]);
        event_manifest.permissions.events = vec!["ping".to_owned()];
        manager
            .register_compiled(
                event_manifest,
                Arc::new(move || {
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
        let manager = PluginManager::new(registry.shared_handle(), bus.clone());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let factory_seen = Arc::clone(&seen);
        let mut event_manifest = manifest("events", &["events.*"]);
        event_manifest.permissions.events = vec!["window-*".to_owned()];
        manager
            .register_compiled(
                event_manifest,
                Arc::new(move || {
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
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("boom", &["boom.*"]),
                Arc::new(|| Box::new(PanickingContext)),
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
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Arc::new(|| Box::new(EchoContext::default())),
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
        let manager = PluginManager::new(registry.shared_handle(), bus.clone());
        let mut event_manifest = manifest("events", &["events.*"]);
        event_manifest.permissions.events = vec!["ping".to_owned()];
        manager
            .register_compiled(event_manifest, Arc::new(|| Box::new(PanickingEventContext)))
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
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("first", &["echo.*"]),
                Arc::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        manager
            .register_compiled(
                manifest("second", &["echo.*"]),
                Arc::new(|| Box::new(EchoContext::default())),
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
        let manager = PluginManager::new(registry.shared_handle(), bus.clone());
        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Arc::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        manager.load("echo").unwrap();
        // An empty topic list would mean "every topic" on the bus, so a plugin
        // without event permissions must not subscribe at all.
        assert_eq!(bus.subscriber_count(), 0);
        manager.unload("echo").unwrap();
    }
}
