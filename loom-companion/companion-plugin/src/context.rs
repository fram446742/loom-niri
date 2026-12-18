//! `plugins.*`: diagnostics and control for the plugin manager.
//!
//! One [`Plugins`] context wraps the daemon's shared [`PluginManager`]. It
//! exposes read-only views (`list`, `status`, `explain`) and lifecycle control
//! (`enable`, `disable`, `reload`). Every mutating action takes the manager
//! lock, performs the change and releases the lock before building its
//! response, so no plugin code or later work runs while the manager is locked.

use std::sync::{Arc, Mutex, MutexGuard};

use companion_core::{ActionInfo, Context, ParamInfo, PluginState, PluginStatus};
use serde_json::{Value, json};

use crate::PluginManager;

/// The `plugins.*` context around the daemon's shared plugin manager.
pub struct Plugins {
    manager: Arc<Mutex<PluginManager>>,
}

impl Plugins {
    /// Builds the context around `manager`.
    ///
    /// The manager is shared with the daemon, so a plugin loaded here is
    /// immediately callable through the registry.
    pub fn new(manager: Arc<Mutex<PluginManager>>) -> Self {
        Self { manager }
    }

    fn lock(&self) -> Result<MutexGuard<'_, PluginManager>, String> {
        self.manager
            .lock()
            .map_err(|_| "the plugin manager lock is poisoned".to_owned())
    }

    fn list(&self) -> Result<Value, String> {
        let plugins = {
            let manager = self.lock()?;
            manager.list()
        };
        Ok(json!({ "count": plugins.len(), "plugins": plugins }))
    }

    fn status(&self, params: &Value) -> Result<Value, String> {
        let id = id_param(params)?;
        let plugin = {
            let manager = self.lock()?;
            status_of(&manager, id)?
        };
        Ok(json!({ "plugin": plugin }))
    }

    fn enable(&self, params: &Value) -> Result<Value, String> {
        let id = id_param(params)?;
        let plugin = {
            let mut manager = self.lock()?;
            manager
                .enable(id)
                .map_err(|error| format!("cannot enable plugin `{id}`: {error}"))?;
            status_of(&manager, id)?
        };
        Ok(json!({ "id": id, "enabled": true, "plugin": plugin }))
    }

    fn disable(&self, params: &Value) -> Result<Value, String> {
        let id = id_param(params)?;
        let plugin = {
            let mut manager = self.lock()?;
            manager
                .disable(id)
                .map_err(|error| format!("cannot disable plugin `{id}`: {error}"))?;
            status_of(&manager, id)?
        };
        Ok(json!({ "id": id, "disabled": true, "plugin": plugin }))
    }

    fn reload(&self, params: &Value) -> Result<Value, String> {
        match optional_id_param(params)? {
            Some(id) => {
                let plugin = {
                    let mut manager = self.lock()?;
                    manager
                        .reload(id)
                        .map_err(|error| format!("cannot reload plugin `{id}`: {error}"))?;
                    status_of(&manager, id)?
                };
                Ok(json!({ "id": id, "reloaded": true, "plugin": plugin }))
            }
            None => self.reload_all(),
        }
    }

    /// Reloads every plugin that is loaded or failed.
    ///
    /// A plugin in `Disabled` is left alone and reported under `skipped`:
    /// reload must not silently enable something that was disabled or never
    /// loaded. One plugin's failure is reported in the result instead of
    /// hiding the others.
    fn reload_all(&self) -> Result<Value, String> {
        let (ids, skipped): (Vec<String>, Vec<String>) = {
            let manager = self.lock()?;
            manager.list().into_iter().fold(
                (Vec::new(), Vec::new()),
                |(mut ids, mut skipped), status| {
                    if matches!(status.state, PluginState::Disabled) {
                        skipped.push(status.id);
                    } else {
                        ids.push(status.id);
                    }
                    (ids, skipped)
                },
            )
        };
        let mut reloaded = Vec::new();
        let mut failed = Vec::new();
        for id in ids {
            // One lock per plugin: a slow reload never blocks the others'
            // status queries for longer than its own load.
            let outcome = {
                let mut manager = self.lock()?;
                manager.reload(&id)
            };
            match outcome {
                Ok(()) => reloaded.push(id),
                Err(error) => failed.push(json!({ "id": id, "error": error })),
            }
        }
        Ok(json!({ "reloaded": reloaded, "failed": failed, "skipped": skipped }))
    }

    fn explain(&self, params: &Value) -> Result<Value, String> {
        let id = id_param(params)?;
        let (plugin, audit) = {
            let manager = self.lock()?;
            let plugin = status_of(&manager, id)?;
            let audit = manager.audit_for(id);
            (plugin, audit)
        };
        let entries = audit.len();
        let denied = audit.iter().filter(|entry| !entry.allowed).count();
        let last = audit.last().cloned();
        Ok(json!({
            "plugin": plugin,
            "audit": audit,
            "summary": {
                "entries": entries,
                "denied": denied,
                "last": last,
            },
        }))
    }
}

