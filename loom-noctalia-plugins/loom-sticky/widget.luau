--!nonstrict
-- Bar widget: nsticky-style workflow through loom-companion.
-- Left click toggles staging for the focused window, right click toggles the
-- configured scratchpad slot, middle click lists staged windows.

local function run(args)
  noctalia.runAsync(args, function(result)
    if result.exitCode ~= 0 then
      noctalia.notifyError("Loom Sticky", result.stderr or "companion call failed")
    end
  end)
end

function update()
  noctalia.setUpdateInterval(60000)
  barWidget.setGlyph("pin")
  barWidget.setText("")
  barWidget.setTooltip("click = stage/unstage, right click = scratchpad")
end

function onClick()
  if not noctalia.commandExists("loom-companion") then
    noctalia.notifyError("Loom Sticky", "loom-companion is not installed")
    return
  end
  run({ "loom-companion", "call", "stage", "toggle", "{}" })
end

function onRightClick()
  if not noctalia.commandExists("loom-companion") then
    noctalia.notifyError("Loom Sticky", "loom-companion is not installed")
    return
  end
  local slot = noctalia.getConfig("scratchpad") or "term"
  local params = noctalia.json.encode({ name = slot })
  if params == nil then
    noctalia.notifyError("Loom Sticky", "could not encode the scratchpad slot")
    return
  end
  run({ "loom-companion", "call", "scratchpad", "toggle", params })
end

function onMiddleClick()
  noctalia.runInTerminal("loom-companion call stage list")
end

function onIpc(event)
  if event == "refresh" then
    update()
  elseif event == "click" then
    onClick()
  elseif event == "right-click" then
    onRightClick()
  elseif event == "middle-click" then
    onMiddleClick()
  end
end
