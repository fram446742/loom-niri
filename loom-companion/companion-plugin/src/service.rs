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
//! a mutex. Each request is bounded by a total 2 s deadline (skipped event
//! lines and partial reads included); a call never waits for a reconnect,
//! which a background supervisor performs instead.

use std::io::{self, BufRead, BufReader, Write};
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
/// How long one connection attempt may block its caller.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(1);
/// Largest accepted response line, in bytes.
const MAX_RESPONSE: u64 = 1024 * 1024;
/// Event lines a single call may skip before it is considered unanswered.
const MAX_SKIPPED_EVENTS: usize = 64;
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
        Self::connect_until(socket, Instant::now() + CONNECT_TIMEOUT)
    }

    /// Connects to `socket`, giving up at `deadline`.
    fn connect_until(socket: &Path, deadline: Instant) -> Result<Self, String> {
        let attempt = ConnectAttempt::start(socket);
        let remaining = deadline.saturating_duration_since(Instant::now());
        match attempt.wait(remaining) {
            Some(Ok(stream)) => Self::from_stream(stream),
            Some(Err(error)) => Err(format!(
                "connecting to plugin service `{}` failed: {error}",
                socket.display()
            )),
            None => Err(format!(
                "connecting to plugin service `{}` timed out",
                socket.display()
            )),
        }
    }

    /// Wraps a connected stream with the mandatory read/write timeouts.
    fn from_stream(stream: UnixStream) -> Result<Self, String> {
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
        self.describe_until(Instant::now() + SERVICE_TIMEOUT)
    }

    fn describe_until(&mut self, deadline: Instant) -> Result<Vec<ActionInfo>, String> {
        self.send(&json!({ "kind": "describe" }))?;
        let response = self.receive_until(deadline)?;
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
        self.request_within(action, params, SERVICE_TIMEOUT)
    }

    /// One request bounded by a total deadline, not just the per-read timeout.
    ///
    /// The deadline covers every event line skipped while waiting for the
    /// answer, so a service that streams events forever cannot pin the caller.
    fn request_within(
        &mut self,
        action: &str,
        params: &Value,
        budget: Duration,
    ) -> Result<Value, ClientError> {
        let deadline = Instant::now() + budget;
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({
            "kind": "call",
            "id": id,
            "action": action,
            "params": params,
        }))
        .map_err(ClientError::Connection)?;
        let outcome = self.await_response(id, budget, deadline);
        // Reads are shortened to the remaining budget; restore the default.
        let _ = self
            .reader
            .get_ref()
            .set_read_timeout(Some(SERVICE_TIMEOUT));
        outcome
    }

    fn await_response(
        &mut self,
        id: u64,
        budget: Duration,
        deadline: Instant,
    ) -> Result<Value, ClientError> {
        let mut skipped = 0usize;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(timeout_error(id, budget, "deadline exceeded"));
            }
            let response = match read_message(&mut self.reader, &mut self.buffer, Some(deadline)) {
                Ok(ReadOutcome::Message(message)) => message,
                Ok(ReadOutcome::Timeout) => {
                    return Err(timeout_error(id, budget, "deadline exceeded"));
                }
                Err(error) => return Err(ClientError::Connection(error)),
            };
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
                // answer this request, so they consume the budget.
                Some("event") => {
                    skipped += 1;
                    if skipped > MAX_SKIPPED_EVENTS {
                        return Err(timeout_error(id, budget, "too many events"));
                    }
                }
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

    fn receive_until(&mut self, deadline: Instant) -> Result<Value, String> {
        match read_message(&mut self.reader, &mut self.buffer, Some(deadline))? {
            ReadOutcome::Message(message) => Ok(message),
            ReadOutcome::Timeout => {
                Err("the plugin service did not answer before the deadline".to_owned())
            }
        }
    }
}

/// One connection attempt running on a helper thread.
///
/// `UnixStream::connect` has no timeout of its own and can block while a
/// listener's backlog is full, so it runs off-thread and the caller waits with
/// a deadline. A timed-out attempt ends as soon as the kernel completes or
/// refuses it; callers that retry keep the attempt instead of spawning a new
/// thread every time.
struct ConnectAttempt(std::sync::mpsc::Receiver<std::io::Result<UnixStream>>);

