-- Jarvis Export Module
-- Install: Copy Jarvis folder to Scripts/Jarvis/
-- Add to Export.lua: dofile(lfs.writedir()..[[Scripts\Jarvis\Jarvis.lua]])

log.write("JARVIS_EXPORT", log.INFO, "Script loading...")

local status, err = pcall(function()
local socket = require("socket")

-- Inlined JSON library (rxi/json.lua style)
local JSON = (function()
    local json = { _version = "0.1.2" }

    local encode

    local escape_char_map = {
        ["\\"] = "\\\\",
        ["\""] = "\\\"",
        ["\b"] = "\\b",
        ["\f"] = "\\f",
        ["\n"] = "\\n",
        ["\r"] = "\\r",
        ["\t"] = "\\t"
    }

    local escape_char_map_inv = { ["/"] = "/" }
    for k, v in pairs(escape_char_map) do
        escape_char_map_inv[v] = k
    end

    local function escape_char(c)
        return escape_char_map[c] or string.format("\\u%04x", c:byte())
    end

    local function encode_nil()
        return "null"
    end

    local function encode_table(val, stack)
        local res = {}
        stack = stack or {}

        if stack[val] then
            error("circular reference")
        end

        stack[val] = true

        if rawget(val, 1) ~= nil or next(val) == nil then
            local n = 0
            for _, v in ipairs(val) do
                n = n + 1
                res[n] = encode(v, stack)
            end
            stack[val] = nil
            return "[" .. table.concat(res, ",") .. "]"
        end

        for k, v in pairs(val) do
            if type(k) ~= "string" then
                error("invalid table: mixed or invalid key types")
            end
            res[#res + 1] = encode(k, stack) .. ":" .. encode(v, stack)
        end

        stack[val] = nil
        return "{" .. table.concat(res, ",") .. "}"
    end

    local function encode_string(val)
        return "\"" .. val:gsub("[%z\1-\31\\\"]", escape_char) .. "\""
    end

    local function encode_number(val)
        if val ~= val or val <= -math.huge or val >= math.huge then
            error("unexpected number value")
        end
        return string.format("%.14g", val)
    end

    local type_func_map = {
        ["nil"] = encode_nil,
        ["table"] = encode_table,
        ["string"] = encode_string,
        ["number"] = encode_number,
        ["boolean"] = tostring
    }

    encode = function(val, stack)
        local t = type(val)
        local f = type_func_map[t]
        if f then
            return f(val, stack)
        end
        error("unexpected type: " .. t)
    end

    local function next_char(str, idx, set, negate)
        for i = idx, #str do
            if set[str:sub(i, i)] ~= negate then
                return i
            end
        end
        return #str + 1
    end

    local function decode_error(str, idx, msg)
        error(string.format("%s at position %d", msg, idx))
    end

    local function codepoint_to_utf8(n)
        if n <= 0x7f then
            return string.char(n)
        elseif n <= 0x7ff then
            return string.char(0xc0 + math.floor(n / 0x40), 0x80 + (n % 0x40))
        elseif n <= 0xffff then
            return string.char(
                0xe0 + math.floor(n / 0x1000),
                0x80 + (math.floor(n / 0x40) % 0x40),
                0x80 + (n % 0x40)
            )
        elseif n <= 0x10ffff then
            return string.char(
                0xf0 + math.floor(n / 0x40000),
                0x80 + (math.floor(n / 0x1000) % 0x40),
                0x80 + (math.floor(n / 0x40) % 0x40),
                0x80 + (n % 0x40)
            )
        end
        error(string.format("invalid unicode codepoint '%x'", n))
    end

    local function parse_unicode_escape(s)
        local n1 = tonumber(s:sub(1, 4), 16)
        local n2 = tonumber(s:sub(7, 10), 16)
        if n2 then
            return codepoint_to_utf8((n1 - 0xd800) * 0x400 + (n2 - 0xdc00) + 0x10000)
        end
        return codepoint_to_utf8(n1)
    end

    local function parse_string(str, i)
        local res = ""
        local j = i + 1
        while j <= #str do
            local c = str:sub(j, j)
            if c == "\"" then
                return res, j + 1
            elseif c == "\\" then
                local nxt = str:sub(j + 1, j + 1)
                if nxt == "u" then
                    local hex = str:sub(j + 2, j + 5)
                    local esc = "\\u" .. hex
                    if hex:match("%x%x%x%x") then
                        if str:sub(j + 6, j + 7) == "\\u" then
                            esc = esc .. str:sub(j + 6, j + 11)
                            if esc:match("^\\u%d%x%x%x\\u%d%x%x%x$") then
                                res = res .. parse_unicode_escape(esc)
                                j = j + 12
                            else
                                decode_error(str, j, "invalid unicode escape")
                            end
                        else
                            res = res .. parse_unicode_escape(esc)
                            j = j + 6
                        end
                    else
                        decode_error(str, j, "invalid unicode escape")
                    end
                else
                    if escape_char_map_inv["\\" .. nxt] then
                        res = res .. escape_char_map_inv["\\" .. nxt]
                        j = j + 2
                    else
                        decode_error(str, j, "invalid escape char '" .. nxt .. "'")
                    end
                end
            else
                res = res .. c
                j = j + 1
            end
        end
        decode_error(str, i, "expected closing quote")
    end

    local function parse_number(str, i)
        local x = next_char(str, i, { [" "] = true, ["\t"] = true, ["\r"] = true, ["\n"] = true, [","] = true, ["]"] = true, ["}"] = true }, true)
        local s = str:sub(i, x - 1)
        local n = tonumber(s)
        if not n then
            decode_error(str, i, "invalid number '" .. s .. "'")
        end
        return n, x
    end

    local function parse_literal(str, i)
        if str:sub(i, i + 3) == "null" then
            return nil, i + 4
        elseif str:sub(i, i + 3) == "true" then
            return true, i + 4
        elseif str:sub(i, i + 4) == "false" then
            return false, i + 5
        end
        decode_error(str, i, "invalid literal")
    end

    local function parse_array(str, i)
        local res = {}
        local j = i + 1
        while j <= #str do
            j = next_char(str, j, { [" "] = true, ["\t"] = true, ["\r"] = true, ["\n"] = true }, true)
            if str:sub(j, j) == "]" then
                return res, j + 1
            end
            local val
            val, j = json.decode(str, j)
            res[#res + 1] = val
            j = next_char(str, j, { [" "] = true, ["\t"] = true, ["\r"] = true, ["\n"] = true }, true)
            local c = str:sub(j, j)
            if c == "]" then
                return res, j + 1
            elseif c ~= "," then
                decode_error(str, j, "expected ']' or ','")
            end
            j = j + 1
        end
        decode_error(str, i, "expected closing bracket")
    end

    local function parse_object(str, i)
        local res = {}
        local j = i + 1
        while j <= #str do
            j = next_char(str, j, { [" "] = true, ["\t"] = true, ["\r"] = true, ["\n"] = true }, true)
            if str:sub(j, j) == "}" then
                return res, j + 1
            end
            if str:sub(j, j) ~= "\"" then
                decode_error(str, j, "expected string key")
            end
            local key
            key, j = parse_string(str, j)
            j = next_char(str, j, { [" "] = true, ["\t"] = true, ["\r"] = true, ["\n"] = true }, true)
            if str:sub(j, j) ~= ":" then
                decode_error(str, j, "expected ':'")
            end
            j = next_char(str, j + 1, { [" "] = true, ["\t"] = true, ["\r"] = true, ["\n"] = true }, true)
            local val
            val, j = json.decode(str, j)
            res[key] = val
            j = next_char(str, j, { [" "] = true, ["\t"] = true, ["\r"] = true, ["\n"] = true }, true)
            local c = str:sub(j, j)
            if c == "}" then
                return res, j + 1
            elseif c ~= "," then
                decode_error(str, j, "expected '}' or ','")
            end
            j = j + 1
        end
        decode_error(str, i, "expected closing brace")
    end

    function json.encode(val)
        return encode(val)
    end

    function json.decode(str, idx)
        idx = idx or 1
        idx = next_char(str, idx, { [" "] = true, ["\t"] = true, ["\r"] = true, ["\n"] = true }, true)
        local c = str:sub(idx, idx)
        if c == "{" then
            return parse_object(str, idx)
        elseif c == "[" then
            return parse_array(str, idx)
        elseif c == "\"" then
            return parse_string(str, idx)
        elseif c == "-" or c:match("%d") then
            return parse_number(str, idx)
        else
            return parse_literal(str, idx)
        end
    end

    return json
end)()

if log and log.write then
    log.write("JARVIS_EXPORT", log.INFO, "JSON library inlined successfully")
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
        log.write("JARVIS_EXPORT", level, message)
    end
end

local function jsonEncode(data)
    local ok, result = pcall(function()
        return JSON.encode(data)
    end)
    if ok and result then
        return result
    end
    return nil, "JSON encode failed"
end

local function jsonDecode(str)
    local ok, result = pcall(function()
        return JSON.decode(str)
    end)
    if ok and result then
        return result
    end
    return nil, "JSON decode failed"
end

function jarvis.queueCommand(commandId, value, executeTime)
    local resolvedValue = value
    if resolvedValue == nil then
        resolvedValue = 1
    end
    table.insert(commandQueue, {
        commandId = commandId,
        value = resolvedValue,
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
            if item.commandId then
                LoSetCommand(item.commandId, item.value)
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

local COMM_COMMAND_IDS = {
    MENU = 179,
    F1 = 176,
    F2 = 177,
    F3 = 178,
    F4 = 179,
    F5 = 180,
    F6 = 181,
    F7 = 182,
    F8 = 183,
    F9 = 184,
    F10 = 185,
    F11 = 186,
    F12 = 187
}

local COMM_MAPPINGS = {
    ["COMMS.TANKER_REQUEST_REFUEL"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F8, COMM_COMMAND_IDS.F1, COMM_COMMAND_IDS.F1},
    ["COMMS.TANKER_READY_PRECONTACT"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F8, COMM_COMMAND_IDS.F1, COMM_COMMAND_IDS.F2},
    ["COMMS.TANKER_REFUELING_COMPLETE"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F8, COMM_COMMAND_IDS.F1, COMM_COMMAND_IDS.F4},
    ["COMMS.AWACS_DECLARE"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F8, COMM_COMMAND_IDS.F2, COMM_COMMAND_IDS.F1},
    ["COMMS.AWACS_PICTURE"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F8, COMM_COMMAND_IDS.F2, COMM_COMMAND_IDS.F2},
    ["COMMS.ATC_INBOUND"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F8, COMM_COMMAND_IDS.F3, COMM_COMMAND_IDS.F1},
    ["COMMS.ATC_REQUEST_LANDING"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F8, COMM_COMMAND_IDS.F3, COMM_COMMAND_IDS.F2},
    ["COMMS.MARSHAL_CHECKIN"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F8, COMM_COMMAND_IDS.F4, COMM_COMMAND_IDS.F1},
    ["COMMS.BALL_CALL"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F8, COMM_COMMAND_IDS.F4, COMM_COMMAND_IDS.F4},
    ["COMMS.WINGMAN_ATTACK"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F1, COMM_COMMAND_IDS.F1},
    ["COMMS.WINGMAN_COVER"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F1, COMM_COMMAND_IDS.F2},
    ["COMMS.WINGMAN_REJOIN"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F1, COMM_COMMAND_IDS.F3},
    ["COMMS.GROUND_POWER_ON"] = {COMM_COMMAND_IDS.MENU, COMM_COMMAND_IDS.F8, COMM_COMMAND_IDS.F2, COMM_COMMAND_IDS.F1}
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
        return { success = false, error = "Empty command sequence" }
    end

    local now = socket.gettime()
    for i, commandId in ipairs(sequence) do
        local pressTime = now + COMM_KEY_DELAY * (i - 1)
        jarvis.queueCommand(commandId, 1, pressTime)
    end

    jarvisLog(log.INFO, "Comm command sequence: [" .. table.concat(sequence, ", ") .. "]")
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
end)

if not status then
    log.write("JARVIS_EXPORT", log.ERROR, "CRITICAL ERROR: " .. tostring(err))
end
