#!/usr/bin/env bash
# Validate the Noctalia plugin source without running the shell.
#
# - parses every plugin.toml and checks the required identity fields;
# - checks that every [[widget]] entry points at an existing file;
# - parses every .luau entry with lua5.4 (syntax only);
# - executes every widget against a stub Noctalia runtime (callbacks must not
#   error, runInTerminal must receive a string, screentime must read the tagged
#   loom-companion response);
# - checks that plugin ids are unique and match their directory name;
# - checks translation JSON files.
set -euo pipefail

root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
cd "$root"

command -v python3 >/dev/null || { echo "python3 is required"; exit 1; }
lua_bin=${LUA_BIN:-}
if [ -z "$lua_bin" ]; then
    for candidate in luau lua5.4 lua5.3 lua; do
        if command -v "$candidate" >/dev/null 2>&1; then
            lua_bin=$candidate
            break
        fi
    done
fi
[ -n "$lua_bin" ] || { echo "no Lua interpreter found (set LUA_BIN)"; exit 1; }

python3 - "$root" <<'PY'
import json
import pathlib
import sys
import tomllib

root = pathlib.Path(sys.argv[1])
ids = {}
count = 0
for manifest in sorted(root.glob("*/plugin.toml")):
    data = tomllib.loads(manifest.read_text())
    plugin_dir = manifest.parent.name
    for key in ("id", "name", "version", "plugin_api", "license"):
        if key not in data:
            raise SystemExit(f"{manifest}: missing {key}")
    if "/" not in data["id"]:
        raise SystemExit(f"{manifest}: id must be author/plugin")
    if data["id"].split("/", 1)[1] != plugin_dir:
        raise SystemExit(
            f"{manifest}: id suffix must match directory {plugin_dir!r}"
        )
    if data["id"] in ids:
        raise SystemExit(f"duplicate plugin id {data['id']}")
    ids[data["id"]] = str(manifest)
    widgets = data.get("widget", [])
    if not widgets:
        raise SystemExit(f"{manifest}: no [[widget]] entries")
    for widget in widgets:
        entry = widget.get("entry")
        if not entry:
            raise SystemExit(f"{manifest}: widget without entry")
        path = manifest.parent / entry
        if not path.is_file():
            raise SystemExit(f"{manifest}: missing entry {path}")
        actions = widget.get("actions", {})
        if plugin_dir == "loom-sticky" and actions.get("middle") != "none":
            raise SystemExit(
                f"{manifest}: loom-sticky must free the middle button with "
                '[widget.actions] middle = "none" for onMiddleClick'
            )
        count += 1
    translations = manifest.parent / "translations"
    if translations.is_dir():
        for lang in translations.glob("*.json"):
            json.loads(lang.read_text())
print(f"manifests: {len(ids)} plugins, {count} widget entries")
PY

while IFS= read -r -d '' script; do
    SCRIPT="$script" "$lua_bin" -e 'assert(loadfile(os.getenv("SCRIPT")))'
    echo "ok: ${script#"$root"/}"
done < <(find "$root" -name '*.luau' -print0 | sort -z)

"$lua_bin" - "$root" <<'LUA'
-- Stub-runtime checks: load each widget in an isolated environment, call every
-- callback Noctalia can deliver, and assert the host-facing argument types.
local root = assert(arg[1], "widget root")
if not _VERSION:match("^Luau") and _VERSION:match("^Lua 5%.[01]$") then
  print("stub runtime: skipped (needs Lua 5.2+ or Luau, have " .. _VERSION .. ")")
  return
end

local apps = {
  "loom-audio", "loom-companion", "loom-monitor", "loom-screentime",
  "loom-session", "loom-shot", "loom-sidepanels", "loom-sticky", "loom-wallpaper",
}
local failures = {}
local function fail(app, message) failures[#failures + 1] = app .. ": " .. message end

local function read(path)
  local file = assert(io.open(path, "r"), "cannot read " .. path)
  local source = file:read("*a")
  file:close()
  return source
end

local function load_widget(app, env)
  local path = root .. "/" .. app .. "/widget.luau"
  setmetatable(env, { __index = _G })
  local chunk, err = load(read(path), "@" .. path, "t", env)
  if not chunk then return nil, err end
  return chunk
end

local function stub(overrides)
  local calls = {}
  local widget = {}
  local methods = {
    "setText", "setColor", "setGlyph", "setTooltip", "setVisible", "render",
  }
  for _, name in ipairs(methods) do
    widget[name] = function(value) calls[name] = value end
  end
  local noctalia = {
    setUpdateInterval = function() end,
    commandExists = function() return true end,
    runAsync = function(_, _) return true end,
    runInTerminal = function(command)
      if type(command) ~= "string" then
        error("runInTerminal expects a string, got " .. type(command), 2)
      end
      return true
    end,
    notify = function() end,
    notifyError = function() end,
    json = { decode = function() return nil end, encode = function() return "{}" end },
    getConfig = function() return "scratchpad" end,
  }
  for key, value in pairs(overrides or {}) do
    noctalia[key] = value
  end
  return { noctalia = noctalia, barWidget = widget, calls = calls }
end

local function exercise(app, env)
  local chunk, err = load_widget(app, env)
  if not chunk then fail(app, "load: " .. tostring(err)); return end
  local ok, load_err = pcall(chunk)
  if not ok then fail(app, "top-level: " .. tostring(load_err)) end
  local function call(name, ...)
    if type(env[name]) ~= "function" then return end
    local passed, call_err = pcall(env[name], ...)
    if not passed then fail(app, name .. ": " .. tostring(call_err)) end
  end
  call("update")
  call("onClick")
  call("onRightClick")
  call("onMiddleClick")
  call("onScroll", "vertical", 1, true)
  for _, event in ipairs({ "refresh", "click", "right-click", "middle-click" }) do
    call("onIpc", event, nil)
  end
end

for _, app in ipairs(apps) do
  exercise(app, stub())
end

-- The screentime widget must unwrap loom-companion's tagged response.
do
  local text
  local env = stub({
    runAsync = function(_, callback)
      callback({ exitCode = 0, stdout = "tagged", stderr = "" })
      return true
    end,
    json = {
      decode = function()
        return { kind = "value", value = { total_seconds = 125 } }
      end,
      encode = function() return "{}" end,
    },
  })
  env.barWidget.setText = function(value) text = value end
  local chunk = load_widget("loom-screentime", env)
  if chunk then
    local ok, err = pcall(function()
      assert(chunk)()
      if type(env.update) == "function" then env.update() end
    end)
    if not ok then fail("loom-screentime", "update: " .. tostring(err)) end
    if text ~= "2m" then
      fail("loom-screentime", "tagged total_seconds not shown (text=" .. tostring(text) .. ")")
    end
  end
end

if #failures > 0 then
  for _, message in ipairs(failures) do io.stderr:write("stub runtime: " .. message .. "\n") end
  os.exit(1)
end
print("stub runtime: all widgets load and their callbacks run")
LUA

echo "all Noctalia plugin checks passed (syntax + stub runtime: $lua_bin)"
