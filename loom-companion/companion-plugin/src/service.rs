//! UDS service adapter: a [`Context`] backed by an external process.
//!
//! A service speaks JSON lines over a Unix socket, protocol version 1:
//!
//! ```text
//! {"kind":"describe"}
//!   -> {"kind":"description","protocol":"loom-plugin","version":1,"actions":[...]}
//! {"kind":"call","id":N,"action":"ns.action","params":{}}
//!   -> {"kind":"value","id":N,"value":...}
//!    | {"kind":"error","id":N,"code":"...","message":"..."}
//! {"kind":"subscribe","topics":[...]}
//!   -> {"kind":"event","topic":"...","payload":{...}}
//! ```
//!
//! Every request has a read/write timeout and every response line is capped, so
//! a wedged or hostile service can only fail its own call, never the daemon.
//!
//! v1 limits: host-to-service events are not delivered (the protocol only
//! defines service-to-host events), and calls are serialized per plugin behind
//! a mutex (bounded by the 2 s timeout).

use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use companion_core::{ActionInfo, Context, Event, EventBus, PluginManifest};
use serde_json::{Value, json};

use super::{Failure, check_permissions, mark_failed};

/// Name a service must report in its description.
pub const SERVICE_PROTOCOL: &str = "loom-plugin";
/// Wire protocol version this adapter speaks.
pub const SERVICE_PROTOCOL_VERSION: u32 = 1;

/// Read/write timeout for one service request.
const SERVICE_TIMEOUT: Duration = Duration::from_secs(2);
/// Largest accepted response line, in bytes.
const MAX_RESPONSE: u64 = 1024 * 1024;
/// How long the event forwarder waits for data before checking its stop flag.
const EVENT_POLL: Duration = Duration::from_millis(50);
/// Delay between event-forwarder reconnection attempts.
const RECONNECT_DELAY: Duration = Duration::from_millis(200);
/// Prefix of the failure messages this adapter records in the manager.
const FAILURE_PREFIX: &str = "plugin service";

/// Failure slot shared with the plugin manager, attached after construction.
type FailureHook = Arc<Mutex<Option<Failure>>>;

/// One request/response connection to a plugin service.
pub struct ServiceClient {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    /// Bytes of a partially received line, kept across read timeouts.
    buffer: Vec<u8>,
    next_id: u64,
}

impl ServiceClient {
    /// Connects to `socket` and applies the mandatory read/write timeouts.
    pub fn connect(socket: &Path) -> Result<Self, String> {
        let stream = UnixStream::connect(socket).map_err(|error| {
            format!(
                "connecting to plugin service `{}` failed: {error}",
                socket.display()
            )
        })?;
        stream
            .set_read_timeout(Some(SERVICE_TIMEOUT))
            .map_err(|error| format!("setting the plugin service read timeout failed: {error}"))?;
        stream
            .set_write_timeout(Some(SERVICE_TIMEOUT))
            .map_err(|error| format!("setting the plugin service write timeout failed: {error}"))?;
        let writer = stream
            .try_clone()
            .map_err(|error| format!("cloning the plugin service connection failed: {error}"))?;
        Ok(Self {
            reader: BufReader::new(stream),
            writer,
            buffer: Vec::new(),
            next_id: 0,
        })
    }

    /// Asks the service which actions it offers.
    pub fn describe(&mut self) -> Result<Vec<ActionInfo>, String> {
        self.send(&json!({ "kind": "describe" }))?;
        let response = self.receive()?;
        match response["kind"].as_str() {
            Some("description") => {
                let protocol = response["protocol"].as_str().unwrap_or_default();
                if protocol != SERVICE_PROTOCOL {
                    return Err(format!(
                        "plugin service speaks `{protocol}`, expected `{SERVICE_PROTOCOL}`"
                    ));
                }
                let version = response["version"].as_u64().unwrap_or_default();
                if version != u64::from(SERVICE_PROTOCOL_VERSION) {
                    return Err(format!(
                        "plugin service speaks version {version}, \
                         expected {SERVICE_PROTOCOL_VERSION}"
                    ));
                }
                serde_json::from_value(response["actions"].clone()).map_err(|error| {
                    format!("invalid action list from the plugin service: {error}")
                })
            }
            Some("error") => Err(service_error(&response)),
            Some(kind) => Err(format!(
                "unexpected `{kind}` response to `describe` from the plugin service"
            )),
            None => Err("malformed response to `describe` from the plugin service".to_owned()),
        }
    }

