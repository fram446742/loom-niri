--!nonstrict
-- Bar widget: loom-companion daemon status. Left click opens the action
-- registry in a terminal, right click opens the companion README.

local label = "companion"

local function set_state(ok, text)
  label = text
  if ok then
    barWidget.setColor("primary", "script")
  else
    barWidget.setColor("error", "script")
  end
  barWidget.setText(label)
end

local function refresh()
  if not noctalia.commandExists("loom-companion") then
    set_state(false, "companion?")
    return
  end
  noctalia.runAsync({ "loom-companion", "status" }, function(result)
    if result.exitCode == 0 then
      set_state(true, "companion")
    else
      set_state(false, "companion!")
    end
  end)
end

function update()
  noctalia.setUpdateInterval(10000)
  barWidget.setGlyph("robot")
  barWidget.setTooltip("loom-companion daemon")
  refresh()
end

function onClick()
  if noctalia.commandExists("loom-companion") then
    noctalia.runInTerminal("loom-companion describe")
  else
    noctalia.notifyError("Loom Companion", "loom-companion is not installed")
  end
end

function onRightClick()
  noctalia.runAsync({ "loom-settings" })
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
