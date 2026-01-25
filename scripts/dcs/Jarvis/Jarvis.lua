-- Jarvis Export Module
-- Install: Copy Jarvis folder to Scripts/Jarvis/
-- Add to Export.lua: dofile(lfs.writedir()..[[Scripts\Jarvis\Jarvis.lua]])

local socket = require("socket")

-- Try to load JSON library (DCS includes dkjson)
local JSON
do
    local ok, lib = pcall(require, "dkjson")
    if ok then
        JSON = lib
    else
        ok, lib = pcall(require, "JSON")
        if ok then
            JSON = lib
        end
    end
end

local jarvis = {
    host = "127.0.0.1",
    port = 44100,
    client = nil,
    buffer = "",
    connected = false,
    reconnect_interval = 5,
    last_reconnect = 0,
    version = "1.2.0"
}

local commandQueue = {}
local messageQueue = {}

local function jarvisLog(level, message)
    if log and log.write then
        log.write("JARVIS", level, message)
    end
end

local function jsonEncode(data)
    if not JSON then
        return nil, "No JSON library available"
    end
    local ok, result = pcall(function()
        if JSON.encode then
            return JSON:encode(data)
        elseif JSON.stringify then
            return JSON:stringify(data)
        end
    end)
    if ok and result then
        return result
    end
    return nil, "JSON encode failed"
end

local function jsonDecode(str)
    if not JSON then
        return nil, "No JSON library available"
    end
    local ok, result = pcall(function()
        if JSON.decode then
            return JSON:decode(str)
        elseif JSON.parse then
            return JSON:parse(str)
        end
    end)
    if ok and result then
        return result
    end
    return nil, "JSON decode failed"
end

function jarvis.queueKeyAction(keyCode, isDown, executeTime)
    table.insert(commandQueue, {
        keyCode = keyCode,
        isDown = isDown,
        executeTime = executeTime
    })
end

function jarvis.queueAction(action, executeTime)
    table.insert(commandQueue, {
        action = action,
        executeTime = executeTime
    })
end

function jarvis.processCommandQueue()
    local now = socket.gettime()
    if #commandQueue == 0 then return end

    table.sort(commandQueue, function(a, b) return a.executeTime < b.executeTime end)

    local remaining = {}
    for _, item in ipairs(commandQueue) do
        if now >= item.executeTime then
            if item.keyCode then
                if item.isDown then
                    Input.keyDown(item.keyCode)
                else
                    Input.keyUp(item.keyCode)
                end
            elseif item.action then
                local ok, err = pcall(item.action)
                if not ok then
                    jarvisLog(log.ERROR, "Command queue action error: " .. tostring(err))
                end
            end
        else
            table.insert(remaining, item)
        end
    end

    commandQueue = remaining
end

local JESTER_DEVICE = 62
local JESTER_WHEEL_OPEN = 3550
local JESTER_WHEEL_CLOSE = 3725
local JESTER_OPTION_DELAY = 0.12

local COMM_MAPPINGS = {
    ["COMMS.TANKER_REQUEST_REFUEL"] = {8, 1, 1},
    ["COMMS.TANKER_READY_PRECONTACT"] = {8, 1, 2},
    ["COMMS.TANKER_REFUELING_COMPLETE"] = {8, 1, 4},
    ["COMMS.AWACS_DECLARE"] = {8, 2, 1},
    ["COMMS.AWACS_PICTURE"] = {8, 2, 2},
    ["COMMS.ATC_INBOUND"] = {8, 3, 1},
    ["COMMS.ATC_REQUEST_LANDING"] = {8, 3, 2},
    ["COMMS.MARSHAL_CHECKIN"] = {8, 4, 1},
    ["COMMS.BALL_CALL"] = {8, 4, 4},
    ["COMMS.WINGMAN_ATTACK"] = {1, 1},
    ["COMMS.WINGMAN_COVER"] = {1, 2},
    ["COMMS.WINGMAN_REJOIN"] = {1, 3},
    ["COMMS.GROUND_POWER_ON"] = {8, 2, 1}
}

local COMM_KEY_DELAY = 0.15

function jarvis.send(msg)
    if not jarvis.connected or not jarvis.client then
        return false, "Not connected"
    end

    local json, err = jsonEncode(msg)
    if not json then
        jarvisLog(log.WARNING, "JSON encode failed: " .. tostring(err))
        return false, err
    end

    local ok, sendErr = jarvis.client:send(json .. "\n")
    if not ok then
        jarvisLog(log.WARNING, "Send failed: " .. tostring(sendErr))
        jarvis.connected = false
        return false, sendErr
    end

    return true
