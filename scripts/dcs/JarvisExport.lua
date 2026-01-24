-- Jarvis DCS Integration Script
-- Install to: Saved Games\DCS\Scripts\Hooks\JarvisExport.lua
--
-- This script establishes a TCP connection to the Jarvis Core service
-- and enables bidirectional communication for:
-- - Cockpit device actions (Jester, switches, etc.)
-- - Jester AI RIO control via wheel menu
-- - Comm menu automation
-- - State queries (mission context, radio state)
-- - Event notifications (mission load, messages)
-- - Message interception (AI responses, ATC, AWACS, tanker, etc.)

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

-- Jarvis connection state
local jarvis = {
    host = "127.0.0.1",
    port = 44100,
    client = nil,
    buffer = "",
    connected = false,
    reconnect_interval = 5,
    last_reconnect = 0,
    version = "1.1.0"
}

-- Message interception queue
local messageQueue = {}

-- Jester AI RIO constants (Device 62)
local JESTER_DEVICE = 62
local JESTER_WHEEL_OPEN = 3550
local JESTER_WHEEL_CLOSE = 3725
local JESTER_OPTION_DELAY = 0.12  -- Delay between menu selections (seconds)

-- Logging helper
local function jarvisLog(level, message)
    if log and log.write then
        log.write("JARVIS", level, message)
    end
end

-- JSON encoding (handles both dkjson and JSON library styles)
local function jsonEncode(data)
    if not JSON then
        return nil, "No JSON library available"
    end
    if JSON.encode then
        -- dkjson style
        return JSON.encode(data)
    elseif JSON.stringify then
        -- Alternative style
        return JSON.stringify(data)
    end
    return nil, "Unknown JSON library"
end

-- JSON decoding
local function jsonDecode(str)
    if not JSON then
        return nil, "No JSON library available"
    end
    if JSON.decode then
        return JSON.decode(str)
    elseif JSON.parse then
        return JSON.parse(str)
    end
    return nil, "Unknown JSON library"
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
    jarvis.client:settimeout(0) -- Non-blocking
    
    local result, err = jarvis.client:connect(jarvis.host, jarvis.port)
    
    -- Non-blocking connect returns nil, "timeout" on success
    if result or err == "timeout" then
        -- Check if actually connected
        jarvis.client:settimeout(0.1)
        local _, _, connectErr = jarvis.client:receive(0)
        jarvis.client:settimeout(0)
        
        if connectErr == "timeout" or connectErr == nil then
            jarvis.connected = true
            jarvisLog(log.INFO, "Connected to Jarvis Core at " .. jarvis.host .. ":" .. jarvis.port)
            
            -- Send hello message
            jarvis.send({
                type = "hello",
                version = jarvis.version,
                source = "dcs"
            })
            
            return true
        end
    end
    
    jarvis.connected = false
    jarvis.client:close()
    jarvis.client = nil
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

function jarvis.executeJesterSequence(sequence)
    if not sequence or #sequence == 0 then
        return { success = false, error = "Empty sequence" }
    end
    
    local device = GetDevice(JESTER_DEVICE)
    if not device then
        return { success = false, error = "Jester device not available" }
    end
    
    device:performClickableAction(JESTER_WHEEL_OPEN, 1)
    
    for i, option in ipairs(sequence) do
        local selectCommand = JESTER_WHEEL_OPEN + option
        timer.scheduleFunction(function()
            local dev = GetDevice(JESTER_DEVICE)
            if dev then
                dev:performClickableAction(selectCommand, -1)
            end
            return nil
        end, nil, timer.getTime() + JESTER_OPTION_DELAY * i)
    end
    
    jarvisLog(log.INFO, "Jester sequence: [" .. table.concat(sequence, ", ") .. "]")
    return { success = true }
end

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
}

local COMM_KEY_DELAY = 0.15

function jarvis.sendCommKeySequence(sequence)
    if not sequence or #sequence == 0 then
        return { success = false, error = "Empty key sequence" }
    end
    
    for i, key in ipairs(sequence) do
        local keyCode = 0x70 + key - 1
        timer.scheduleFunction(function()
            Input.keyDown(keyCode)
            timer.scheduleFunction(function()
                Input.keyUp(keyCode)
                return nil
            end, nil, timer.getTime() + 0.05)
            return nil
        end, nil, timer.getTime() + COMM_KEY_DELAY * (i - 1))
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

function jarvis.queryServiceProviders()
    local result = {
        tankers = {},
        awacs = {},
        atc = {},
        fac = {}
    }
    
    local playerSide = coalition.side.BLUE
    local player = world.getPlayer()
    if player then
        playerSide = player:getCoalition()
    end
    
    local function safeGetProviders(serviceType)
        local ok, providers = pcall(coalition.getServiceProviders, playerSide, serviceType)
        if ok and providers then return providers end
        return {}
    end
    
    for _, provider in ipairs(safeGetProviders(coalition.service.TANKER)) do
        if provider.unit then
            table.insert(result.tankers, {
                callsign = provider.unit:getCallsign() or "Unknown",
                frequency_hz = provider.frequency or 0,
                modulation = provider.modulation == 0 and "AM" or "FM",
                unit_id = provider.unit:getID()
            })
        end
    end
    
    for _, provider in ipairs(safeGetProviders(coalition.service.AWACS)) do
        if provider.unit then
            table.insert(result.awacs, {
                callsign = provider.unit:getCallsign() or "Unknown",
                frequency_hz = provider.frequency or 0,
                modulation = provider.modulation == 0 and "AM" or "FM",
                unit_id = provider.unit:getID()
            })
        end
    end
    
    for _, provider in ipairs(safeGetProviders(coalition.service.ATC)) do
        if provider.unit then
            table.insert(result.atc, {
                callsign = provider.unit:getCallsign() or "Unknown",
                frequency_hz = provider.frequency or 0,
                modulation = provider.modulation == 0 and "AM" or "FM",
                unit_id = provider.unit:getID()
            })
        end
    end
    
    for _, provider in ipairs(safeGetProviders(coalition.service.FAC)) do
        if provider.unit then
            table.insert(result.fac, {
                callsign = provider.unit:getCallsign() or "Unknown",
                frequency_hz = provider.frequency or 0,
                modulation = provider.modulation == 0 and "AM" or "FM",
                unit_id = provider.unit:getID()
            })
        end
    end
    
    return result