    /// Calls one action (already namespaced) and returns its value.
    pub fn call(&mut self, action: &str, params: &Value) -> Result<Value, String> {
        self.request(action, params).map_err(ClientError::message)
    }

    fn request(&mut self, action: &str, params: &Value) -> Result<Value, ClientError> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({
            "kind": "call",
            "id": id,
            "action": action,
            "params": params,
        }))
        .map_err(ClientError::Connection)?;
        loop {
            let response = self.receive().map_err(ClientError::Connection)?;
            match response["kind"].as_str() {
                Some("value") => {
                    check_id(&response, id)?;
                    return Ok(response["value"].clone());
                }
                Some("error") => {
                    check_id(&response, id)?;
                    return Err(ClientError::Service(service_error(&response)));
                }
                // Events may be pushed on the same connection; they do not
                // answer this request.
                Some("event") => continue,
                Some(kind) => {
                    return Err(ClientError::Connection(format!(
                        "unexpected `{kind}` response to call {id} from the plugin service"
                    )));
                }
                None => {
                    return Err(ClientError::Connection(
                        "malformed response from the plugin service".to_owned(),
                    ));
                }
            }
        }
    }

    fn send(&mut self, message: &Value) -> Result<(), String> {
        let mut line = serde_json::to_vec(message)
            .map_err(|error| format!("encoding a plugin service request failed: {error}"))?;
        line.push(b'\n');
        self.writer
            .write_all(&line)
            .map_err(|error| format!("writing to the plugin service failed: {error}"))
    }

    fn receive(&mut self) -> Result<Value, String> {
        match read_message(&mut self.reader, &mut self.buffer)? {
            ReadOutcome::Message(message) => Ok(message),
            ReadOutcome::Timeout => Err(format!(
                "the plugin service did not answer within {} s",
                SERVICE_TIMEOUT.as_secs()
            )),
        }
    }
}

fn check_id(response: &Value, id: u64) -> Result<(), ClientError> {
    let answered = response["id"].as_u64();
    if answered != Some(id) {
        return Err(ClientError::Connection(format!(
            "plugin service answered call {id} with id {answered:?}"
        )));
    }
    Ok(())
}

/// Why a request failed.
enum ClientError {
    /// The service answered with an error response; the connection stays usable.
    Service(String),
    /// The connection failed; the client must be reconnected.
    Connection(String),
}

impl ClientError {
    fn message(self) -> String {
        match self {
            Self::Service(message) | Self::Connection(message) => message,
        }
    }
}

fn service_error(response: &Value) -> String {
    let code = response["code"].as_str().unwrap_or("unknown");
    let message = response["message"].as_str().unwrap_or("no message");
    format!("plugin service error `{code}`: {message}")
}

/// Result of one bounded line read.
enum ReadOutcome {
    Message(Value),
    Timeout,
}

/// Reads one JSON line into `buffer`, keeping partial data across timeouts.
///
/// The line is capped at [`MAX_RESPONSE`] bytes; a longer line is an error
/// rather than an unbounded allocation.
fn read_message(
    reader: &mut BufReader<UnixStream>,
    buffer: &mut Vec<u8>,
) -> Result<ReadOutcome, String> {
    loop {
        if buffer.ends_with(b"\n") {
            break;
        }
        if buffer.len() as u64 >= MAX_RESPONSE {
            return Err(format!(
                "plugin service response exceeds {MAX_RESPONSE} bytes"
            ));
        }
        let limit = MAX_RESPONSE - buffer.len() as u64;
        match (&mut *reader).take(limit).read_until(b'\n', buffer) {
            Ok(0) => return Err("the plugin service closed the connection".to_owned()),
            Ok(_) => {}
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Ok(ReadOutcome::Timeout);
            }
            Err(error) => {
                return Err(format!("reading from the plugin service failed: {error}"));
            }
        }
    }
    let message = serde_json::from_slice(buffer)
        .map_err(|error| format!("invalid JSON from the plugin service: {error}"))?;
    buffer.clear();
    Ok(ReadOutcome::Message(message))
}