impl ConnectAttempt {
    fn start(socket: &Path) -> Self {
        let (sender, receiver) = std::sync::mpsc::channel();
        let path = socket.to_owned();
        thread::spawn(move || {
            let _ = sender.send(UnixStream::connect(&path));
        });
        Self(receiver)
    }

    /// Waits up to `timeout`; `None` means the attempt is still running and
    /// the same attempt should be polled again later.
    fn wait(&self, timeout: Duration) -> Option<std::io::Result<UnixStream>> {
        match self.0.recv_timeout(timeout) {
            Ok(result) => Some(result),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                Some(Err(std::io::Error::other("the connect thread vanished")))
            }
        }
    }
}

fn timeout_error(id: u64, budget: Duration, reason: &str) -> ClientError {
    ClientError::Connection(format!(
        "plugin service did not answer call {id} within {budget:?} ({reason})"
    ))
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
/// When `deadline` is set, every read is shortened to the time left and the
/// clock is checked between reads, so a service that trickles one byte at a
/// time cannot outlive the deadline. The line is capped at [`MAX_RESPONSE`]
/// bytes; a longer line is an error rather than an unbounded allocation.
fn read_message(
    reader: &mut BufReader<UnixStream>,
    buffer: &mut Vec<u8>,
    deadline: Option<Instant>,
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
        if let Some(deadline) = deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(ReadOutcome::Timeout);
            }
            reader
                .get_ref()
                .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
                .map_err(|error| {
                    format!("setting the plugin service read timeout failed: {error}")
                })?;
        }
        // One `fill_buf` is at most one read syscall: the deadline is checked
        // between bytes instead of inside `read_until`'s own loop.
        let used = match reader.fill_buf() {
            Ok([]) => {
                return Err("the plugin service closed the connection".to_owned());
            }
            Ok(available) => match available.iter().position(|&byte| byte == b'\n') {
                Some(position) => {
                    buffer.extend_from_slice(&available[..=position]);
                    position + 1
                }
                None => {
                    buffer.extend_from_slice(available);
                    available.len()
                }
            },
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
        };
        reader.consume(used);
    }
    if buffer.len() as u64 > MAX_RESPONSE {
        // One buffered read can overshoot the cap by at most the BufReader's
        // chunk, so the exact limit is checked once the line is complete.
        return Err(format!(
            "plugin service response exceeds {MAX_RESPONSE} bytes"
        ));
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
/// that reconnects and re-subscribes when the connection drops. A second
/// background thread restores the call connection and re-describes the service,
/// so the action list is never served from a dead connection.
pub struct ServiceContext {
    manifest: PluginManifest,
    /// The one call connection. Held across one request to serialize calls;
    /// never held while touching [`ActionState`].
    client: Arc<Mutex<Option<ServiceClient>>>,
    state: Arc<Mutex<ActionState>>,
    failure: FailureHook,
    stop: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
}

/// The cached action list and the last connection failure.
///
/// This lock is only ever held briefly: socket I/O happens under the call mutex
/// or outside every lock, so `actions()` never waits for a service.
struct ActionState {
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
        // One budget for connect + describe: startup must fail into `Failed`
        // within a bounded time instead of pinning the daemon thread.
        let deadline = Instant::now() + SERVICE_TIMEOUT;
        let mut client = ServiceClient::connect_until(&socket, deadline)?;
        let actions = client.describe_until(deadline)?;
        check_permissions(&manifest, &manifest.id, &actions)?;

        let failure: FailureHook = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let client = Arc::new(Mutex::new(Some(client)));
        let state = Arc::new(Mutex::new(ActionState {
            actions,
            failure: None,
        }));
        let mut workers = vec![spawn_supervisor(
            socket.clone(),
            manifest.clone(),
            Arc::clone(&client),
            Arc::clone(&state),
            Arc::clone(&failure),
            Arc::clone(&stop),
        )];
        if !manifest.permissions.events.is_empty() {
            workers.push(spawn_event_forwarder(
                socket.clone(),
                manifest.clone(),
                bus,
                Arc::clone(&stop),
                Arc::clone(&failure),
                Arc::clone(&state),
            ));
        }
        Ok(Self {
            manifest,
            client,
            state,
            failure,
            stop,
            workers,
        })
    }

    /// Shares the manager's failure slot so a broken service is reported as
    /// `Failed` until it reconnects (or the plugin is reloaded).
    pub(crate) fn attach_failure(&self, failure: Failure) {
        if let Ok(mut hook) = self.failure.lock() {
            *hook = Some(failure);
        }
    }

    fn report_failure(&self, message: &str) {
        mark_service_failed(&self.failure, &self.manifest.id, message);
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
        let mut slot = self
            .client
            .lock()
            .map_err(|_| format!("plugin service `{}` state is poisoned", self.manifest.id))?;
        let Some(client) = slot.as_mut() else {
            // Reconnection belongs to the supervisor: a call never waits for
            // a service to come back.
            let failure = self
                .state
                .lock()
                .ok()
                .and_then(|state| state.failure.clone());
            return Err(failure.unwrap_or_else(|| {
                format!("plugin service `{}` is not connected", self.manifest.id)
            }));
        };
        let (offered, recorded_failure) = self
            .state
            .lock()
            .map(|state| {
                (
                    state.actions.iter().any(|info| info.name == action),
                    state.failure.clone(),
                )
            })
            .unwrap_or((false, None));
        // A recorded failure means the action list may be stale even when the
        // call connection still looks healthy; refuse until a reconnect or
        // re-describe clears it.
        if let Some(failure) = recorded_failure {
            return Err(failure);
        }
        if !offered {
            return Err(format!(
                "plugin service `{}` does not offer `{action}`",
                self.manifest.id
            ));
        }
        match client.request(&full, params) {
            Ok(value) => Ok(value),
            Err(ClientError::Service(message)) => Err(message),
            Err(ClientError::Connection(message)) => {
                // The connection is unusable; the supervisor reconnects and
                // re-describes before the next call can use it.
                *slot = None;
                drop(slot);
                if let Ok(mut state) = self.state.lock() {
                    state.failure = Some(message.clone());
                }
                self.report_failure(&message);
                Err(message)
            }
        }
    }
}