end

function jarvis.connect()
    jarvis.client = socket.tcp()
    jarvis.client:settimeout(1)

    local result, err = jarvis.client:connect(jarvis.host, jarvis.port)

    if result == 1 then
        jarvis.client:settimeout(0)
        jarvis.connected = true
        jarvisLog(log.INFO, "Connected to Jarvis Core at " .. jarvis.host .. ":" .. jarvis.port)

        jarvis.send({
            type = "hello",
            version = jarvis.version,
            source = "dcs_export"
        })

        return true
    end

    jarvisLog(log.WARNING, "Failed to connect: " .. tostring(err))
    jarvis.connected = false
    if jarvis.client then
        jarvis.client:close()
        jarvis.client = nil
    end
    return false
end

function jarvis.disconnect()
    if jarvis.client then
        jarvis.client:close()
        jarvis.client = nil
    end
    jarvis.connected = false
    jarvis.buffer = ""
end

function jarvis.executeJesterSequence(sequence)
    if not sequence or #sequence == 0 then
        return { success = false, error = "Empty sequence" }
    end

    local device = GetDevice(JESTER_DEVICE)
    if not device then
        return { success = false, error = "Jester device not available" }
    end

    device:performClickableAction(JESTER_WHEEL_OPEN, 1)

    local now = socket.gettime()
    for i, option in ipairs(sequence) do
        local selectCommand = JESTER_WHEEL_OPEN + option
        jarvis.queueAction(function()
            local dev = GetDevice(JESTER_DEVICE)
            if dev then
                dev:performClickableAction(selectCommand, -1)
            end
        end, now + JESTER_OPTION_DELAY * i)
    end

    jarvisLog(log.INFO, "Jester sequence: [" .. table.concat(sequence, ", ") .. "]")
    return { success = true }
end

function jarvis.sendCommKeySequence(sequence)
    if not sequence or #sequence == 0 then
        return { success = false, error = "Empty key sequence" }
    end

    local now = socket.gettime()
    for i, key in ipairs(sequence) do
        local keyCode = 0x70 + key - 1
        local pressTime = now + COMM_KEY_DELAY * (i - 1)
        local releaseTime = pressTime + 0.05

        jarvis.queueKeyAction(keyCode, true, pressTime)
        jarvis.queueKeyAction(keyCode, false, releaseTime)
    end

    jarvisLog(log.INFO, "Comm key sequence: [" .. table.concat(sequence, ", ") .. "]")
    return { success = true }
end

function jarvis.sendCommByIntent(intentId)
    local sequence = COMM_MAPPINGS[intentId]
    if not sequence then
        return { success = false, error = "Unknown comm intent: " .. tostring(intentId) }
    end
    return jarvis.sendCommKeySequence(sequence)
end

function jarvis.queryRadioState()
    local result = {}

    if type(LoGetRadioInfo) == "function" then
        local ok, info = pcall(LoGetRadioInfo)
        if ok and info then
            result.info = info
        end
    end

    if type(LoGetRadioFrequency) == "function" then
        local ok, freq = pcall(LoGetRadioFrequency)
        if ok and freq then
            result.frequency_hz = freq
        end
    end

    if type(LoGetRadioModulation) == "function" then
        local ok, modulation = pcall(LoGetRadioModulation)
        if ok and modulation then
            result.modulation = modulation
        end
    end

    if next(result) == nil then
        result.available = false
    end

    return result
end

function jarvis.queryCarrierInfo()
    if type(LoGetCarrierInfo) == "function" then
        local ok, info = pcall(LoGetCarrierInfo)
        if ok and info then
            return info
        end
    end

    return { available = false }
end

function jarvis.queueMessage(eventType, payload)
    table.insert(messageQueue, {
        type = eventType,
        payload = payload
    })
end

function jarvis.flushMessages()
    if not jarvis.connected or #messageQueue == 0 then return end

    for _, msg in ipairs(messageQueue) do
        jarvis.send(msg)
    end
    messageQueue = {}
end