/// A [`Context`] whose actions are served by an external process.
///
/// The namespace is the manifest id and the manifest's action permissions gate
/// both the exposed actions and every call. Events the service pushes after a
/// `subscribe` are forwarded to the daemon [`EventBus`] by a background thread
/// that reconnects and re-subscribes when the connection drops. The action list
/// is a snapshot that every reconnection replaces with a fresh description.
pub struct ServiceContext {
    manifest: PluginManifest,
    socket: PathBuf,
    state: Arc<Mutex<ServiceState>>,
    failure: FailureHook,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

/// Mutable state shared by the context and its event forwarder.
///
/// The action list is only replaced while this lock is held, so `actions()` and
/// `call()` never observe a half-updated service.
struct ServiceState {
    client: Option<ServiceClient>,
    actions: Vec<ActionInfo>,
    /// Why the last reconnection or description failed. While set, calls
    /// refuse to use the cached action list; the next successful
    /// reconnection clears it.
    failure: Option<String>,
}

impl ServiceContext {
    /// Connects to the service at `socket`, discovers its actions and starts
    /// forwarding its events (when the manifest grants event permissions).
    pub fn new(manifest: PluginManifest, socket: PathBuf, bus: EventBus) -> Result<Self, String> {
        let problems = manifest.validate();
        if !problems.is_empty() {
            return Err(format!(
                "invalid plugin manifest `{}`: {}",
                manifest.id,
                problems.join("; ")
            ));
        }
        let mut client = ServiceClient::connect(&socket)?;
        let actions = client.describe()?;
        check_permissions(&manifest, &manifest.id, &actions)?;

        let failure: FailureHook = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let state = Arc::new(Mutex::new(ServiceState {
            client: Some(client),
            actions,
            failure: None,
        }));
        let worker = if manifest.permissions.events.is_empty() {
            None
        } else {
            Some(spawn_event_forwarder(
                socket.clone(),
                manifest.clone(),
                bus,
                Arc::clone(&stop),
                Arc::clone(&failure),
                Arc::clone(&state),
            ))
        };
        Ok(Self {
            manifest,
            socket,
            state,
            failure,
            stop,
            worker,
        })
    }

    /// Shares the manager's failure slot so a broken service is reported as
    /// `Failed` until it reconnects (or the plugin is reloaded).
    pub(crate) fn attach_failure(&self, failure: Failure) {
        if let Ok(mut hook) = self.failure.lock() {
            *hook = Some(failure);
        }
    }

    /// Replaces the connection and the cached action list.
    ///
    /// On failure the last known action list is kept for inspection but stays
    /// read-only: `failure` makes [`Context::call`] refuse to use it.
    fn reconnect(&self, state: &mut ServiceState) -> Result<(), String> {
        state.client = None;
        let outcome = ServiceClient::connect(&self.socket).and_then(|mut client| {
            let actions = client.describe()?;
            check_permissions(&self.manifest, &self.manifest.id, &actions)?;
            Ok((client, actions))
        });
        match outcome {
            Ok((client, actions)) => {
                state.client = Some(client);
                state.actions = actions;
                state.failure = None;
                Ok(())
            }
            Err(error) => {
                state.failure = Some(error.clone());
                Err(error)
            }
        }
    }

    fn report_failure(&self, message: &str) {
        mark_service_failed(&self.failure, &self.manifest.id, message);
    }

    fn report_recovered(&self) {
        clear_service_failed(&self.failure);
    }
}

impl Context for ServiceContext {
    fn namespace(&self) -> &str {
        &self.manifest.id
    }