impl Drop for ServiceContext {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        for worker in self.workers.drain(..) {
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

/// Restores the call connection and re-describes the service.
///
/// Connect and describe run outside every lock, so a blocked service cannot
/// block calls, `actions()` or the daemon. Only installing the result touches
/// the shared state, briefly.
fn spawn_supervisor(
    socket: PathBuf,
    manifest: PluginManifest,
    client: Arc<Mutex<Option<ServiceClient>>>,
    state: Arc<Mutex<ActionState>>,
    failure: FailureHook,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    thread::spawn(move || {
        // One connect attempt at a time: a blocked connect must not leave a
        // thread behind on every retry.
        let mut attempt: Option<ConnectAttempt> = None;
        while !stop.load(Ordering::Relaxed) {
            let disconnected = client.lock().map(|slot| slot.is_none()).unwrap_or(true);
            if disconnected {
                let current = attempt
                    .take()
                    .unwrap_or_else(|| ConnectAttempt::start(&socket));
                match current.wait(CONNECT_TIMEOUT) {
                    Some(Ok(stream)) => {
                        let outcome =
                            ServiceClient::from_stream(stream).and_then(|mut connection| {
                                let deadline = Instant::now() + SERVICE_TIMEOUT;
                                let actions = connection.describe_until(deadline)?;
                                check_permissions(&manifest, &manifest.id, &actions)?;
                                Ok((connection, actions))
                            });
                        match outcome {
                            Ok((connection, actions)) => {
                                if let Ok(mut slot) = client.lock()
                                    && slot.is_none()
                                {
                                    *slot = Some(connection);
                                    drop(slot);
                                    if let Ok(mut state) = state.lock() {
                                        state.actions = actions;
                                        state.failure = None;
                                    }
                                    clear_service_failed(&failure);
                                }
                            }
                            Err(error) => {
                                // The last known action list stays readable but
                                // calls refuse to use it while the failure is
                                // recorded.
                                if let Ok(mut state) = state.lock() {
                                    state.failure = Some(error.clone());
                                }
                                mark_service_failed(&failure, &manifest.id, &error);
                            }
                        }
                    }
                    Some(Err(error)) => {
                        let error = format!(
                            "connecting to plugin service `{}` failed: {error}",
                            socket.display()
                        );
                        if let Ok(mut state) = state.lock() {
                            state.failure = Some(error.clone());
                        }
                        mark_service_failed(&failure, &manifest.id, &error);
                    }
                    None => attempt = Some(current),
                }
            }
            sleep_unless_stopped(&stop, RECONNECT_DELAY);
        }
    })
}

/// Everything one event-forwarder connection needs.
struct Forwarder {
    socket: PathBuf,
    manifest: PluginManifest,
    topics: Vec<String>,
    bus: EventBus,
    stop: Arc<AtomicBool>,
    failure: FailureHook,
    state: Arc<Mutex<ActionState>>,
    /// Pending connection attempt, kept across retries.
    attempt: Option<ConnectAttempt>,
}

fn spawn_event_forwarder(
    socket: PathBuf,
    manifest: PluginManifest,
    bus: EventBus,
    stop: Arc<AtomicBool>,
    failure: FailureHook,
    state: Arc<Mutex<ActionState>>,
) -> JoinHandle<()> {
    let forwarder = Forwarder {
        socket,
        topics: manifest.permissions.events.clone(),
        manifest,
        bus,
        stop,
        failure,
        state,
        attempt: None,
    };
    thread::spawn(move || {
        let mut forwarder = forwarder;
        // The first connection was already described by `ServiceContext::new`.
        let mut first = true;
        while !forwarder.stop.load(Ordering::Relaxed) {
            let redescribe = !first;
            first = false;
            if let Some(error) = forward_events(&mut forwarder, redescribe) {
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
/// Returns the connection error, `None` when stopped or while a connection
/// attempt is still running.
fn forward_events(forwarder: &mut Forwarder, redescribe: bool) -> Option<String> {
    let attempt = forwarder
        .attempt
        .take()
        .unwrap_or_else(|| ConnectAttempt::start(&forwarder.socket));
    let stream = match attempt.wait(CONNECT_TIMEOUT) {
        Some(Ok(stream)) => stream,
        Some(Err(error)) => {
            return Some(format!(
                "connecting to plugin service `{}` failed: {error}",
                forwarder.socket.display()
            ));
        }
        None => {
            // Still connecting: keep the attempt and retry from the loop.
            forwarder.attempt = Some(attempt);
            return None;
        }
    };
    let mut client = match ServiceClient::from_stream(stream) {
        Ok(client) => client,
        Err(error) => return Some(error),
    };
    let Forwarder {
        manifest,
        topics,
        bus,
        stop,
        failure,
        state,
        ..
    } = &*forwarder;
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
    while !stop.load(Ordering::Relaxed) {
        // Each message attempt is short so the stop flag stays responsive;
        // partial lines are kept in the buffer across attempts.
        match read_message(
            &mut client.reader,
            &mut client.buffer,
            Some(Instant::now() + EVENT_POLL),
        ) {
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
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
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
        /// Writes `count` event lines, `delay` apart, then keeps the connection.
        Stream {
            count: usize,
            delay: Duration,
        },
        /// Writes `count` raw bytes, `delay` apart: a line that never completes.
        Trickle {
            count: usize,
            delay: Duration,
        },
        /// Writes nothing and keeps the connection open.
        Silent,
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
        while let Ok(ReadOutcome::Message(request)) = read_message(&mut reader, &mut buffer, None) {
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
                Reply::Stream { count, delay } => {
                    for _ in 0..count {
                        let event = json!({"kind":"event","topic":"ping","payload":{}});
                        if write_message(&mut writer, &event).is_err() {
                            return;
                        }
                        if !delay.is_zero() {
                            thread::sleep(delay);
                        }
                    }
                }
                Reply::Trickle { count, delay } => {
                    for _ in 0..count {
                        if writer.write_all(b"x").is_err() {
                            return;
                        }
                        thread::sleep(delay);
                    }
                }
                Reply::Silent => {}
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

    /// Waits for the supervisor to install a re-described action list.
    fn wait_for_actions(context: &ServiceContext, expected: &str) {
        for _ in 0..500 {
            let actions = context.actions();
            if actions.first().map(|action| action.name.as_str()) == Some(expected) {
                return;
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "actions never became `{expected}`: {:?}",
            context
                .actions()
                .iter()
                .map(|action| action.name.clone())
                .collect::<Vec<_>>()
        );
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
    fn a_malformed_response_is_an_error_and_the_service_reconnects() {
        let socket = temp_socket("malformed.sock");
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        spawn_service(&socket, move |request| match request["kind"].as_str() {
            Some("describe") => {
                Reply::Send(description(json!([{"name":"ping","description":"Ping"}])))
            }
            Some("call") => {
                if counter.fetch_add(1, Ordering::SeqCst) == 0 {
                    // No `kind`: the client cannot classify the response.
                    Reply::Send(json!({}))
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

        let error = context.call("ping", &json!({})).unwrap_err();
        assert!(error.contains("malformed"), "{error}");

        // The daemon keeps serving: the supervisor reconnects, re-describes
        // and the following call succeeds.
        let mut last = String::new();
        for _ in 0..500 {
            match context.call("ping", &json!({})) {
                Ok(value) => {
                    assert_eq!(value, json!("ok"));
                    return;
                }
                Err(error) => last = error,
            }
            thread::sleep(Duration::from_millis(10));
        }
        panic!("the service never recovered: {last}");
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
    fn a_slow_service_load_does_not_hold_up_plugin_queries() {
        let socket = temp_socket("slow-load.sock");
        // describe takes its time; the point is that it blocks the loader,
        // not the manager.
        spawn_service(&socket, |request| match request["kind"].as_str() {
            Some("describe") => {
                thread::sleep(Duration::from_millis(300));
                Reply::Send(description(json!([{"name":"ping","description":"Ping"}])))
            }
            _ => Reply::Close,
        });
        let registry = Registry::new();
        let manager = Arc::new(PluginManager::new(
            registry.shared_handle(),
            EventBus::new(),
        ));
        manager
            .register_service(manifest("echo", &["echo.*"]), socket)
            .unwrap();

        let loader = {
            let manager = Arc::clone(&manager);
            thread::spawn(move || manager.load("echo"))
        };
        // Give the loader time to be inside the service description.
        thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        assert!(manager.status("echo").is_some());
        assert_eq!(manager.list().len(), 1);
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "a query waited for the slow service: {:?}",
            started.elapsed()
        );
        loader.join().unwrap().unwrap();
    }

    #[test]
    fn unloading_while_loading_cancels_without_waiting_for_the_service() {
        let socket = temp_socket("slow-unload.sock");
        spawn_service(&socket, |request| match request["kind"].as_str() {
            Some("describe") => {
                thread::sleep(Duration::from_millis(300));
                Reply::Send(description(json!([{"name":"ping","description":"Ping"}])))
            }
            _ => Reply::Close,
        });
        let registry = Registry::new();
        let manager = Arc::new(PluginManager::new(
            registry.shared_handle(),
            EventBus::new(),
        ));
        manager
            .register_service(manifest("echo", &["echo.*"]), socket)
            .unwrap();

        let loader = {
            let manager = Arc::clone(&manager);
            thread::spawn(move || manager.load("echo"))
        };
        thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        manager.unload("echo").unwrap();
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "unload waited for the in-flight load: {:?}",
            started.elapsed()
        );
        // The load notices the cancellation once the service answers.
        assert!(loader.join().unwrap().is_err());
        assert_eq!(manager.status("echo").unwrap().state, PluginState::Disabled);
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
        // ...the supervisor reconnects and re-describes, so only beta is left.
        wait_for_actions(&context, "beta");
        assert_eq!(context.call("beta", &json!({})).unwrap(), json!("ok"));
    }

    #[test]
    fn a_recorded_failure_refuses_calls_even_with_a_healthy_connection() {
        let socket = temp_socket("failure-refuses.sock");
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
            ServiceContext::new(manifest("echo", &["echo.*"]), socket, EventBus::new()).unwrap();
        // The call connection is still installed, but the cached action list
        // is known to be stale.
        context.state.lock().unwrap().failure = Some("stale description".to_owned());

        let error = context.call("ping", &json!({})).unwrap_err();
        assert!(error.contains("stale description"), "{error}");
        assert_eq!(calls.load(Ordering::SeqCst), 0, "the service was called");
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

        let mut error = String::new();
        for _ in 0..500 {
            error = context.call("alpha", &json!({})).unwrap_err();
            if error.contains("cannot describe") {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(error.contains("cannot describe"), "{error}");
        // The last known list is kept for inspection, never used for calls.
        assert_eq!(context.actions()[0].name, "alpha");
    }

    #[test]
    fn a_service_streaming_events_forever_times_out_the_call() {
        let socket = temp_socket("streaming.sock");
        spawn_service(&socket, |request| match request["kind"].as_str() {
            Some("describe") => {
                Reply::Send(description(json!([{"name":"ping","description":"Ping"}])))
            }
            Some("call") => Reply::Stream {
                count: 1000,
                delay: Duration::ZERO,
            },
            _ => {
                Reply::Send(json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}))
            }
        });
        let context =
            ServiceContext::new(manifest("echo", &["echo.*"]), socket, EventBus::new()).unwrap();
        let started = Instant::now();
        let error = context.call("ping", &json!({})).unwrap_err();
        assert!(error.contains("did not answer"), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "the call was not bounded: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_slow_event_stream_hits_the_request_deadline() {
        let socket = temp_socket("slow-stream.sock");
        spawn_service(&socket, |request| match request["kind"].as_str() {
            Some("call") => Reply::Stream {
                count: 1000,
                delay: Duration::from_millis(20),
            },
            _ => {
                Reply::Send(json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}))
            }
        });
        let mut client = ServiceClient::connect(&socket).unwrap();
        let started = Instant::now();
        let error = match client.request_within("echo.ping", &json!({}), Duration::from_millis(150))
        {
            Err(error) => error.message(),
            Ok(value) => panic!("expected a timeout, got {value}"),
        };
        assert!(error.contains("did not answer"), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the deadline did not bound the request: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_trickling_service_cannot_outlive_the_request_deadline() {
        let socket = temp_socket("trickle.sock");
        spawn_service(&socket, |request| match request["kind"].as_str() {
            Some("call") => Reply::Trickle {
                count: 200,
                delay: Duration::from_millis(20),
            },
            _ => {
                Reply::Send(json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}))
            }
        });
        let mut client = ServiceClient::connect(&socket).unwrap();
        let started = Instant::now();
        let error = match client.request_within("echo.ping", &json!({}), Duration::from_millis(150))
        {
            Err(error) => error.message(),
            Ok(value) => panic!("expected a timeout, got {value}"),
        };
        assert!(error.contains("did not answer"), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the deadline did not bound the request: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn describe_of_a_silent_service_times_out() {
        let socket = temp_socket("silent.sock");
        spawn_service(&socket, |_request| Reply::Silent);
        let mut client = ServiceClient::connect(&socket).unwrap();
        let started = Instant::now();
        let error = client
            .describe_until(Instant::now() + Duration::from_millis(150))
            .unwrap_err();
        assert!(error.contains("did not answer"), "{error}");
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "the deadline did not bound describe: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn a_silent_service_fails_startup_within_the_bound() {
        let socket = temp_socket("silent-startup.sock");
        spawn_service(&socket, |_request| Reply::Silent);
        let started = Instant::now();
        let error =
            match ServiceContext::new(manifest("echo", &["echo.*"]), socket, EventBus::new()) {
                Ok(_) => panic!("the service context accepted a silent service"),
                Err(error) => error,
            };
        assert!(error.contains("did not answer"), "{error}");
        assert!(
            started.elapsed() < SERVICE_TIMEOUT + Duration::from_secs(1),
            "startup was not bounded: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn listing_actions_does_not_wait_for_a_call() {
        let socket = temp_socket("busy.sock");
        let started = Arc::new(AtomicBool::new(false));
        let handler_started = Arc::clone(&started);
        spawn_fake_service(&socket, move |request| match request["kind"].as_str() {
            Some("describe") => description(json!([{"name":"ping","description":"Ping"}])),
            Some("call") => {
                handler_started.store(true, Ordering::SeqCst);
                thread::sleep(Duration::from_millis(500));
                json!({"kind":"value","id":request["id"],"value":"done"})
            }
            _ => json!({"kind":"error","id":0,"code":"bad_request","message":"unknown"}),
        });
        let registry = Registry::new();
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_service(manifest("echo", &["echo.*"]), socket)
            .unwrap();
        manager.load("echo").unwrap();

        let handle = registry.shared_handle();
        let caller = thread::spawn(move || handle.call("echo", "ping", &json!({})));
        for _ in 0..500 {
            if started.load(Ordering::SeqCst) {
                break;
            }
            thread::sleep(Duration::from_millis(1));
        }
        assert!(
            started.load(Ordering::SeqCst),
            "the call never reached the service"
        );

        let listed_at = Instant::now();
        let listed = registry.list();
        let waited = listed_at.elapsed();
        assert!(
            waited < Duration::from_millis(200),
            "list waited {waited:?} for the call"
        );
        assert_eq!(listed["echo"][0].name, "ping");
        assert_eq!(caller.join().unwrap().unwrap(), json!("done"));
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
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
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
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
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