end

function jarvis.queryCarrierInfo()
    local carriers = {}
    
    local playerSide = coalition.side.BLUE
    local player = world.getPlayer()
    if player then
        playerSide = player:getCoalition()
    end
    
    local ok, groups = pcall(coalition.getGroups, playerSide, Group.Category.SHIP)
    if not ok or not groups then
        return carriers
    end
    
    for _, group in pairs(groups) do
        local units = group:getUnits()
        if units then
            for _, unit in pairs(units) do
                local typeName = unit:getTypeName() or ""
                if typeName:find("CVN") or typeName:find("Stennis") or typeName:find("Forrestal") or typeName:find("Carrier") then
                    local pos = unit:getPosition()
                    local heading = 0
                    if pos and pos.x then
                        heading = math.deg(math.atan2(pos.x.z, pos.x.x))
                        if heading < 0 then heading = heading + 360 end
                    end
                    
                    table.insert(carriers, {
                        callsign = unit:getCallsign() or "Unknown",
                        unit_id = unit:getID(),
                        position = unit:getPoint(),
                        heading = heading,
                        type_name = typeName
                    })
                end
            end
        end
    end
    
    return carriers
end

function jarvis.queryRadioState()
    local player = world.getPlayer()
    if not player then
        return { error = "No player unit" }
    end
    
    local result = {}
    local ok, comm = pcall(player.getCommunicator, player)
    if ok and comm then
        local freqOk, freqs = pcall(comm.getFrequenciesModulations, comm)
        if freqOk and freqs then
            result.frequencies = freqs
        end
    end
    
    return result
end

function jarvis.queueMessage(text, sender, messageType, frequencyHz)
    if not text or text == "" then return end
    
    table.insert(messageQueue, {
        type = "message",
        payload = {
            text = text,
            sender = sender,
            timestamp = timer.getTime(),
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

local messageEventHandler = {
    onEvent = function(self, event)
        if event.id == world.event.S_EVENT_MESSAGE then
            local sender = nil
            if event.initiator then
                local ok, name = pcall(event.initiator.getName, event.initiator)
                if ok then sender = name end
            end
            jarvis.queueMessage(event.text, sender, "radio")
        end
    end
}

function jarvis.initMessageHooks()
    -- Note: world.addEventHandler is only available in simulation environment,
    -- not in hooks environment. Message interception requires Export.lua integration.
    if not world or not world.addEventHandler then
        jarvisLog(log.INFO, "Message hooks skipped (not in simulation environment)")
        return
    end
    
    local ok, err = pcall(world.addEventHandler, messageEventHandler)
    if ok then
        jarvisLog(log.INFO, "Message event handler registered")
    else
        jarvisLog(log.WARNING, "Failed to register message handler: " .. tostring(err))
    end
end

-- Process a command from Jarvis Core
function jarvis.processCommand(cmd)
    local response = { 
        id = cmd.id, 
        success = false 
    }
    
    if cmd.type == "device_action" then
        -- Execute cockpit device action
        local device = GetDevice(cmd.payload.device)
        if device then
            device:performClickableAction(cmd.payload.command, cmd.payload.value or 1)
            response.success = true
            jarvisLog(log.INFO, string.format(
                "Device action: device=%d cmd=%d value=%s",
                cmd.payload.device,
                cmd.payload.command,
                tostring(cmd.payload.value)
            ))
        else
            response.error = "Device not found: " .. tostring(cmd.payload.device)
            jarvisLog(log.WARNING, response.error)
        end
        
    elseif cmd.type == "query_state" then
        response.success = true
        response.data = {}
        
        if cmd.payload.query_type == "mission_info" then
            response.data = {
                mission_name = DCS.getMissionName(),
                theatre = DCS.getCurrentMission() and DCS.getCurrentMission().theatre or "unknown",
                time = timer.getTime()
            }
        elseif cmd.payload.query_type == "service_providers" then
            response.data = jarvis.queryServiceProviders()
        elseif cmd.payload.query_type == "carrier_info" then
            response.data = jarvis.queryCarrierInfo()
        elseif cmd.payload.query_type == "radio_state" then
            response.data = jarvis.queryRadioState()
        else
            response.success = false
            response.error = "Unknown query_type: " .. tostring(cmd.payload.query_type)
        end
        
    elseif cmd.type == "ping" then
        -- Health check
        response.success = true
        response.data = { pong = true, time = timer.getTime() }
        
    elseif cmd.type == "jester_command" then
        local result = jarvis.executeJesterSequence(cmd.payload.sequence)
        response.success = result.success
        response.error = result.error
        
    elseif cmd.type == "comm_send" then
        local result
        if cmd.payload.key_sequence then
            result = jarvis.sendCommKeySequence(cmd.payload.key_sequence)
        elseif cmd.payload.intent_id then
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

-- Send mission change event
function jarvis.onMissionLoadEnd()
    jarvis.initMessageHooks()
    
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

-- Register callbacks with DCS
DCS.setUserCallbacks(callbacks)

-- Initial connection attempt
jarvisLog(log.INFO, "Jarvis DCS Integration v" .. jarvis.version .. " loaded")
jarvis.connect()