    fn actions(&self) -> Vec<ActionInfo> {
        self.state
            .lock()
            .map(|state| state.actions.clone())
            .unwrap_or_default()
    }

    fn call(&self, action: &str, params: &Value) -> Result<Value, String> {
        let full = format!("{}.{action}", self.manifest.id);
        if !self.manifest.allows_action(&full) {
            return Err(format!(
                "plugin `{}` may not call `{full}`: the action is not permitted by its manifest",
                self.manifest.id
            ));
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| format!("plugin service `{}` state is poisoned", self.manifest.id))?;
        let reconnecting = state.client.is_none() || state.failure.is_some();
        if reconnecting {
            match self.reconnect(&mut state) {
                Ok(()) => self.report_recovered(),
                Err(error) => {
                    drop(state);
                    self.report_failure(&error);
                    return Err(error);
                }
            }
        }
        if !state.actions.iter().any(|info| info.name == action) {
            return Err(format!(
                "plugin service `{}` does not offer `{action}`",
                self.manifest.id
            ));
        }
        let outcome = state
            .client
            .as_mut()
            .expect("reconnected above")
            .request(&full, params);
        match outcome {
            Ok(value) => Ok(value),
            Err(ClientError::Service(message)) => Err(message),
            Err(ClientError::Connection(message)) => {
                // The connection is unusable; the next call reconnects and
                // re-describes before using any cached action.
                state.client = None;
                state.failure = Some(message.clone());
                drop(state);
                self.report_failure(&message);
                Err(message)
            }
        }
    }
}

impl Drop for ServiceContext {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn mark_service_failed(hook: &FailureHook, plugin: &str, message: &str) {
    let failure = hook.lock().ok().and_then(|hook| hook.clone());
    if let Some(failure) = failure {
        mark_failed(&failure, format!("{FAILURE_PREFIX} `{plugin}`: {message}"));
    }
}

/// Clears the failure slot only when it holds a message this adapter wrote, so
/// a panic recorded by the manager is never erased by a reconnection.
fn clear_service_failed(hook: &FailureHook) {
    let failure = hook.lock().ok().and_then(|hook| hook.clone());
    let Some(failure) = failure else { return };
    let Ok(mut slot) = failure.lock() else { return };
    if slot
        .as_deref()
        .is_some_and(|message| message.starts_with(FAILURE_PREFIX))
    {
        *slot = None;
    }
}

/// Everything one event-forwarder connection needs.
struct Forwarder {
    socket: PathBuf,
    manifest: PluginManifest,
    topics: Vec<String>,
    bus: EventBus,
    stop: Arc<AtomicBool>,
    failure: FailureHook,
    state: Arc<Mutex<ServiceState>>,
}

fn spawn_event_forwarder(
    socket: PathBuf,
    manifest: PluginManifest,
    bus: EventBus,
    stop: Arc<AtomicBool>,
    failure: FailureHook,
    state: Arc<Mutex<ServiceState>>,
) -> JoinHandle<()> {
    let forwarder = Forwarder {
        socket,
        topics: manifest.permissions.events.clone(),
        manifest,
        bus,
        stop,
        failure,
        state,
    };
    thread::spawn(move || {
        // The first connection was already described by `ServiceContext::new`.
        let mut first = true;
        while !forwarder.stop.load(Ordering::Relaxed) {
            let redescribe = !first;
            first = false;
            if let Some(error) = forward_events(&forwarder, redescribe) {
                mark_service_failed(&forwarder.failure, &forwarder.manifest.id, &error);
            }
            sleep_unless_stopped(&forwarder.stop, RECONNECT_DELAY);
        }
    })
}

/// Runs one event connection until it fails or the forwarder is stopped.
///
/// When `redescribe` is set (every reconnection), the service's action list is
/// refreshed before subscribing, so a restarted service does not leave stale
/// actions in the registry.
///
/// Returns the connection error, or `None` when stopped cleanly.
fn forward_events(forwarder: &Forwarder, redescribe: bool) -> Option<String> {
    let Forwarder {
        socket,
        manifest,
        topics,
        bus,
        stop,
        failure,
        state,
    } = forwarder;
    let mut client = match ServiceClient::connect(socket) {
        Ok(client) => client,
        Err(error) => return Some(error),
    };
    if redescribe {
        match client.describe().and_then(|actions| {
            check_permissions(manifest, &manifest.id, &actions).map(|()| actions)
        }) {
            Ok(actions) => {
                if let Ok(mut state) = state.lock() {
                    state.actions = actions;
                    state.failure = None;
                }
            }
            Err(error) => {
                if let Ok(mut state) = state.lock() {
                    state.failure = Some(error.clone());
                }
                return Some(error);
            }
        }
    }
    if let Err(error) = client.send(&json!({ "kind": "subscribe", "topics": topics })) {
        return Some(error);
    }
    clear_service_failed(failure);
    // A short read timeout keeps the stop flag responsive without treating an
    // idle connection as broken. It is set after describe/subscribe so those
    // requests keep the full service timeout.
    let _ = client.reader.get_ref().set_read_timeout(Some(EVENT_POLL));
    while !stop.load(Ordering::Relaxed) {
        match read_message(&mut client.reader, &mut client.buffer) {
            Ok(ReadOutcome::Message(message)) => match message["kind"].as_str() {
                Some("event") => {
                    let topic = message["topic"].as_str().unwrap_or_default();
                    if manifest.allows_event(topic) {
                        bus.publish(Event::new(topic, message["payload"].clone()));
                    }
                }
                Some("error") => return Some(service_error(&message)),
                // Acknowledgements and unknown messages are ignored.
                _ => {}
            },
            Ok(ReadOutcome::Timeout) => {}
            Err(error) => return Some(error),
        }
    }
    None
}

fn sleep_unless_stopped(stop: &AtomicBool, duration: Duration) {
    let deadline = Instant::now() + duration;
    while !stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        thread::sleep((deadline - now).min(Duration::from_millis(20)));
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::{Duration, Instant};

    use companion_core::{
        Context, Event, EventBus, EventRecv, EventSubscription, PluginManifest, PluginPermissions,
        PluginRuntime, PluginState, Registry,
    };
    use serde_json::{Value, json};

    use super::{
        MAX_RESPONSE, ReadOutcome, SERVICE_TIMEOUT, ServiceClient, ServiceContext, read_message,
    };
    use crate::PluginManager;

    fn manifest(id: &str, actions: &[&str]) -> PluginManifest {
        PluginManifest {
            id: id.to_owned(),
            name: id.to_owned(),
            version: "0.1.0".to_owned(),
            runtime: PluginRuntime::Service,
            permissions: PluginPermissions {
                actions: actions.iter().map(|action| (*action).to_owned()).collect(),
                ..PluginPermissions::default()
            },
        }
    }

    fn temp_socket(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("loom-plugin-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let socket = dir.join(name);
        let _ = std::fs::remove_file(&socket);
        socket
    }

    fn description(actions: Value) -> Value {
        json!({
            "kind": "description",
            "protocol": "loom-plugin",
            "version": 1,
            "actions": actions,
        })
    }

    /// What a fake service does with one request.
    enum Reply {
        Send(Value),
        SendAndClose(Value),
        Close,
    }

    impl From<Value> for Reply {
        fn from(value: Value) -> Self {
            Self::Send(value)
        }
    }

    type Handler = Arc<dyn Fn(Value) -> Reply + Send + Sync>;

    /// Serves `handler` on every connection accepted at `socket`.
    fn spawn_service<F, R>(socket: &Path, handler: F)
    where
        F: Fn(Value) -> R + Send + Sync + 'static,
        R: Into<Reply>,
    {
        let listener = UnixListener::bind(socket).unwrap();
        let handler: Handler = Arc::new(move |request| handler(request).into());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                let handler = Arc::clone(&handler);
                thread::spawn(move || serve(stream, handler));
            }
        });
    }