function jarvis.processCommand(cmd)
    local response = {
        type = "response",
        id = cmd.id,
        success = false
    }

    if cmd.type == "device_action" then
        local deviceId = cmd.payload and cmd.payload.device
        local commandId = cmd.payload and cmd.payload.command
        local value = cmd.payload and cmd.payload.value or 1

        if not deviceId or not commandId then
            response.error = "Missing device_action payload"
        else
            local device = GetDevice(deviceId)
            if device then
                jarvis.queueAction(function()
                    local dev = GetDevice(deviceId)
                    if dev then
                        dev:performClickableAction(commandId, value)
                    end
                end, socket.gettime())
                response.success = true
                jarvisLog(log.INFO, string.format(
                    "Device action queued: device=%d cmd=%d value=%s",
                    deviceId,
                    commandId,
                    tostring(value)
                ))
            else
                response.error = "Device not found: " .. tostring(deviceId)
                jarvisLog(log.WARNING, response.error)
            end
        end

    elseif cmd.type == "query_state" then
        if not cmd.payload or not cmd.payload.query_type then
            response.error = "Missing query_type"
        else
            response.success = true
            response.data = {}

            if cmd.payload.query_type == "radio_state" then
                response.data = jarvis.queryRadioState()
            elseif cmd.payload.query_type == "carrier_info" then
                response.data = jarvis.queryCarrierInfo()
            else
                response.success = false
                response.error = "Unknown query_type: " .. tostring(cmd.payload.query_type)
            end
        end

    elseif cmd.type == "ping" then
        response.success = true
        response.data = { pong = true, time = socket.gettime() }

    elseif cmd.type == "jester_command" then
        local result = jarvis.executeJesterSequence(cmd.payload and cmd.payload.sequence)
        response.success = result.success
        response.error = result.error

    elseif cmd.type == "comm_send" then
        local result
        if cmd.payload and cmd.payload.key_sequence then
            result = jarvis.sendCommKeySequence(cmd.payload.key_sequence)
        elseif cmd.payload and cmd.payload.intent_id then
            result = jarvis.sendCommByIntent(cmd.payload.intent_id)
        else
            result = { success = false, error = "No key_sequence or intent_id provided" }
        end
        response.success = result.success
        response.error = result.error

    else
        response.error = "Unknown command type: " .. tostring(cmd.type)
        jarvisLog(log.WARNING, response.error)
    end

    jarvis.send(response)
end

function jarvis.processIncoming()
    if not jarvis.connected or not jarvis.client then
        return
    end

    local data, err, partial = jarvis.client:receive("*l")

    if data then
        local ok, cmd = pcall(jsonDecode, data)
        if ok and cmd then
            jarvis.processCommand(cmd)
        else
            jarvisLog(log.WARNING, "Failed to parse command: " .. tostring(cmd))
        end
    elseif err == "closed" then
        jarvisLog(log.WARNING, "Connection closed by Jarvis Core")
        jarvis.disconnect()
    elseif err == "timeout" then
        if partial and #partial > 0 then
            jarvis.buffer = jarvis.buffer .. partial
        end
    else
        jarvisLog(log.WARNING, "Receive error: " .. tostring(err))
        jarvis.disconnect()
    end
end

function jarvis.onFrame()
    local now = socket.gettime()

    if not jarvis.connected then
        if now - jarvis.last_reconnect > jarvis.reconnect_interval then
            jarvis.last_reconnect = now
            jarvis.connect()
        end
        return
    end

    jarvis.processIncoming()
    jarvis.processCommandQueue()
    jarvis.flushMessages()
end

function jarvis.onSimulationStop()
    if jarvis.connected then
        jarvis.send({
            type = "simulation_stop",
            payload = {}
        })
    end
    jarvis.disconnect()
end

function jarvis.onSimulationFrame()
    local ok, err = pcall(jarvis.onFrame)
    if not ok then
        jarvisLog(log.ERROR, "onFrame error: " .. tostring(err))
    end
end

local function appendExportHook(hookName, fn)
    local existing = _G[hookName]
    _G[hookName] = function(...)
        fn(...)
        if existing then
            return existing(...)
        end
    end
end

appendExportHook("LuaExportStart", function()
    jarvis.connect()
end)

appendExportHook("LuaExportAfterNextFrame", function()
    jarvis.onSimulationFrame()
end)

appendExportHook("LuaExportStop", function()
    jarvis.onSimulationStop()
end)

_G.JarvisExport = {
    onFrame = jarvis.onFrame,
    onSimulationFrame = jarvis.onSimulationFrame,
    onSimulationStop = jarvis.onSimulationStop,
    isConnected = function() return jarvis.connected end,
    send = jarvis.send,
    version = jarvis.version
}

jarvisLog(log.INFO, "Jarvis Export client v" .. jarvis.version .. " loaded")
