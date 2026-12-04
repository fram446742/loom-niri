--!nonstrict
-- Bar widget: total tracked desktop time. Left click opens the per-app ranking
-- in a terminal, right click opens the companion command reference.

local function format_total(seconds)
  local minutes = math.floor((seconds or 0) / 60)
  if minutes < 60 then
    return string.format("%dm", minutes)
  end
  return string.format("%dh%02dm", math.floor(minutes / 60), minutes % 60)
end

local function refresh()
  if not noctalia.commandExists("loom-companion") then
    barWidget.setText("time?")
    return
  end
  noctalia.runAsync({ "loom-companion", "call", "screentime", "status" }, function(result)
    if result.exitCode ~= 0 then
      barWidget.setText("time!")
      return
    end
    -- loom-companion prints the whole tagged response: {kind = "value", value = {...}}.
    local response = noctalia.json.decode(result.stdout)
    local payload = nil
    if type(response) == "table" and response.kind == "value" then
      payload = response.value
    end
    barWidget.setText(format_total(payload and payload.total_seconds))
  end)
end

function update()
  noctalia.setUpdateInterval(60000)
  barWidget.setGlyph("clock")
  barWidget.setTooltip("Tracked desktop time by loom-companion")
  refresh()
end

function onClick()
  if noctalia.commandExists("loom-companion") then
    noctalia.runInTerminal("loom-companion call screentime top")
  else
    noctalia.notifyError("Loom Screen Time", "loom-companion is not installed")
  end
end

function onRightClick()
  if noctalia.commandExists("loom-companion") then
    noctalia.runInTerminal("loom-companion describe")
  end
end

function onIpc(event)
  if event == "refresh" then
    refresh()
  elseif event == "click" then
    onClick()
  elseif event == "right-click" then
    onRightClick()
  end
end
