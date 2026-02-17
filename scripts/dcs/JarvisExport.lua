--[=[
    Jarvis Export - Minimal DCS Telemetry Export Script
    
    PURPOSE:
    Sends real-time flight telemetry (IAS, vertical speed, Mach, model time) from DCS World
    to the Jarvis Core via TCP. Replaces unreliable DCS-BIOS needle-position calibration
    with direct DCS Lua API calls.
    
    INSTALLATION:
    1. Copy this file to: <DCS Saved Games>\Scripts\JarvisExport.lua
    2. Add to your Scripts/Export.lua:
    
       local lfs = require('lfs')
       dofile(lfs.writedir() .. [[Scripts\JarvisExport.lua]])
    
    PROTOCOL:
    - Listens on :44100 (Jarvis Core DCS Lua adapter connects to this server)
    - Accepts connection from 127.0.0.1:44100 (Jarvis Core DCS Lua adapter)
    - Sends hello handshake on accept: {"type":"hello","version":"1.0.0","source":"dcs_export"}
    - Sends telemetry every ~100ms (10Hz): {"type":"telemetry","payload":{...}}
    
    TELEMETRY FIELDS:
    - indicated_airspeed_kt: IAS in knots (LoGetIndicatedAirSpeed() * 1.94384)
    - vertical_speed_fpm: Vertical speed in feet/min (LoGetVerticalVelocity() * 196.85)
    - mach_number: Mach number (LoGetMachNumber())
    - model_time_s: Mission time in seconds (LoGetModelTime())
]=]

local socket = require("socket")

-- Inlined JSON library (rxi/json.lua style - encode only)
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

    function json.encode(val)
        return encode(val)
    end

    return json
end)()

local jarvis = {
    host = "127.0.0.1",
    port = 44100,
    server = nil,
    client = nil,
    connected = false,
    reconnect_interval = 5,
    last_reconnect = 0,
    frame_counter = 0,
    telemetry_interval = 6  -- Send every 6 frames (~100ms at 60fps = 10Hz)
}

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
        jarvis.client:close()
        jarvis.client = nil
        jarvis.connected = false
        return false, sendErr
    end

    return true
end

function jarvis.startServer()
    jarvis.server = socket.tcp()

    local ok, err = jarvis.server:bind("*", jarvis.port)
    if not ok then
        jarvisLog(log.ERROR, "Failed to bind port " .. jarvis.port .. ": " .. tostring(err))
        jarvis.server:close()
        jarvis.server = nil
        return false
    end

    ok, err = jarvis.server:listen(1)
    if not ok then
        jarvisLog(log.ERROR, "Failed to listen on port " .. jarvis.port .. ": " .. tostring(err))
        jarvis.server:close()
        jarvis.server = nil
        return false
    end

    jarvis.server:settimeout(0)
    jarvisLog(log.INFO, "JarvisExport TCP server listening on port " .. jarvis.port)
    return true
end

function jarvis.disconnect()
    if jarvis.client then
        jarvis.client:close()
        jarvis.client = nil
    end
    jarvis.connected = false
    jarvisLog(log.INFO, "Disconnected from Jarvis Core")
end

function jarvis.sendTelemetry()
    -- Get raw DCS API values
    local ias_ms = LoGetIndicatedAirSpeed()
    local vs_ms = LoGetVerticalVelocity()
    local mach = LoGetMachNumber()
    local model_time = LoGetModelTime()

    -- Convert units: m/s to kt (x1.94384), m/s to fpm (x196.85)
    local telemetry = {
        type = "telemetry",
        payload = {
            indicated_airspeed_kt = ias_ms and (ias_ms * 1.94384) or nil,
            vertical_speed_fpm = vs_ms and (vs_ms * 196.85) or nil,
            mach_number = mach,
            model_time_s = model_time
        }
    }

    return jarvis.send(telemetry)
end

function LuaExportAfterNextFrame()
    -- Always try accept — handles initial connect AND reconnect after Core restart
    if jarvis.server then
        local newclient = jarvis.server:accept()
        if newclient then
            -- Close any old client
            if jarvis.client then
                jarvis.client:close()
            end
            jarvis.client = newclient
            jarvis.client:settimeout(0)
            jarvis.connected = true
            jarvisLog(log.INFO, "Client connected to JarvisExport server")

            -- Send hello handshake
            jarvis.send({
                type = "hello",
                version = "1.0.0",
                source = "dcs_export"
            })
        end
    end

    if not jarvis.connected then return end

    -- Throttle telemetry to 10Hz (every 6 frames at 60fps)
    jarvis.frame_counter = jarvis.frame_counter + 1
    if jarvis.frame_counter >= jarvis.telemetry_interval then
        jarvis.frame_counter = 0
        local ok, err = jarvis.sendTelemetry()
        if not ok then
            jarvisLog(log.WARNING, "Telemetry send failed: " .. tostring(err))
        end
    end
end

function LuaExportStop()
    if jarvis.client then
        jarvis.client:close()
        jarvis.client = nil
    end
    if jarvis.server then
        jarvis.server:close()
        jarvis.server = nil
    end
    jarvis.connected = false
    jarvisLog(log.INFO, "JarvisExport stopped")
end

-- Start server on load
jarvis.startServer()
