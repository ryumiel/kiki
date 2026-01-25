-- Jarvis DCS Hook Script (GameGUI)
-- Install to: Saved Games\DCS\Scripts\Hooks\JarvisHook.lua
--
-- Responsibilities:
-- - Connect to Jarvis Core as source "dcs_hook"
-- - Send mission/GUI events (mission load, simulation stop, messages)
-- - Answer mission info queries
--
-- Note: Input/GetDevice logic must NOT run in GameGUI.

local socket = require("socket")

-- Try to load JSON library (DCS includes dkjson)
local JSON
do
    local ok, lib = pcall(require, "dkjson")
    if ok then
        JSON = lib
    else
        -- Fallback: try JSON library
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

local messageQueue = {}

-- Logging helper
local function jarvisLog(level, message)
    if log and log.write then
        log.write("JARVIS_HOOK", level, message)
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

-- Send a message to Jarvis Core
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

-- Connect to Jarvis Core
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
            source = "dcs_hook"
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

-- Disconnect from Jarvis Core
function jarvis.disconnect()
    if jarvis.client then
        jarvis.client:close()
        jarvis.client = nil
    end
    jarvis.connected = false
    jarvis.buffer = ""
end

function jarvis.queueMessage(text, sender, messageType, frequencyHz)
    if not text or text == "" then return end

    table.insert(messageQueue, {
        type = "message",
        payload = {
            text = text,
            sender = sender,
            timestamp = socket.gettime(),
            message_type = messageType or "radio",
            frequency_hz = frequencyHz
        }
    })
end

function jarvis.flushMessages()
    if not jarvis.connected or #messageQueue == 0 then return end

    for _, msg in ipairs(messageQueue) do
        jarvis.send(msg)
    end
    messageQueue = {}
end

-- Intent to World Message ID mapping
local INTENT_TO_WMSG = {
    ["COMMS.GROUND_POWER_ON"] = 4174,
    ["COMMS.TANKER_REQUEST_REFUEL"] = 4125,
    ["COMMS.TANKER_READY_PRECONTACT"] = 4127,
    ["COMMS.TANKER_REFUELING_COMPLETE"] = 4128,
    ["COMMS.AWACS_DECLARE"] = 4121,
    ["COMMS.AWACS_PICTURE"] = 4122,
    ["COMMS.ATC_INBOUND"] = 4105,
    ["COMMS.ATC_REQUEST_LANDING"] = 4107,
    ["COMMS.MARSHAL_CHECKIN"] = 4188,
    ["COMMS.BALL_CALL"] = 4198,
    ["COMMS.WINGMAN_ATTACK"] = 4003,
    ["COMMS.WINGMAN_COVER"] = 4020,
    ["COMMS.WINGMAN_REJOIN"] = 4039
}

-- Process a command from Jarvis Core
function jarvis.processCommand(cmd)
    local response = {
        type = "response",
        id = cmd.id,
        success = false
    }

    if cmd.type == "query_state" then
        if cmd.payload and cmd.payload.query_type == "mission_info" then
            response.success = true
            response.data = {
                mission_name = DCS.getMissionName(),
                theatre = DCS.getCurrentMission() and DCS.getCurrentMission().theatre or "unknown",
                time = socket.gettime()
            }
        else
            response.error = "Unsupported query_type: " .. tostring(cmd.payload and cmd.payload.query_type)
        end
    elseif cmd.type == "ping" then
        response.success = true
        response.data = { pong = true, time = socket.gettime() }
    elseif cmd.type == "comm_send" then
        if cmd.payload and cmd.payload.intent_id then
            local intent_id = cmd.payload.intent_id
            local wMsgId = INTENT_TO_WMSG[intent_id]
            if wMsgId then
                local pComm = DCS.getPlayerCommunicator()
                if pComm then
                    pComm:sendRawMessage(wMsgId, {})
                    response.success = true
                    response.data = { intent_id = intent_id, wMsgId = wMsgId }
                else
                    response.error = "Failed to get player communicator"
                end
            else
                response.error = "Unknown intent_id: " .. tostring(intent_id)
            end
        else
            response.error = "Missing intent_id in comm_send payload"
        end
    else
        response.error = "Unknown command type: " .. tostring(cmd.type)
        jarvisLog(log.WARNING, response.error)
    end

    jarvis.send(response)
end

-- Process incoming data from Jarvis Core
function jarvis.processIncoming()
    if not jarvis.connected or not jarvis.client then
        return
    end

    -- Try to receive data (non-blocking)
    local data, err, partial = jarvis.client:receive("*l")

    if data then
        -- Got a complete line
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
        -- No data available, this is normal for non-blocking
        if partial and #partial > 0 then
            jarvis.buffer = jarvis.buffer .. partial
        end
    else
        jarvisLog(log.WARNING, "Receive error: " .. tostring(err))
        jarvis.disconnect()
    end
end

-- Frame callback (runs every simulation frame)
function jarvis.onFrame()
    local now = socket.gettime()

    if not jarvis.connected then
        -- Try to reconnect periodically
        if now - jarvis.last_reconnect > jarvis.reconnect_interval then
            jarvis.last_reconnect = now
            jarvis.connect()
        end
        return
    end

    -- Process incoming commands
    jarvis.processIncoming()

    -- Flush queued messages to Core
    jarvis.flushMessages()
end

function jarvis.onMissionLoadEnd()
    if not jarvis.connected then
        return
    end

    local mission = DCS.getCurrentMission()
    jarvis.send({
        type = "mission_change",
        payload = {
            mission_name = DCS.getMissionName() or "unknown",
            theatre = mission and mission.theatre or "unknown"
        }
    })

    jarvisLog(log.INFO, "Mission loaded: " .. (DCS.getMissionName() or "unknown"))
end

-- Send simulation stop event
function jarvis.onSimulationStop()
    if not jarvis.connected then
        return
    end

    jarvis.send({
        type = "simulation_stop",
        payload = {}
    })
end

-- DCS callbacks registration
local callbacks = {}

callbacks.onSimulationFrame = function()
    local ok, err = pcall(jarvis.onFrame)
    if not ok then
        jarvisLog(log.ERROR, "onFrame error: " .. tostring(err))
    end
end

callbacks.onMissionLoadEnd = function()
    local ok, err = pcall(jarvis.onMissionLoadEnd)
    if not ok then
        jarvisLog(log.ERROR, "onMissionLoadEnd error: " .. tostring(err))
    end
end

callbacks.onSimulationStop = function()
    local ok, err = pcall(jarvis.onSimulationStop)
    if not ok then
        jarvisLog(log.ERROR, "onSimulationStop error: " .. tostring(err))
    end
end

DCS.setUserCallbacks(callbacks)

_G.JarvisBridge = {
    queueMessage = jarvis.queueMessage,
    isConnected = function() return jarvis.connected end,
    send = jarvis.send,
    version = jarvis.version
}

jarvisLog(log.INFO, "Jarvis DCS Hook v" .. jarvis.version .. " loaded")
jarvis.connect()
