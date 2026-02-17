--[=[
    Jarvis Export - DCS Telemetry Export Script
    
    PURPOSE:
    Sends real-time flight telemetry from DCS World to the Jarvis Core via TCP.
    Uses wall-clock throttling (socket.gettime) for stable 10Hz regardless of FPS.
    Supports MP-aware capability gating for ownship-restricted APIs.
    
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
    
    TELEMETRY FIELDS (always sent):
    - indicated_airspeed_kt: IAS in knots (LoGetIndicatedAirSpeed() * 1.94384)
    - vertical_speed_fpm: Vertical speed in feet/min (LoGetVerticalVelocity() * 196.85)
    - mach_number: Mach number (LoGetMachNumber())
    - model_time_s: Mission time in seconds (LoGetModelTime())
    
    ENGINE FIELDS (ownship-gated, nil in restricted MP):
    - engine_rpm_pct_l/r: Engine RPM percentage (LoGetEngineInfo().RPM)
    - engine_tit_c_l/r: Turbine inlet temperature Celsius (LoGetEngineInfo().Temperature)
    - engine_ff_kgs_l/r: Fuel flow kg/s (LoGetEngineInfo().FuelConsumption)
    - fuel_internal_kg: Internal fuel kg (LoGetEngineInfo().fuel_internal)
    - fuel_external_kg: External fuel kg (LoGetEngineInfo().fuel_external)
    - afterburner_l/r: Afterburner state boolean (LoGetEngineInfo().Afterburner)
    
    ARMAMENT FIELDS (ownship-gated, nil in restricted MP):
    - weapon_stations: Array of {index, count, weapon_name} (LoGetPayloadInfo)
    - cannon_shells: Cannon shell count (LoGetPayloadInfo().Cannon.shells)
    - radar_alt_ft: Radar altimeter in feet (LoGetRadarAltimeter)
    
    ALWAYS-AVAILABLE FIELDS (no ownship gate):
    - altitude_ft_fallback: Barometric altitude in feet (LoGetAltitude, meters->ft)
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
    last_reconnect = 0
}

local SEND_INTERVAL_S = 0.1
local last_send_time = 0

local mp_caps = { ownship = nil }

local function checkCapabilities()
    if type(Export) == "table" and type(Export.LoIsOwnshipExportAllowed) == "function" then
        local ok, result = pcall(Export.LoIsOwnshipExportAllowed)
        if ok then
            mp_caps.ownship = result ~= false
        else
            mp_caps.ownship = true
        end
    else
        mp_caps.ownship = true
    end
end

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
    local ias_ms = LoGetIndicatedAirSpeed()
    local vs_ms = LoGetVerticalVelocity()
    local mach = LoGetMachNumber()
    local model_time = LoGetModelTime()

    local payload = {
        indicated_airspeed_kt = ias_ms and (ias_ms * 1.94384) or nil,
        vertical_speed_fpm = vs_ms and (vs_ms * 196.85) or nil,
        mach_number = mach,
        model_time_s = model_time
    }

    if mp_caps.ownship then
        local ok, engine = pcall(LoGetEngineInfo)
        if ok and engine then
            payload.engine_rpm_pct_l = engine.RPM and engine.RPM.left
            payload.engine_rpm_pct_r = engine.RPM and engine.RPM.right
            payload.engine_tit_c_l = engine.Temperature and engine.Temperature.left
            payload.engine_tit_c_r = engine.Temperature and engine.Temperature.right
            payload.engine_ff_kgs_l = engine.FuelConsumption and engine.FuelConsumption.left
            payload.engine_ff_kgs_r = engine.FuelConsumption and engine.FuelConsumption.right
            payload.fuel_internal_kg = engine.fuel_internal
            payload.fuel_external_kg = engine.fuel_external
            if engine.Afterburner then
                payload.afterburner_l = engine.Afterburner.left
                payload.afterburner_r = engine.Afterburner.right
            end
        end

        -- Kinematics group (ownship-gated)
        local ok, val
        ok, val = pcall(LoGetAccelerationUnits)
        if ok and val then
            payload.g_force = val.y
        end
        ok, val = pcall(LoGetSelfData)
        if ok and val then
            payload.heading_rad = val.Heading
            payload.aircraft_type = val.Name
        end
        ok, val = pcall(LoGetTrueAirSpeed)
        if ok then
            payload.true_airspeed_ms = val
        end
        ok, val = pcall(LoGetSlipBallPosition)
        if ok then
            payload.slip_ball = val
        end
        do -- LoGetADIPitchBankYaw returns (pitch, bank, yaw) as separate values
            local aok, pitch, bank = pcall(LoGetADIPitchBankYaw)
            if aok then
                payload.pitch_rad = pitch
                payload.bank_rad = bank
            end
        end

        -- Armament group (ownship-gated)
        local ok_payload, pinfo = pcall(LoGetPayloadInfo)
        if ok_payload and pinfo then
            local stations = {}
            if pinfo.Stations then
                for idx, station in pairs(pinfo.Stations) do
                    if station.count and station.count > 0 then
                        local ok_name, wname = pcall(LoGetNameByType,
                            station.weapon.level1, station.weapon.level2,
                            station.weapon.level3, station.weapon.level4)
                        stations[#stations + 1] = {
                            index = idx,
                            count = station.count,
                            weapon_name = ok_name and wname or nil
                        }
                    end
                end
            end
            payload.weapon_stations = stations
            if pinfo.Cannon then
                payload.cannon_shells = pinfo.Cannon.shells
            end
        end

        -- Radar altimeter (ownship-gated, returns direct feet)
        local ok_ra, ra = pcall(LoGetRadarAltimeter)
        if ok_ra and ra then
            payload.radar_alt_ft = ra
        end
    end

    -- Identity group (always-available, outside ownship gate)
    local ok, val
    ok, val = pcall(LoGetPilotName)
    if ok and val then
        payload.pilot_name = val
    end
    ok, val = pcall(LoGetMissionStartTime)
    if ok and val then
        payload.mission_start_s = val
    end

    -- Altitude fallback (ALWAYS-available, outside ownship gate)
    -- LoGetAltitude() returns meters; convert to feet for consistency
    do
        local ok_alt, alt = pcall(LoGetAltitude)
        if ok_alt and alt then
            payload.altitude_ft_fallback = alt * 3.28084
        end
    end

    return jarvis.send({ type = "telemetry", payload = payload })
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

    local now = socket.gettime()
    if now - last_send_time < SEND_INTERVAL_S then return end
    last_send_time = now

    if mp_caps.ownship == nil then checkCapabilities() end

    local ok, err = jarvis.sendTelemetry()
    if not ok then
        jarvisLog(log.WARNING, "Telemetry send failed: " .. tostring(err))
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
