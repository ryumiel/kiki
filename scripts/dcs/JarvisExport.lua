--[[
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
    - Connects to 127.0.0.1:44100 (Jarvis Core DCS Lua adapter)
    - Sends hello handshake on connect: {"type":"hello","version":"1.0.0","source":"dcs_export"}
    - Sends telemetry every ~100ms (10Hz): {"type":"telemetry","payload":{...}}
    - Reconnects automatically every 5 seconds if connection fails
    
    TELEMETRY FIELDS:
    - indicated_airspeed_kt: IAS in knots (LoGetIndicatedAirSpeed() * 1.94384)
    - vertical_speed_fpm: Vertical speed in feet/min (LoGetVerticalVelocity() * 196.85)
    - mach_number: Mach number (LoGetMachNumber())
    - model_time_s: Mission time in seconds (LoGetModelTime())
]]

local socket = require("socket")

local jarvis = {
    host = "127.0.0.1",
    port = 44100,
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

        -- Send hello handshake
        jarvis.send({
            type = "hello",
            version = "1.0.0",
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

    jarvis.send(telemetry)
end

function LuaExportAfterNextFrame()
    -- Reconnect logic
    if not jarvis.connected then
        local now = socket.gettime()
        if now - jarvis.last_reconnect >= jarvis.reconnect_interval then
            jarvis.last_reconnect = now
            jarvis.connect()
        end
        return
    end

    -- Throttle telemetry to 10Hz (every 6 frames at 60fps)
    jarvis.frame_counter = jarvis.frame_counter + 1
    if jarvis.frame_counter >= jarvis.telemetry_interval then
        jarvis.frame_counter = 0
        jarvis.sendTelemetry()
    end
end

function LuaExportStop()
    jarvis.disconnect()
end

-- Initial connection attempt
jarvis.connect()