impl Context for Plugins {
    fn namespace(&self) -> &'static str {
        "plugins"
    }

    fn actions(&self) -> Vec<ActionInfo> {
        vec![
            ActionInfo::new("list", "Every registered plugin with its runtime and state"),
            ActionInfo::new("status", "One plugin's runtime and state")
                .with_params([required_id()]),
            ActionInfo::new("enable", "Enable a plugin and load it into the registry")
                .with_params([required_id()]),
            ActionInfo::new("disable", "Unload a plugin and disable it")
                .with_params([required_id()]),
            ActionInfo::new(
                "reload",
                "Reload one plugin, or every loaded or failed plugin",
            )
            .with_params([ParamInfo::string(
                "id",
                false,
                "plugin id; omit to reload every loaded or failed plugin",
            )]),
            ActionInfo::new("explain", "One plugin's state plus its audit history")
                .with_params([required_id()]),
        ]
    }

    fn call(&self, action: &str, params: &Value) -> Result<Value, String> {
        match action {
            "list" => self.list(),
            "status" => self.status(params),
            "enable" => self.enable(params),
            "disable" => self.disable(params),
            "reload" => self.reload(params),
            "explain" => self.explain(params),
            other => Err(format!("unknown action `plugins.{other}`")),
        }
    }
}

fn required_id() -> ParamInfo {
    ParamInfo::string("id", true, "plugin id")
}

/// Reads the required `id` argument, rejecting missing, non-string and empty ids.
fn id_param(params: &Value) -> Result<&str, String> {
    let id = params
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing string `id`".to_owned())?;
    let id = id.trim();
    if id.is_empty() {
        return Err("`id` must not be empty".to_owned());
    }
    Ok(id)
}

/// Reads the optional `id` argument; `null` and a missing field both mean "all".
fn optional_id_param(params: &Value) -> Result<Option<&str>, String> {
    match params.get("id") {
        None | Some(Value::Null) => Ok(None),
        Some(_) => id_param(params).map(Some),
    }
}

fn status_of(manager: &PluginManager, id: &str) -> Result<PluginStatus, String> {
    manager
        .status(id)
        .ok_or_else(|| format!("unknown plugin `{id}`"))
}

#[cfg(test)]
// The task brief's tests construct the unit context with `default()`.
#[allow(clippy::default_constructed_unit_structs)]
mod tests {
    use std::sync::{Arc, Mutex};

    use companion_core::{
        ActionInfo, Context, EventBus, PluginManifest, PluginPermissions, PluginRuntime,
        PluginState, Registry,
    };
    use serde_json::{Value, json};

    use super::Plugins;
    use crate::PluginManager;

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

    fn context() -> (Registry, Plugins) {
        let registry = Registry::new();
        let manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        let context = Plugins::new(Arc::new(Mutex::new(manager)));
        (registry, context)
    }