    /// Serves a request/response handler that always keeps the connection open.
    fn spawn_fake_service<F>(socket: &Path, handler: F)
    where
        F: Fn(Value) -> Value + Send + Sync + 'static,
    {
        spawn_service(socket, handler);
    }

    fn serve(stream: UnixStream, handler: Handler) {
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(stream);
        let mut buffer = Vec::new();
        while let Ok(ReadOutcome::Message(request)) = read_message(&mut reader, &mut buffer) {
            match handler(request) {
                Reply::Send(response) => {
                    if write_message(&mut writer, &response).is_err() {
                        break;
                    }
                }
                Reply::SendAndClose(response) => {
                    let _ = write_message(&mut writer, &response);
                    break;
                }
                Reply::Close => break,
            }
        }
    }

    fn write_message(writer: &mut UnixStream, message: &Value) -> std::io::Result<()> {
        let mut line = serde_json::to_vec(message).unwrap();
        line.push(b'\n');
        writer.write_all(&line)
    }

    fn next_event(events: &EventSubscription) -> Event {
        match events.recv_timeout(Duration::from_secs(5)) {
            EventRecv::Event(event) => event,
            other => panic!("no event: {other:?}"),
        }
    }

    #[test]
    fn service_context_forwards_calls_over_uds() {
        let socket = temp_socket("echo.sock");
        spawn_fake_service(&socket, |request| match request["kind"].as_str() {
            Some("describe") => {
                json!({"kind":"description","protocol":"loom-plugin","version":1,"actions":[{"name":"ping","description":"Ping","params":[],"permissions":[]}]})
            }
            Some("call") => json!({"kind":"value","id":request["id"],"value":{"pong":true}}),
            _ => json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}),
        });
        let manifest = manifest("echo", &["echo.*"]);
        let context = ServiceContext::new(manifest, socket, EventBus::new()).unwrap();
        assert_eq!(context.actions()[0].name, "ping");
        assert_eq!(
            context.call("ping", &json!({})).unwrap(),
            json!({"pong":true})
        );
    }

    #[test]
    fn a_dropped_service_connection_is_an_error_not_a_stall() {
        let socket = temp_socket("dropped.sock");
        // The service answers `describe`, then stops (closes the connection).
        spawn_service(&socket, |request| match request["kind"].as_str() {
            Some("describe") => {
                Reply::Send(description(json!([{"name":"ping","description":"Ping"}])))
            }
            _ => Reply::Close,
        });
        let context =
            ServiceContext::new(manifest("echo", &["echo.*"]), socket, EventBus::new()).unwrap();
        let started = Instant::now();
        let result = context.call("ping", &json!({}));
        assert!(result.is_err(), "{result:?}");
        assert!(
            started.elapsed() < SERVICE_TIMEOUT,
            "the call stalled for {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn service_client_sets_read_and_write_timeouts() {
        let socket = temp_socket("timeout.sock");
        spawn_fake_service(&socket, |_request| json!({}));
        let client = ServiceClient::connect(&socket).unwrap();
        assert_eq!(
            client.reader.get_ref().read_timeout().unwrap(),
            Some(SERVICE_TIMEOUT)
        );
        assert_eq!(
            client.writer.write_timeout().unwrap(),
            Some(SERVICE_TIMEOUT)
        );
    }

    #[test]
    fn service_context_rejects_actions_outside_the_manifest() {
        let socket = temp_socket("denied.sock");
        spawn_fake_service(&socket, |request| match request["kind"].as_str() {
            Some("describe") => description(json!([{"name":"other","description":"Other"}])),
            _ => json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}),
        });
        let error =
            match ServiceContext::new(manifest("echo", &["echo.ping"]), socket, EventBus::new()) {
                Ok(_) => panic!("the service context accepted an unpermitted action"),
                Err(error) => error,
            };
        assert!(error.contains("may not expose"), "{error}");
    }

    #[test]
    fn service_context_checks_the_manifest_before_calling() {
        let socket = temp_socket("checked.sock");
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        spawn_fake_service(&socket, move |request| match request["kind"].as_str() {
            Some("describe") => description(json!([{"name":"ping","description":"Ping"}])),
            Some("call") => {
                counter.fetch_add(1, Ordering::SeqCst);
                json!({"kind":"value","id":request["id"],"value":null})
            }
            _ => json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}),
        });
        let context =
            ServiceContext::new(manifest("echo", &["echo.ping"]), socket, EventBus::new()).unwrap();
        let error = context.call("other", &json!({})).unwrap_err();
        assert!(error.contains("may not call"), "{error}");
        assert_eq!(calls.load(Ordering::SeqCst), 0, "the service was called");
    }

    #[test]
    fn service_errors_are_returned_to_the_caller() {
        let socket = temp_socket("errors.sock");
        spawn_fake_service(&socket, |request| match request["kind"].as_str() {
            Some("describe") => description(json!([{"name":"ping","description":"Ping"}])),
            Some("call") => {
                json!({"kind":"error","id":request["id"],"code":"denied","message":"nope"})
            }
            _ => json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}),
        });
        let context =
            ServiceContext::new(manifest("echo", &["echo.*"]), socket, EventBus::new()).unwrap();
        let error = context.call("ping", &json!({})).unwrap_err();
        assert!(error.contains("denied"), "{error}");
        assert!(error.contains("nope"), "{error}");
    }

    #[test]
    fn oversized_service_response_is_an_error() {
        let socket = temp_socket("oversize.sock");
        spawn_fake_service(&socket, |request| match request["kind"].as_str() {
            Some("describe") => description(json!([{"name":"ping","description":"Ping"}])),
            Some("call") => json!({
                "kind": "value",
                "id": request["id"],
                "value": "x".repeat(MAX_RESPONSE as usize),
            }),
            _ => json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}),
        });
        let context =
            ServiceContext::new(manifest("echo", &["echo.*"]), socket, EventBus::new()).unwrap();
        let error = context.call("ping", &json!({})).unwrap_err();
        assert!(error.contains("exceeds"), "{error}");
    }

    #[test]
    fn service_context_rejects_an_unknown_protocol_version() {
        let socket = temp_socket("version.sock");
        spawn_fake_service(
            &socket,
            |_request| json!({"kind":"description","protocol":"loom-plugin","version":2,"actions":[]}),
        );
        let error =
            match ServiceContext::new(manifest("echo", &["echo.*"]), socket, EventBus::new()) {
                Ok(_) => panic!("the service context accepted an unknown protocol version"),
                Err(error) => error,
            };
        assert!(error.contains("version"), "{error}");
    }

    #[test]
    fn service_events_reach_the_event_bus() {
        let socket = temp_socket("events.sock");
        spawn_fake_service(&socket, |request| match request["kind"].as_str() {
            Some("describe") => description(json!([{"name":"ping","description":"Ping"}])),
            Some("subscribe") => json!({"kind":"event","topic":"ping","payload":{"n":1}}),
            _ => json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}),
        });
        let bus = EventBus::new();
        let events = bus.subscribe(["ping".to_owned()], 8);
        let mut manifest = manifest("echo", &["echo.*"]);
        manifest.permissions.events = vec!["ping".to_owned()];
        let context = ServiceContext::new(manifest, socket, bus).unwrap();

        let event = next_event(&events);
        assert_eq!(event.event, "ping");
        assert_eq!(event.payload, json!({"n": 1}));
        drop(context);
    }

    #[test]
    fn service_context_redescribes_after_reconnect() {
        let socket = temp_socket("redescribe.sock");
        let describes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&describes);
        spawn_service(&socket, move |request| match request["kind"].as_str() {
            Some("describe") => {
                let name = if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    "alpha"
                } else {
                    "beta"
                };
                Reply::Send(description(json!([{"name": name, "description": name}])))
            }
            Some("call") => {
                if request["action"] == "echo.alpha" {
                    // The service died without answering.
                    Reply::Close
                } else {
                    Reply::Send(json!({"kind":"value","id":request["id"],"value":"ok"}))
                }
            }
            _ => {
                Reply::Send(json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}))
            }
        });
        let context =
            ServiceContext::new(manifest("echo", &["echo.*"]), socket, EventBus::new()).unwrap();
        assert_eq!(context.actions()[0].name, "alpha");

        // The first call loses the connection...
        assert!(context.call("alpha", &json!({})).is_err());
        // ...so the next one reconnects, re-describes and only sees beta.
        assert_eq!(context.call("beta", &json!({})).unwrap(), json!("ok"));
        assert_eq!(context.actions()[0].name, "beta");
    }

    #[test]
    fn a_failed_redescription_keeps_the_last_actions_but_refuses_calls() {
        let socket = temp_socket("redescribe-fails.sock");
        let describes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&describes);
        spawn_service(&socket, move |request| match request["kind"].as_str() {
            Some("describe") => {
                if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    Reply::Send(description(json!([{"name":"alpha","description":"Alpha"}])))
                } else {
                    Reply::Send(
                        json!({"kind":"error","id":0,"code":"broken","message":"cannot describe"}),
                    )
                }
            }
            Some("call") => Reply::Close,
            _ => {
                Reply::Send(json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}))
            }
        });
        let context =
            ServiceContext::new(manifest("echo", &["echo.*"]), socket, EventBus::new()).unwrap();
        assert!(context.call("alpha", &json!({})).is_err());

        let error = context.call("alpha", &json!({})).unwrap_err();
        assert!(error.contains("cannot describe"), "{error}");
        // The last known list is kept for inspection, never used for calls.
        assert_eq!(context.actions()[0].name, "alpha");
    }

    #[test]
    fn service_event_forwarder_reconnects_and_resubscribes() {
        let socket = temp_socket("reconnect.sock");
        let subscribes = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&subscribes);
        spawn_service(&socket, move |request| match request["kind"].as_str() {
            Some("describe") => {
                Reply::Send(description(json!([{"name":"ping","description":"Ping"}])))
            }
            Some("subscribe") => {
                if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    // Drop the connection after one event; the forwarder must
                    // reconnect and subscribe again.
                    Reply::SendAndClose(json!({"kind":"event","topic":"ping","payload":{}}))
                } else {
                    Reply::Send(json!({"kind":"event","topic":"pong","payload":{}}))
                }
            }
            _ => {
                Reply::Send(json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}))
            }
        });
        let bus = EventBus::new();
        let events = bus.subscribe(["ping".to_owned(), "pong".to_owned()], 8);
        let mut manifest = manifest("echo", &["echo.*"]);
        manifest.permissions.events = vec!["*".to_owned()];
        let context = ServiceContext::new(manifest, socket, bus).unwrap();

        assert_eq!(next_event(&events).event, "ping");
        assert_eq!(next_event(&events).event, "pong");
        drop(context);
    }

    #[test]
    fn service_plugin_loads_through_the_manager() {
        let socket = temp_socket("managed.sock");
        spawn_fake_service(&socket, |request| match request["kind"].as_str() {
            Some("describe") => description(json!([{"name":"ping","description":"Ping"}])),
            Some("call") => json!({"kind":"value","id":request["id"],"value":"pong"}),
            _ => json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}),
        });
        let registry = Registry::new();
        let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_service(manifest("echo", &["echo.*"]), socket)
            .unwrap();
        manager.load("echo").unwrap();
        assert_eq!(
            registry
                .shared_handle()
                .call("echo", "ping", &json!({}))
                .unwrap(),
            json!("pong")
        );
        manager.unload("echo").unwrap();
    }

    #[test]
    fn an_unreachable_service_marks_the_plugin_failed() {
        let socket = temp_socket("missing.sock");
        let registry = Registry::new();
        let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_service(manifest("echo", &["echo.*"]), socket)
            .unwrap();
        let error = manager.load("echo").unwrap_err();
        assert!(error.contains("connecting"), "{error}");
        assert!(matches!(
            manager.status("echo").unwrap().state,
            PluginState::Failed(_)
        ));
        // The manager stays usable: the failed plugin can be unloaded and retried.
        manager.unload("echo").unwrap();
        assert_eq!(manager.status("echo").unwrap().state, PluginState::Disabled);
    }
}