    fn register(context: &Plugins, id: &str) {
        context
            .manager
            .lock()
            .unwrap()
            .register_compiled(
                manifest(id, &[&format!("{id}.*")]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
    }

    #[test]
    fn plugins_context_lists_and_toggles() {
        let registry = Registry::new();
        let mut manager = PluginManager::new(registry.shared_handle(), EventBus::new());
        manager
            .register_compiled(
                manifest("echo", &["echo.*"]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        let context = Plugins::new(Arc::new(Mutex::new(manager)));
        let listed = context.call("list", &json!({})).unwrap();
        assert_eq!(listed["plugins"][0]["id"], "echo");
        context.call("enable", &json!({"id":"echo"})).unwrap();
        assert!(registry.shared_handle().contains("echo"));
        context.call("disable", &json!({"id":"echo"})).unwrap();
        assert!(!registry.shared_handle().contains("echo"));
    }

    #[test]
    fn status_and_explain_report_state_and_audit() {
        let (_registry, context) = context();
        register(&context, "echo");

        let status = context.call("status", &json!({"id": "echo"})).unwrap();
        assert_eq!(status["plugin"]["id"], "echo");
        assert_eq!(status["plugin"]["state"], json!(PluginState::Disabled));

        context.call("enable", &json!({"id": "echo"})).unwrap();
        let status = context.call("status", &json!({"id": "echo"})).unwrap();
        assert_eq!(status["plugin"]["state"], json!(PluginState::Loaded));

        let explained = context.call("explain", &json!({"id": "echo"})).unwrap();
        assert_eq!(explained["plugin"]["id"], "echo");
        assert_eq!(explained["summary"]["denied"], 0);
        assert!(explained["summary"]["entries"].as_u64().unwrap() >= 1);
        assert_eq!(explained["summary"]["last"]["action"], "load");
        assert_eq!(explained["summary"]["last"]["allowed"], true);
    }

    #[test]
    fn every_action_validates_the_id() {
        let (_registry, context) = context();
        register(&context, "echo");

        for action in ["status", "enable", "disable", "explain"] {
            let missing = context.call(action, &json!({})).unwrap_err();
            assert!(missing.contains("id"), "{action}: {missing}");

            let not_a_string = context.call(action, &json!({"id": 7})).unwrap_err();
            assert!(not_a_string.contains("id"), "{action}: {not_a_string}");

            let empty = context.call(action, &json!({"id": "  "})).unwrap_err();
            assert!(empty.contains("id"), "{action}: {empty}");

            let unknown = context.call(action, &json!({"id": "missing"})).unwrap_err();
            assert!(unknown.contains("missing"), "{action}: {unknown}");
        }

        // `reload` accepts a missing id (reload all), but a supplied one is
        // validated like every other action's.
        let not_a_string = context.call("reload", &json!({"id": 7})).unwrap_err();
        assert!(not_a_string.contains("id"), "{not_a_string}");
        let empty = context.call("reload", &json!({"id": "  "})).unwrap_err();
        assert!(empty.contains("id"), "{empty}");
        let unknown_reload = context
            .call("reload", &json!({"id": "missing"}))
            .unwrap_err();
        assert!(unknown_reload.contains("missing"), "{unknown_reload}");
    }

    #[test]
    fn reload_rebuilds_one_plugin_and_skips_disabled_ones() {
        let (registry, context) = context();
        register(&context, "echo");
        register(&context, "other");
        context.call("enable", &json!({"id": "echo"})).unwrap();

        let one = context.call("reload", &json!({"id": "echo"})).unwrap();
        assert_eq!(one["reloaded"], true);
        assert_eq!(one["plugin"]["state"], json!(PluginState::Loaded));

        // `other` was never enabled, so a reload-all leaves it disabled.
        let all = context.call("reload", &json!({})).unwrap();
        assert_eq!(all["reloaded"], json!(["echo"]));
        assert!(all["failed"].as_array().unwrap().is_empty());
        assert_eq!(all["skipped"], json!(["other"]));
        assert!(registry.shared_handle().contains("echo"));
        assert!(!registry.shared_handle().contains("other"));
    }

    #[test]
    fn reload_all_reports_one_failure_without_hiding_the_others() {
        let (_registry, context) = context();
        register(&context, "echo");
        // A plugin whose context claims a namespace it may not use fails on
        // every load; reload-all must keep going and report it.
        context
            .manager
            .lock()
            .unwrap()
            .register_compiled(
                manifest("denied", &["other.*"]),
                Box::new(|| Box::new(EchoContext::default())),
            )
            .unwrap();
        context.call("enable", &json!({"id": "echo"})).unwrap();
        let _ = context.call("enable", &json!({"id": "denied"}));

        let all = context.call("reload", &json!({})).unwrap();
        assert_eq!(all["reloaded"], json!(["echo"]));
        assert_eq!(all["failed"][0]["id"], "denied");
        assert!(
            all["failed"][0]["error"]
                .as_str()
                .unwrap()
                .contains("namespace")
        );
    }
}
