--[=[
    Kiki Export - DCS Telemetry Export Script

    PURPOSE:
    Sends real-time flight telemetry from DCS World to the Kiki Core via TCP.
    Uses wall-clock throttling (socket.gettime) for stable 10Hz regardless of FPS.
    Supports MP-aware capability gating for ownship-restricted APIs.
    
    INSTALLATION:
    1. Copy this file to: <DCS Saved Games>\Scripts\KikiExport.lua
    2. Add to your Scripts/Export.lua:

       local lfs = require('lfs')
       dofile(lfs.writedir() .. [[Scripts\KikiExport.lua]])

    PROTOCOL:
    - Listens on 127.0.0.1:44100 (Kiki Core DCS Lua adapter connects to this server)
    - Role-tagged Core/panel PeerHello receives the observed session welcome.
    - Legacy greeting/telemetry remains unassociated compatibility traffic.
    - Core telemetry every ~100ms (10Hz): {"type":"telemetry","payload":{...}}
    - Frames <=65536 bytes including newline; unsent queue <=256 KiB per peer.
    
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

-- Diagnostic observations only: no mission/player identity is inferred here.
local traceState = KikiExportTraceState or { sequence = 0, load = 0 }
KikiExportTraceState = traceState
traceState.load = traceState.load + 1
local traceLoad = traceState.load
local traceEnabled = false
pcall(function()
    local marker = io.open(lfs.writedir() .. 'Scripts/KikiProducerTrace.enabled', 'r')
    if marker then marker:close(); traceEnabled = true end
end)
local function producerTrace(event)
    if not traceEnabled or traceState.sequence >= 2000 then return end
    traceState.sequence = traceState.sequence + 1
    pcall(function()
        if traceState.sequence == 2000 then event = 'trace_limit_reached' end
        log.write('KIKI_PRODUCER_TRACE', log.INFO,
            'export seq=' .. traceState.sequence .. ' load=' .. traceLoad .. ' event=' .. event
            .. ' model_time=' .. tostring(LoGetModelTime and LoGetModelTime() or 'unknown'))
    end)
end

local seatObserved, lastSeat, lastSeatStatus = false, nil, nil
local observedBindingChange
local function tracePlayerSeat()
    local seat, status
    local getSeat = LoGetPlayerSeat
    if not getSeat and type(Export) == 'table' then getSeat = Export.LoGetPlayerSeat end
    local permission = LoIsOwnshipExportAllowed
    if not permission and type(Export) == 'table' then permission = Export.LoIsOwnshipExportAllowed end
    if type(getSeat) ~= 'function' then status = 'unsupported'
    elseif type(permission) ~= 'function' then status = 'permission_unknown'
    else
        local ok, allowed = pcall(permission)
        if not ok or allowed ~= true then status = 'restricted'
        else
            local got, value = pcall(getSeat)
            if got and type(value) == 'number' and value >= 0 and value <= 9007199254740991 and value % 1 == 0 then
                seat, status = value, 'available'
            else status = 'unavailable' end
        end
    end
    if not seatObserved or seat ~= lastSeat or status ~= lastSeatStatus then
        seatObserved, lastSeat, lastSeatStatus = true, seat, status
        if observedBindingChange then observedBindingChange() end
        producerTrace('seat_observed seat_index=' .. tostring(seat or 'unknown')
            .. ' source=LoGetPlayerSeat status=' .. status)
    end
end

-- DCS already provides the JSON codec used by the panel. This small wire
-- adapter only preserves explicit null fields and exact safe-integer counters.
local gotJSON, DcsJSON = pcall(require, 'JSON')
-- DCS-BIOS can populate package.loaded.JSON with its module namespace rather
-- than the codec it returns. A successful require alone does not establish it.
if not gotJSON or type(DcsJSON) ~= 'table'
    or type(DcsJSON.encode) ~= 'function' or type(DcsJSON.decode) ~= 'function' then
    DcsJSON = assert(loadfile(lfs.currentdir() .. '/Scripts/JSON.lua'))()
end
local JSON = {null = {}}
function JSON.encode(value)
    if value == JSON.null then return 'null' end
    if type(value) == 'number' and value % 1 == 0 then return string.format('%.0f', value) end
    if type(value) ~= 'table' then return DcsJSON:encode(value) end
    local rows = {}
    if rawget(value, 1) ~= nil or next(value) == nil then
        for _, item in ipairs(value) do rows[#rows + 1] = JSON.encode(item) end
        return '[' .. table.concat(rows, ',') .. ']'
    end
    for key, item in pairs(value) do
        rows[#rows + 1] = DcsJSON:encode(key) .. ':' .. JSON.encode(item)
    end
    return '{' .. table.concat(rows, ',') .. '}'
end

local kiki = {
    host = "127.0.0.1",
    port = 44100,
    server = nil,
    client = nil,
    connected = false,
    active = false,
    reconnect_interval = 5,
    last_reconnect = 0
}

-- IDs describe Kiki's observed lifecycle, not opaque native work-item origin.
-- Existing Core UUIDs seed a surviving owner; simple local ordinals distinguish
-- sessions/registrations. Panel reconnect needs no persistent counter custody.
local MAX_FRAME, MAX_QUEUE, MAX_PEERS = 65536, 262144, 66
local peers, lifecycleSequence, peerOrdinal = {}, 0, 0
local session = { starts = 0, ordinal = 0, control = 0, registrations = {} }
local function nextOrdinal()
    if session.ordinal >= 9007199254740991 then
        session.exhausted = true
        return nil
    end
    session.ordinal = session.ordinal + 1
    return string.format('%.0f', session.ordinal)
end
local function sessionId(domain)
    local ordinal = nextOrdinal()
    if not ordinal or not session.namespace then return nil end
    return session.namespace .. ':' .. domain .. ':' .. ordinal
end
local function nullable(value) return value or JSON.null end

local function utf8Valid(s)
    local i = 1
    while i <= #s do
        local a, b, c, d = s:byte(i, i + 3)
        local function continuation(v) return v and v >= 128 and v <= 191 end
        if a < 128 then i = i + 1
        elseif a >= 194 and a <= 223 and continuation(b) then i = i + 2
        elseif a >= 224 and a <= 239 and continuation(b) and continuation(c)
            and (a ~= 224 or b >= 160) and (a ~= 237 or b < 160) then i = i + 3
        elseif a >= 240 and a <= 244 and continuation(b) and continuation(c) and continuation(d)
            and (a ~= 240 or b >= 144) and (a ~= 244 or b < 144) then i = i + 4
        else return false end
    end
    return true
end

-- Only PeerHello is accepted on the owner input. Parse its flat scalar object
-- strictly, preserving required nulls and rejecting duplicate/unknown fields.
-- No general decoder, recursive input or model-controlled code is evaluated.
-- The existing DCS codec owns JSON syntax, numbers and string/unicode escapes.
-- Check only framing details it does not expose: full-object consumption, depth,
-- control bytes and duplicate top-level wire fields (including explicit nulls).
local function decodeObject(text)
    assert(utf8Valid(text) and text:match('^[ \t\r\n]*{'), 'invalid JSON object')
    local depth, quoted, escaped, first, complete, lowAt = 0, false, false, nil, false, nil
    local fields = {}
    local allowed = {protocol = true, role = true, challenge = true, producer_id = true, stream_id = true,
        epoch = true, sequence = true, player_epoch = true, frame_id = true, kind = true,
        payload = true, registration_id = true, game_time = true, type = true, id = true}
    for index = 1, #text do
        local c = text:sub(index, index)
        if quoted then
            assert(c:byte() >= 32, 'control in string')
            if escaped then escaped = false
            elseif c == '\\' then
                if text:sub(index + 1, index + 1) == 'u' then
                    local code = tonumber(text:sub(index + 2, index + 5), 16)
                    if code and code >= 55296 and code <= 56319 then
                        assert(text:sub(index + 6, index + 7) == '\\u', 'unpaired surrogate')
                        local low = tonumber(text:sub(index + 8, index + 11), 16)
                        assert(low and low >= 56320 and low <= 57343, 'unpaired surrogate'); lowAt = index + 6
                    elseif code and code >= 56320 and code <= 57343 then
                        assert(lowAt == index, 'unpaired surrogate'); lowAt = nil
                    end
                end
                escaped = true
            elseif c == '"' then
                quoted = false
                if depth == 1 then
                    local shape = text:sub(index + 1):match('^[ \t\r\n]*:[ \t\r\n]*(.)')
                    if shape then
                        local key = DcsJSON:decode(text:sub(first, index))
                        assert(allowed[key] and not fields[key], 'unknown/duplicate field')
                        fields[key] = shape
                    end
                end
            end
        else
            assert(c:byte() >= 32 or c == '\t' or c == '\r' or c == '\n', 'invalid whitespace')
            if c == '"' then quoted, first = true, index
            elseif c == '{' or c == '[' then depth = depth + 1; assert(depth <= 128, 'JSON nesting')
            elseif c == '}' or c == ']' then
                depth = depth - 1
                if depth == 0 then
                    assert(text:sub(index + 1):match('^[ \t\r\n]*$'), 'trailing JSON data')
                    complete = true; break
                end
            end
        end
    end
    assert(complete and not quoted, 'incomplete JSON')
    local value = DcsJSON:decode(text)
    assert(type(value) == 'table', 'invalid JSON object')
    for key in pairs(fields) do if value[key] == nil then value[key] = JSON.null end end
    return value, fields
end

local function parseFrame(text)
    local value, shapes = decodeObject(text)
    local function id(v) return type(v) == 'string' and #v > 0 and #v <= 128 and utf8Valid(v) end
    local required
    if value.type ~= nil and value.protocol == nil then
        local commands = {ping = true, device_action = true, query_state = true, jester_command = true, comm_send = true}
        assert(commands[value.type] and id(value.id), 'invalid compatibility command')
        required = {type = true, id = true}
        if value.type ~= 'ping' then
            assert(shapes.payload == '{', 'invalid command payload'); required.payload = true
        end
    elseif value.role ~= nil then
        required = {protocol = true, role = true, challenge = true, producer_id = true, stream_id = true}
        assert(value.protocol == 1 and id(value.challenge), 'invalid hello')
        assert((value.role == 'core' and value.producer_id == JSON.null and value.stream_id == JSON.null)
            or (value.role == 'radio_panel' and id(value.producer_id) and id(value.stream_id)), 'invalid role identity')
    else
        required = {protocol = true, producer_id = true, stream_id = true, epoch = true, sequence = true,
            player_epoch = true, frame_id = true, kind = true, payload = true, registration_id = true}
        if value.game_time ~= nil then
            required.game_time = true
            local clock = value.game_time
            local function seconds(v) return type(v) == 'number' and v >= 0 and v < math.huge end
            assert(shapes.game_time == '{' and seconds(clock.elapsed_s), 'invalid game time')
            for key, v in pairs(clock) do
                assert((key == 'elapsed_s' or key == 'mission_start_s') and seconds(v), 'invalid game time')
            end
        end
        assert(value.protocol == 1 and id(value.producer_id) and id(value.stream_id)
            and id(value.epoch) and id(value.registration_id), 'invalid capture identity')
        assert(type(value.sequence) == 'number' and value.sequence >= 0
            and value.sequence <= 9007199254740991 and value.sequence % 1 == 0, 'invalid sequence')
        assert(shapes.payload == '{' and type(value.payload) == 'table', 'invalid payload object')
        assert(value.player_epoch == JSON.null or id(value.player_epoch), 'invalid player epoch')
        assert((value.kind == 'state' and id(value.frame_id))
            or (value.kind == 'radio' and value.frame_id == JSON.null)
            or (value.kind == 'references' and value.frame_id == JSON.null), 'invalid frame')
    end
    for key in pairs(required) do assert(value[key] ~= nil, 'missing field') end
    for key in pairs(value) do assert(required[key], 'unexpected field') end
    return value
end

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

local function kikiLog(level, message)
    if log and log.write then
        log.write("KIKI_EXPORT", level, message)
    end
end

local function errorMessage(err)
    return tostring(type(err) == 'table' and err[1] or err)
end

local function closeSocket(sock, name)
    if not sock then return end
    local ok, result, err = pcall(function() return sock:close() end)
    if not ok or not result then
        kikiLog(log.ERROR, name .. ' close failed: ' .. errorMessage(ok and err or result))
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

function kiki.send(msg)
    if not kiki.connected or not kiki.client then
        return false, "Not connected"
    end

    local json, err = jsonEncode(msg)
    if not json then
        kikiLog(log.WARNING, "JSON encode failed: " .. tostring(err))
        return false, err
    end

    return kiki.enqueue(kiki.corePeer, json .. "\n")
end

local revokeRegistration
local function peerTrace(peer, event, reason, wireBytes, cid)
    local producer = peer.producer
    if producer ~= 'kiki_panel_state' and producer ~= 'kiki_panel_radio' then
        producer = peer.role == 'core' and 'core' or 'unknown'
    end
    producerTrace(event .. ' producer=' .. producer .. ' connection=' .. (peer.traceId or 0)
        .. ' registration=' .. (peer.registration and peer.registration.registration_id or 'none')
        .. ' stage=' .. (peer.stage or 'idle') .. ' reason=' .. reason
        .. ' cid=' .. (cid or 0) .. ' wire_bytes=' .. (wireBytes or 0)
        .. ' pending_bytes=' .. (peer.pending or 0))
end
local function closePeer(peer, reason, wireBytes, cid)
    if peer.closed then return end
    peerTrace(peer, 'peer_close', reason or 'lifecycle', wireBytes, cid)
    peer.closed = true
    peer.queue, peer.pending, peer.partial = {}, 0, ''
    closeSocket(peer.socket, 'producer peer')
    if kiki.corePeer == peer then
        kiki.corePeer, kiki.client, kiki.connected = nil, nil, false
    end
    if revokeRegistration and peer.registration then revokeRegistration(peer.registration) end
end

function kiki.enqueue(peer, frame)
    if not peer or peer.closed then return false, 'Peer closed' end
    if #frame > MAX_FRAME or peer.pending + #frame > MAX_QUEUE then
        closePeer(peer, #frame > MAX_FRAME and 'frame_bound' or 'queue_bound', #frame)
        return false, 'Producer frame/queue bound exceeded'
    end
    peer.queue[#peer.queue + 1] = frame
    peer.pending = peer.pending + #frame
    return true
end

local function ownerUpdate(change)
    if session.control >= 9007199254740991 then
        session.exhausted, session.epoch, session.player = true, nil, nil
        session.registrations = {}
        for _, peer in ipairs(peers) do closePeer(peer) end
        return false
    end
    session.control = session.control + 1
    local core = kiki.corePeer
    if core and core.role == 'core' and not core.closed then
        return kiki.enqueue(core, JSON.encode({protocol = 1,
            owner_control_sequence = session.control, update = change}) .. '\n')
    end
    return true
end

revokeRegistration = function(registration)
    if session.registrations[registration.registration_id] then
        session.registrations[registration.registration_id] = nil
        ownerUpdate({kind = 'registration_revoked', registration = registration})
    end
end

local function registerProducer(producer, stream, player)
    if not session.epoch or session.exhausted then return nil end
    local count = 0
    for _ in pairs(session.registrations) do count = count + 1 end
    if count >= 64 then return nil end
    local id = sessionId('r')
    if not id then return nil end
    local registration = {registration_id = id, producer_id = producer,
        stream_id = stream, epoch = session.epoch, player_epoch = nullable(player)}
    session.registrations[id] = registration
    ownerUpdate({kind = 'registration_issued', registration = registration})
    return registration
end

local function renewPlayer()
    if not session.epoch or session.exhausted then return end
    local old = {}
    for _, registration in pairs(session.registrations) do
        if registration.producer_id ~= 'kiki_panel_radio' then old[#old + 1] = registration end
    end
    for _, registration in ipairs(old) do revokeRegistration(registration) end
    for _, peer in ipairs(peers) do
        if peer.registration and peer.producer == 'kiki_panel_state' then closePeer(peer) end
    end
    session.player = lastSeatStatus == 'available' and sessionId('p') or nil
    ownerUpdate({kind = 'player_binding_changed', epoch = session.epoch,
        player_epoch = nullable(session.player)})
    if session.exportRegistration then session.exportRegistration = nil end
end
observedBindingChange = renewPlayer

local function snapshot()
    local registrations = {}
    for _, registration in pairs(session.registrations) do registrations[#registrations + 1] = registration end
    return {owner_control_sequence = session.control, epoch = nullable(session.epoch),
        player_epoch = nullable(session.player), registrations = registrations}
end

local function exporterRegistration()
    if not session.exportRegistration then
        local stream = sessionId('s')
        if stream then session.exportRegistration = registerProducer('kiki_export', stream, session.player) end
        session.exportSequence = 0
    end
    return session.exportRegistration
end

local function flushPeer(peer)
    peer.stage = 'send'
    -- Coalesce bounded wire bytes so eleven state chunks need not wait eleven
    -- simulation frames. A partial write may cross any number of delimiters.
    local pieces, budget = {}, MAX_FRAME
    for index, frame in ipairs(peer.queue) do
        local offset = index == 1 and peer.offset or 1
        local piece = frame:sub(offset, offset + budget - 1)
        pieces[#pieces + 1], budget = piece, budget - #piece
        if budget == 0 then break end
    end
    local bytes = table.concat(pieces)
    if #bytes == 0 then return end
    local sent, err, partial = peer.socket:send(bytes)
    local written = sent or partial or 0
    if type(written) ~= 'number' or written < 0 or written > #bytes then closePeer(peer, 'send_result', #bytes); return end
    peer.pending = peer.pending - written
    while written > 0 do
        local count = math.min(written, #peer.queue[1] - peer.offset + 1)
        peer.offset, written = peer.offset + count, written - count
        if peer.offset > #peer.queue[1] then table.remove(peer.queue, 1); peer.offset = 1 end
    end
    if not sent and err ~= 'timeout' then closePeer(peer, 'send_error', #bytes) end
end

local function welcome(peer, hello)
    -- A slow compatibility peer may have queued telemetry before its hello.
    -- Keep only a partially transmitted frame (never truncate JSON); discard
    -- other unassociated backlog so the snapshot precedes subsequent data.
    local current = peer.queue[1]
    if current and peer.offset > 1 then
        peer.queue, peer.pending = {current}, #current - peer.offset + 1
    else peer.queue, peer.pending, peer.offset = {}, 0, 1 end
    if hello.role == 'core' then
        -- The production Core supplies an existing UUID. Other well-shaped
        -- correlation values still handshake, but cannot seed an active ID.
        if not session.namespace and #hello.challenge == 32 and hello.challenge:match('^[0-9a-f]+$') then
            session.namespace = hello.challenge
            if kiki.active and not session.exhausted then
                session.epoch = sessionId('m')
                producerTrace('session_active epoch=' .. tostring(session.epoch))
                renewPlayer()
            end
        end
        if kiki.corePeer and kiki.corePeer ~= peer then closePeer(kiki.corePeer) end
        kiki.corePeer, kiki.client, kiki.connected = peer, peer.socket, true
    else
        if kiki.corePeer == peer then
            kiki.corePeer, kiki.client, kiki.connected = nil, nil, false
        end
        for _, old in ipairs(peers) do
            if old ~= peer and old.role == 'radio_panel' and old.producer == hello.producer_id then closePeer(old) end
        end
    end
    peer.role, peer.producer, peer.stream = hello.role, hello.producer_id, hello.stream_id
    if hello.role == 'radio_panel' then
        if hello.producer_id ~= 'kiki_panel_radio' and hello.producer_id ~= 'kiki_panel_state' then
            -- Unsupported producers receive no authorizing registration.
            peer.unsupported = true
        end
        if hello.producer_id == 'kiki_panel_state' then renewPlayer() end
        local player = hello.producer_id == 'kiki_panel_state' and session.player or nil
        if not peer.unsupported then peer.registration = registerProducer(hello.producer_id, hello.stream_id, player) end
    end
    local registration = peer.registration
    peerTrace(peer, 'peer_registered', registration and 'issued' or 'unassociated')
    local epoch = not session.exhausted and session.epoch or nil
    if hello.role == 'radio_panel' and not registration then epoch = nil end
    kiki.enqueue(peer, JSON.encode({protocol = 1, challenge = hello.challenge,
        registration_id = registration and registration.registration_id or (sessionId('c') or hello.challenge),
        phase = epoch and 'active' or 'unknown', epoch = nullable(epoch),
        player_epoch = nullable(hello.role == 'core' and session.player or (registration and registration.player_epoch)),
        lifecycle_sequence = lifecycleSequence,
        owner_snapshot = hello.role == 'core' and snapshot() or JSON.null}) .. '\n')
end

local function parseRejection(err)
    -- Only our fixed validation labels may leave the parser. Codec exceptions
    -- can contain input text, so an unknown exception receives a generic code.
    if type(err) == 'string' then
        local labels = {
            ['invalid JSON object'] = 'parse_object', ['control in string'] = 'parse_control',
            ['unpaired surrogate'] = 'parse_surrogate', ['unknown/duplicate field'] = 'parse_field',
            ['invalid whitespace'] = 'parse_whitespace', ['JSON nesting'] = 'parse_depth',
            ['trailing JSON data'] = 'parse_trailing', ['incomplete JSON'] = 'parse_incomplete',
            ['invalid compatibility command'] = 'parse_command', ['invalid command payload'] = 'parse_command_payload',
            ['invalid hello'] = 'parse_hello', ['invalid role identity'] = 'parse_role',
            ['invalid capture identity'] = 'parse_identity', ['invalid sequence'] = 'parse_sequence',
            ['invalid payload object'] = 'parse_payload', ['invalid player epoch'] = 'parse_player',
            ['invalid frame'] = 'parse_frame', ['missing field'] = 'parse_missing', ['unexpected field'] = 'parse_unexpected',
        }
        for label, reason in pairs(labels) do
            if err:sub(-#label - 2) == ': ' .. label then return reason end
        end
    end
    return 'parse_codec'
end
local function readPeer(peer)
    peer.stage = 'receive'
    -- Fixed-size receive avoids LuaSocket's unbounded receive('*l') buffer.
    local body, err, partial = peer.socket:receive(4096)
    local bytes = body or partial or ''
    local at = 1
    while at <= #bytes and not peer.closed do
        local newline = bytes:find('\n', at, true)
        local piece = bytes:sub(at, newline and newline - 1 or #bytes)
        if #peer.partial + #piece >= MAX_FRAME then closePeer(peer, 'receive_bound', #peer.partial + #piece + 1); return end
        peer.partial = peer.partial .. piece
        if not newline then break end
        local raw = peer.partial
        peer.stage = 'parse'
        local ok, message = pcall(parseFrame, raw)
        peer.partial = ''
        if not ok then closePeer(peer, parseRejection(message), #raw + 1); return end
        peer.stage = 'admission'
        if message.type then
            -- The legacy Export endpoint did not execute these commands. Keep
            -- its connection behavior without adding an action implementation.
            if peer.role and peer.role ~= 'core' then closePeer(peer, 'command_role', #raw + 1); return end
        elseif not peer.role then
            if not message.role then closePeer(peer, 'missing_hello', #raw + 1); return end
            welcome(peer, message)
        else
            local registration = peer.registration
            if peer.role ~= 'radio_panel' or message.role or not registration
                or session.registrations[registration.registration_id] ~= registration
                or message.registration_id ~= registration.registration_id
                or message.epoch ~= registration.epoch or message.player_epoch ~= registration.player_epoch
                or message.producer_id ~= registration.producer_id or message.stream_id ~= registration.stream_id
                or (peer.producer == 'kiki_panel_radio' and message.kind ~= 'radio')
                or (peer.producer == 'kiki_panel_state' and message.kind ~= 'state' and message.kind ~= 'references') then
                closePeer(peer, 'registration_mismatch', #raw + 1); return
            end
            local cid = message.payload.cid
            if type(cid) ~= 'number' or cid < 1 or cid > 11 or cid % 1 ~= 0 then cid = 0 end
            peerTrace(peer, 'capture_admitted', 'accepted', #raw + 1, cid)
            -- Controls were enqueued before this capture on the same Core peer.
            -- Preserve raw payload bytes; Core performs kind-specific validation.
            if kiki.corePeer and kiki.corePeer.role == 'core' then kiki.enqueue(kiki.corePeer, raw .. '\n') end
        end
        at = newline + 1
    end
    if not body and err ~= 'timeout' then closePeer(peer, 'receive_error') end
end

function kiki.startServer()
    local server
    local ok, err = pcall(function()
        server = socket.try(socket.tcp())
        socket.try(server:bind(kiki.host, kiki.port))
        socket.try(server:listen(MAX_PEERS))
        socket.try(server:settimeout(0))
    end)
    if not ok then
        closeSocket(server, 'partial listener')
        kikiLog(log.ERROR, "Failed to start port " .. kiki.port .. ": " .. errorMessage(err))
        return false
    end
    kiki.server = server
    kikiLog(log.INFO, "KikiExport TCP server listening on port " .. kiki.port)
    return true
end

function kiki.disconnect()
    if kiki.corePeer then closePeer(kiki.corePeer) end
    kikiLog(log.INFO, "Disconnected from Kiki Core")
end

local function finite(value)
    return type(value) == 'number' and value == value and value ~= math.huge and value ~= -math.huge
end

local ownshipTraceTime = -math.huge
local function captureOwnship(payload)
    -- Recheck permission for each capture; the legacy capability cache is not
    -- evidence that a new ownship observation is currently authorized.
    local allowed, permission = pcall(LoIsOwnshipExportAllowed)
    local selfData, geographic, yaw
    local convert, conversionApi, conversionStatus
    if type(LoLoCoordinatesToGeoCoordinates) == 'function' then
        convert, conversionApi = LoLoCoordinatesToGeoCoordinates, 'LoLoCoordinatesToGeoCoordinates'
    elseif type(LoCoordinatesToGeoCoordinates) == 'function' then
        convert, conversionApi = LoCoordinatesToGeoCoordinates, 'LoCoordinatesToGeoCoordinates'
    end
    conversionStatus = convert and 'unavailable' or 'unsupported'
    local status = 'restricted'
    if allowed and permission == true then
        status = 'unavailable'
        local ok, value = pcall(LoGetSelfData)
        if ok and type(value) == 'table' then selfData = value end
        local position = selfData and selfData.Position
        if type(position) == 'table' and finite(position.x) and finite(position.z) then
            ok, value = pcall(convert, position.x, position.z)
            conversionStatus = ok and 'invalid' or 'error'
            if ok and type(value) == 'table' and finite(value.latitude) and finite(value.longitude)
                and value.latitude >= -90 and value.latitude <= 90
                and value.longitude >= -180 and value.longitude <= 180 then
                geographic = value
                conversionStatus = 'available'
                -- Local y is intentionally not labeled MSL without native proof.
                payload.ownship_position = {latitude_deg = value.latitude, longitude_deg = value.longitude}
            end
        end
        ok, value = pcall(LoGetMagneticYaw)
        if selfData and ok and finite(value) then
            yaw = value
            payload.magnetic_yaw_rad = yaw
        end
        if geographic or yaw then status = 'captured' end
    end
    -- Opt-in existing producer trace; bounded by producerTrace's record cap.
    -- Raw values support native verification, never substitute for it.
    local now = socket.gettime()
    if traceEnabled and now - ownshipTraceTime >= 1 then
        ownshipTraceTime = now
        local p = selfData and selfData.Position or {}
        local g = selfData and selfData.LatLongAlt or {}
        producerTrace('ownship status=' .. status .. ' magnetic_yaw_rad=' .. tostring(yaw)
            .. ' conversion_api=' .. tostring(conversionApi) .. ' conversion_status=' .. conversionStatus
            .. ' x=' .. tostring(p.x) .. ' y=' .. tostring(p.y) .. ' z=' .. tostring(p.z)
            .. ' latitude_deg=' .. tostring(geographic and geographic.latitude)
            .. ' longitude_deg=' .. tostring(geographic and geographic.longitude)
            .. ' self_lat=' .. tostring(g.Lat) .. ' self_lon=' .. tostring(g.Long)
            .. ' self_alt=' .. tostring(g.Alt))
    end
end

local function readSeconds(getter)
    local ok, seconds = pcall(getter)
    if ok and finite(seconds) and seconds >= 0 then return seconds end
end

local function captureGameTime()
    local elapsed, start = readSeconds(LoGetModelTime), readSeconds(LoGetMissionStartTime)
    local observation = elapsed and {elapsed_s = elapsed, mission_start_s = start}
    return observation, start
end

-- Only the five main readout strings are considered here. The surrounding TID
-- tree can include tactical information and is never sent as raw text.
local function captureF14Tid(ok, raw)
    if not ok or type(raw) ~= 'string' or #raw > 131072 then return {available = false} end
    raw = raw:gsub('\r\n', '\n')
    local divider = string.rep('-', 41)
    local header = divider .. '\nreadout_symbols\n\nchildren are {\n'
    local startAt, endAt = raw:find(header, 1, true)
    if not startAt then return {available = false} end
    local closeAt = raw:find('\n}\n', endAt + 1, true)
    if not closeAt then return {available = false} end
    local body = raw:sub(endAt + 1, closeAt)
    local fields = {}
    local pattern = divider:gsub('%-', '%%-') .. '\n{%x[%x%-]*}\n([^\n]*)\n'
    local remainder = body:gsub(pattern, function(value)
        fields[#fields + 1] = value
        return ''
    end)
    if #fields ~= 5 or remainder ~= '' then return {available = false} end
    local result = {available = true, track_br = false, track_aspect = false}
    for _, value in ipairs(fields) do
        if #value > 32 then return {available = false} end
        if value:match('^BR%s') then result.track_br = true end
        if value:match('^LT%s') or value:match('^RT%s') then result.track_aspect = true end
    end
    local input, left, right, extraLeft, extraRight = unpack(fields)
    local function coordinate(value, latitude)
        local direction = latitude and '[NS]' or '[EW]'
        return value == '' or value:match('^L' .. direction .. " %d+@%d%d%.%d'$") ~= nil
    end
    local validInput = input == '' or input:match('^L[NS] [%d@\']+$')
        or input:match('^L[EW] [%d@\']+$') or input:match('^AL[+%-]%d+$')
    local validCoordinates = coordinate(left, true) and coordinate(right, false)
    local validAltitude = left:match('^AL [+-]?%d+$') and right == ''
    local validSpeed = input == '' and left:match('^GS %d+$')
        and (right:match('^MD %d+$') or right:match('^MC %d+$'))
    if not result.track_br and not result.track_aspect and validInput
        and (validCoordinates or validAltitude or validSpeed) and extraLeft == '' and extraRight == '' then
        result.input, result.left, result.right = input, left, right
        result.extra_left, result.extra_right = extraLeft, extraRight
    end
    return result
end

-- Parse only the bounded indicator tree structure; unnamed display nodes are
-- identified by their parent and ordered siblings, never their session GUID.
local function indicatorTree(raw)
    if type(raw) ~= 'string' or #raw > 131072 then return nil end
    raw = raw:gsub('\r\n', '\n')
    local lines = {}
    for line in (raw .. '\n'):gmatch('(.-)\n') do lines[#lines + 1] = line end
    local root, stack, last, count = {}, {}, nil, 0
    local current, i = root, 1
    local divider = string.rep('-', 41)
    while i <= #lines do
        local line = lines[i]
        if line == divider then
            if not lines[i + 1] or not lines[i + 2] then return nil end
            count = count + 1
            if count > 2048 then return nil end
            last = {name = lines[i + 1], value = lines[i + 2]}
            current[#current + 1] = last
            i = i + 3
        elseif line == 'children are {' then
            if not last or last.children or #stack >= 24 then return nil end
            last.children = {}
            stack[#stack + 1] = current
            current, last = last.children, nil
            i = i + 1
        elseif line == '}' then
            if #stack == 0 then return nil end
            current = stack[#stack]
            stack[#stack], last = nil, nil
            i = i + 1
        elseif line == '' then i = i + 1
        else return nil end
    end
    if #stack ~= 0 or #root == 0 then return nil end
    return root
end

local function sampleIndicator(index)
    local ok, raw = pcall(list_indication, index)
    local tree = ok and indicatorTree(raw) or nil
    return tree, readSeconds(LoGetModelTime)
end

-- Only recognize the verified English pilot wheel layouts. Indicator 28
-- contains multiline labels, so split on element boundaries rather than lines.
local function azimuthWheel(raw)
    if type(raw) ~= 'string' or #raw > 32768 then return nil end
    if raw == '' then return 'closed' end
    local labels = {}
    local divider = string.rep('-', 41) .. '\n'
    raw = raw:gsub('\r', '')
    if raw:sub(1, #divider) ~= divider then return 'other' end
    local start = #divider + 1
    while start <= #raw do
        local nextBlock = raw:find(divider, start, true) or (#raw + 1)
        local block = raw:sub(start, nextBlock - 1)
        start = nextBlock + #divider
        local value = block:match('^[^\n]+\n(.*)$')
        if value then
            value = value:gsub('children are {.*', ''):gsub('}', ''):gsub('%s+', ' '):match('^%s*(.-)%s*$')
            if value ~= '' then labels[#labels + 1] = value end
        end
    end
    local text = table.concat(labels, '|')
    local keys = '|1|PRESS|2|PRESS|3|PRESS|4|PRESS|5|PRESS|6|PRESS|7|PRESS|8|PRESS'
    if text == 'JESTER|CONTEXTUAL MENU|SPOT|STT LOCK|RADAR|SCAN ELEVATION|RADAR|SCAN AZIMUTH|RADAR|TID RANGE|RADAR|RADAR SETTINGS|RADAR|WITHIN VISUAL RANGE|RADAR|GO SILENT|RADAR' .. keys then
        return 'contextual'
    end
    if text == 'JESTER|SCAN AZIMUTH|CENTER|RADAR|RIGHT 20°|RADAR|RIGHT 40°|RADAR|RIGHT 55°|RADAR|AUTO EL AND AZ|RADAR|LEFT 55°|RADAR|LEFT 40°|RADAR|LEFT 20°|RADAR' .. keys then
        return 'azimuth'
    end
    return 'other'
end

local function captureAzimuth()
    if not LoIsOwnshipExportAllowed() then return nil end
    local wheel = azimuthWheel(list_indication(28))
    if not wheel then return nil end
    local dev = GetDevice(0)
    local center, width = dev:get_argument_value(82), dev:get_argument_value(80) * 3
    local index = math.floor(width + 0.5)
    if not (center >= -1 and center <= 1 and index >= 0 and index <= 3
            and math.abs(width - index) < 0.01) then return nil end
    return {wheel = wheel, center = center, half_width = ({10, 20, 40, 65})[index + 1]}
end

local function captureF14NavigationDisplays(tidOk, tidRaw, tidTime)
    local result = {}
    local tree = tidOk and indicatorTree(tidRaw) or nil
    local tid = {available = tree ~= nil, sample_elapsed_s = tidTime}
    result.tid = tid
    if tree then
        local tactical, align = nil, false
        local function visit(nodes)
            for _, node in ipairs(nodes) do
                if node.name == 'tactical_symbols' then tactical = node.children end
                if node.name == 'align_symbols' then align = true end
                if node.children then visit(node.children) end
            end
        end
        visit(tree)
        if tactical or align then tid.alignment_visible = align end
        if tactical then
            for _, node in ipairs(tactical) do
                if node.name:match('^%b{}$') and (node.value == 'IN' or node.value == 'AH'
                    or node.value == 'IM' or node.value == 'MV') then
                    if tid.mode then tid.mode = nil; break end
                    tid.mode = node.value
                end
            end
        end
    end
    local function display(index)
        local nodes, sampled = sampleIndicator(index)
        local out = {available = nodes ~= nil and nodes[1].name == 'HSD_base', sample_elapsed_s = sampled}
        if not out.available then return out end
        local nav, navCount, distance, distanceCount, distanceSource = nil, 0, nil, 0, nil
        local function guid(node) return node and node.name:match('^%b{}$') end
        local function visit(items)
            for _, node in ipairs(items) do
                local c = node.children
                if c then
                    if #c == 8 and c[7].name == 'tas_string' then
                        nav, navCount = c, navCount + 1
                    end
                    if #c == 4 and guid(c[1]) and c[1].children and #c[1].children == 1
                        and guid(c[2]) and guid(c[3]) and guid(c[4])
                        and c[2].value == '' and c[3].value == ''
                        and c[4].value:match('^%d%d%d%. $') then
                        distance, distanceCount, distanceSource = c[4].value, distanceCount + 1, 'dest'
                    elseif #c == 7 and guid(c[2]) and c[2].children and #c[2].children == 1
                        and guid(c[3]) and c[3].children and #c[3].children == 1
                        and guid(c[6]) and c[6].value:match('^%d%d%d%.%d$')
                        and guid(c[7]) and c[7].value:match('^%d%d%d$') then
                        distance, distanceCount, distanceSource = c[6].value, distanceCount + 1, 'tacan'
                    end
                    visit(c)
                end
            end
        end
        visit(nodes)
        if distanceCount == 1 then out.distance, out.distance_source = distance, distanceSource end
        if navCount == 1 then
            local allGuid = true
            for _, j in ipairs({1, 2, 3, 4, 5, 6, 8}) do allGuid = allGuid and guid(nav[j]) end
            if allGuid and nav[3].value:match('^%d%d%d$') and nav[4].value:match('^%d%d%d$')
                and nav[7].value:match('^%d%d%d%d$') and nav[8].value:match('^%d%d%d%d$') then
                out.wind_direction, out.wind_speed = nav[3].value, nav[4].value
                out.tas, out.gs = nav[7].value, nav[8].value
            end
        end
        return out
    end
    result.hsd, result.ecmd = display(6), display(7)
    return result
end

local navigationPublicationTime, navigationPublicationRegistration = -math.huge, nil
local function publishRouteAvailability(registration)
    if type(registration.player_epoch) ~= 'string' then return end
    local now = socket.gettime()
    if navigationPublicationRegistration == registration and now - navigationPublicationTime < 2 then return end
    navigationPublicationRegistration, navigationPublicationTime = registration, now
    if session.exportSequence >= 9007199254740991 then return end
    session.exportSequence = session.exportSequence + 1
    -- Native F-14 samples did not supply a usable route table. Even an
    -- initial mission route would not establish cockpit labels or edit sync.
    kiki.send({protocol = 1, producer_id = registration.producer_id,
        registration_id = registration.registration_id, epoch = registration.epoch,
        stream_id = registration.stream_id, sequence = session.exportSequence,
        player_epoch = registration.player_epoch, frame_id = JSON.null, kind = 'references', game_time = captureGameTime(),
        payload = {source = 'ownship_route', available = false, references = {}, omitted_count = 0,
            limitations = {'F-14 fixed-point mapping and cockpit edit synchronization are unqualified'}}})
end

local navigationProbeTime = -math.huge
local function probeNavigation()
    -- Qualification only. Raw route indices are not cockpit labels and are
    -- never published as supported references until native correspondence and
    -- CAP/Jester synchronization have been observed for the aircraft profile.
    local now = socket.gettime()
    if not traceEnabled or now - navigationProbeTime < 2 then return end
    navigationProbeTime = now
    local permitted, allowed = pcall(LoIsOwnshipExportAllowed)
    if not permitted or allowed ~= true then
        producerTrace('navigation_route status=restricted'); return
    end
    local ok, route = pcall(LoGetRoute)
    if not ok or type(route) ~= 'table' or type(route.route) ~= 'table' then
        producerTrace('navigation_route status=unavailable api=' .. tostring(type(LoGetRoute) == 'function'))
        return
    end
    local convert = LoLoCoordinatesToGeoCoordinates or LoCoordinatesToGeoCoordinates
    local rows, scanned = {}, 0
    for _, row in pairs(route.route) do
        scanned = scanned + 1
        if scanned > 128 then break end
        if type(row) == 'table' and finite(row.this_point_num) then rows[#rows + 1] = row end
    end
    table.sort(rows, function(a, b) return a.this_point_num < b.this_point_num end)
    producerTrace('navigation_route status=observed count=' .. #rows .. ' goto_point=' .. tostring(route.goto_point))
    for index = 1, math.min(#rows, 16) do
        local row = rows[index]
        local point = type(row.world_point) == 'table' and row.world_point or {}
        local converted, geographic
        if finite(point.x) and finite(point.z) then converted, geographic = pcall(convert, point.x, point.z) end
        geographic = converted and type(geographic) == 'table' and geographic or {}
        local action = type(row.point_action) == 'string' and row.point_action:sub(1, 32):gsub('[^%w _%-]', '') or 'unknown'
        producerTrace('navigation_point number=' .. tostring(row.this_point_num) .. ' action=' .. action
            .. ' x=' .. tostring(point.x) .. ' y=' .. tostring(point.y) .. ' z=' .. tostring(point.z)
            .. ' latitude_deg=' .. tostring(geographic.latitude) .. ' longitude_deg=' .. tostring(geographic.longitude))
    end
end

function kiki.sendTelemetry()
    local registration, captureSequence, frameId
    if kiki.corePeer and kiki.corePeer.role == 'core' and session.epoch then
        registration = exporterRegistration()
        if not registration or session.exportSequence >= 9007199254740991 then return false, 'Capture unavailable' end
        session.exportSequence = session.exportSequence + 1
        captureSequence = session.exportSequence
        frameId = registration.stream_id .. ':f:' .. string.format('%.0f', captureSequence)
    end
    local ias_ms = LoGetIndicatedAirSpeed()
    local vs_ms = LoGetVerticalVelocity()
    local mach = LoGetMachNumber()
    local gameTime, start = captureGameTime()

    local payload = {
        indicated_airspeed_kt = ias_ms and (ias_ms * 1.94384) or nil,
        vertical_speed_fpm = vs_ms and (vs_ms * 196.85) or nil,
        mach_number = mach,
        model_time_s = gameTime and gameTime.elapsed_s,
        mission_start_s = start
    }

    captureOwnship(payload)
    probeNavigation()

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
        local permitted, allowed = pcall(LoIsOwnshipExportAllowed)
        local ok_payload, pinfo = false, nil
        if permitted and allowed == true then ok_payload, pinfo = pcall(LoGetPayloadInfo) end
        if ok_payload and type(pinfo) == 'table' then
            local stations = {}
            if type(pinfo.Stations) == 'table' then
                for idx, station in pairs(pinfo.Stations) do
                    if type(station) ~= 'table' or type(station.count) ~= 'number'
                            or station.count < 0 or station.count > 65535 or station.count % 1 ~= 0
                            or type(idx) ~= 'number' or idx < 0 or idx > 65535 or idx % 1 ~= 0 then
                        stations = nil
                        break
                    end
                    if station.count > 0 then
                        local weapon = station.weapon
                        local ok_name, wname = false, nil
                        if type(weapon) == 'table' then
                            ok_name, wname = pcall(LoGetNameByType,
                                weapon.level1, weapon.level2, weapon.level3, weapon.level4)
                        end
                        stations[#stations + 1] = {
                            index = idx,
                            count = station.count,
                            weapon_name = ok_name and type(wname) == 'string' and wname or nil
                        }
                    end
                end
                payload.weapon_stations = stations
            end
            if type(pinfo.Cannon) == 'table' then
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

    -- Altitude fallback (ALWAYS-available, outside ownship gate)
    -- LoGetAltitude() returns meters; convert to feet for consistency
    do
        local ok_alt, alt = pcall(LoGetAltitude)
        if ok_alt and alt then
            payload.altitude_ft_fallback = alt * 3.28084
        end
    end

    if registration then
        if registration.player_epoch and lastSeatStatus == 'available' then
            payload.seat_index = lastSeat
        end
        local aircraft = type(payload.aircraft_type) == 'string' and payload.aircraft_type:lower()
        if aircraft == 'f-14b' or aircraft == 'f-14a-135-gr' or aircraft == 'f-14a-135-gr-early' then
            if payload.seat_index == 0 then
                local okAz, az = pcall(captureAzimuth)
                if okAz then payload.f14_azimuth = az end
            end
            local okTid, tidRaw = pcall(list_indication, 4)
            local tidTime = readSeconds(LoGetModelTime)
            payload.f14_tid = captureF14Tid(okTid, tidRaw)
            payload.f14_nav_displays = captureF14NavigationDisplays(okTid, tidRaw, tidTime)
        end
        if session.registrations[registration.registration_id] ~= registration then return false, 'Capture revoked' end
        local ok, err = kiki.send({protocol = 1, producer_id = registration.producer_id,
            registration_id = registration.registration_id, epoch = registration.epoch,
            stream_id = registration.stream_id, sequence = captureSequence,
            player_epoch = registration.player_epoch, frame_id = frameId, kind = 'state', game_time = gameTime, payload = payload})
        if not ok then return false, err end
        publishRouteAvailability(registration)
        return true
    end
    return kiki.send({ type = "telemetry", payload = payload })
end

-- Chain with any previously-registered export hooks (e.g. DCS-BIOS, Tacview)
local _prevLuaExportAfterNextFrame = LuaExportAfterNextFrame
local _prevLuaExportStop = LuaExportStop
local _prevLuaExportStart = LuaExportStart
local previousOwner = KikiExportOwner
if previousOwner then
    previousOwner.current = false
    previousOwner.shutdown()
    if _prevLuaExportStart == previousOwner.start then _prevLuaExportStart = previousOwner.previousStart end
    if _prevLuaExportStop == previousOwner.stop then _prevLuaExportStop = previousOwner.previousStop end
    if _prevLuaExportAfterNextFrame == previousOwner.frame then _prevLuaExportAfterNextFrame = previousOwner.previousFrame end
end
local owner = { current = true }
KikiExportOwner = owner

local function closeServer()
    for _, peer in ipairs(peers) do closePeer(peer) end
    peers = {}
    local server = kiki.server
    kiki.server = nil
    closeSocket(server, 'listener')
end

local function startMission()
    if not owner.current then return end
    if kiki.active then
        producerTrace('start_duplicate')
        return
    end
    closeServer()
    kiki.active = true
    if lifecycleSequence >= 9007199254740991 then session.exhausted = true
    else lifecycleSequence = lifecycleSequence + 1 end
    session.registrations, session.exportRegistration, session.player = {}, nil, nil
    session.epoch = not session.exhausted and sessionId('m') or nil
    if session.epoch then producerTrace('session_active epoch=' .. session.epoch) end
    seatObserved, lastSeat, lastSeatStatus = false, nil, nil
    producerTrace('start')
    mp_caps.ownship = nil
    last_send_time = 0
    kiki.last_reconnect = socket.gettime()
    kiki.startServer()
end

local function chain(hook, name, ...)
    if hook then
        local ok, err = pcall(hook, ...)
        if not ok then kikiLog(log.ERROR, name .. ': ' .. errorMessage(err)) end
    end
end

function LuaExportStart(...)
    chain(startMission, 'KikiExport start')
    chain(_prevLuaExportStart, 'chained LuaExportStart', ...)
end

local function afterNextFrame()
    if not owner.current or not kiki.active then return end
    tracePlayerSeat()
    if not kiki.server and socket.gettime() - kiki.last_reconnect >= kiki.reconnect_interval then
        kiki.last_reconnect = socket.gettime()
        kiki.startServer()
    end
    -- One accept per frame; unhandshaken peers have a fixed total count bound.
    if kiki.server then
        local newclient = kiki.server:accept()
        if newclient then
            if #peers >= MAX_PEERS then closeSocket(newclient, 'excess peer')
            else
                local ok = newclient:settimeout(0)
                if not ok then closeSocket(newclient, 'peer setup')
                else
                    peerOrdinal = peerOrdinal + 1
                    local peer = {socket = newclient, queue = {}, offset = 1, pending = 0, partial = '', traceId = peerOrdinal}
                    peers[#peers + 1] = peer
                    -- Compatibility preface is unassociated. A panel must skip
                    -- this greeting and require its challenged v1 welcome.
                    kiki.enqueue(peer, '{"type":"hello","version":"1.0.0","source":"dcs_export"}\n')
                end
            end
        end
    end

    for _, peer in ipairs(peers) do
        if not peer.closed then
            local ok = pcall(readPeer, peer)
            if not ok then closePeer(peer, 'exception') end
            if not peer.closed then
                local flushed = pcall(flushPeer, peer)
                if not flushed then closePeer(peer, 'exception') end
            end
        end
    end
    for i = #peers, 1, -1 do if peers[i].closed then table.remove(peers, i) end end
    if not kiki.corePeer then
        -- Older Core builds never send PeerHello. Their compatibility stream
        -- remains unassociated and cannot install any owner/producer authority.
        for _, peer in ipairs(peers) do
            if not peer.role then
                kiki.corePeer, kiki.client, kiki.connected = peer, peer.socket, true
                break
            end
        end
    end

    if kiki.connected then
        local now = socket.gettime()
        if now - last_send_time >= SEND_INTERVAL_S then
            last_send_time = now

            if mp_caps.ownship == nil then checkCapabilities() end

            local ok, err = kiki.sendTelemetry()
            if not ok then
                kikiLog(log.WARNING, "Telemetry send failed: " .. tostring(err))
            end
        end
    end

    -- New telemetry was enqueued after the first flush; it waits for the next
    -- frame rather than making an unbounded second write in this frame.

end

function LuaExportAfterNextFrame(...)
    chain(afterNextFrame, 'KikiExport frame')
    chain(_prevLuaExportAfterNextFrame, 'chained LuaExportAfterNextFrame', ...)
end

function LuaExportStop(...)
    if owner.current then
        producerTrace(kiki.active and 'stop' or 'stop_duplicate')
        if kiki.active then
            if lifecycleSequence >= 9007199254740991 then session.exhausted = true
            else lifecycleSequence = lifecycleSequence + 1 end
        end
        local core = kiki.corePeer
        if core and core.role == 'core' and session.epoch and not session.exhausted then
            local registration = exporterRegistration()
            if registration and session.exportSequence < 9007199254740991 then
                session.exportSequence = session.exportSequence + 1
                kiki.send({protocol = 1, producer_id = registration.producer_id,
                    registration_id = registration.registration_id, epoch = registration.epoch,
                    stream_id = registration.stream_id, sequence = session.exportSequence,
                    player_epoch = registration.player_epoch, frame_id = JSON.null, kind = 'lifecycle',
                    payload = {phase = 'ended', lifecycle_sequence = lifecycleSequence}})
                -- One bounded best-effort drain at observed stop. A slow peer
                -- is closed; Core then withdraws source authority on loss.
                for _ = 1, 64 do
                    if core.closed or core.pending == 0 then break end
                    local before = core.pending
                    local ok = pcall(flushPeer, core)
                    if not ok or core.pending == before then break end
                end
            end
        end
        kiki.active = false
        closeServer()
        session.registrations, session.exportRegistration, session.epoch, session.player = {}, nil, nil, nil
        kikiLog(log.INFO, "KikiExport stopped")
    end
    chain(_prevLuaExportStop, 'chained LuaExportStop', ...)
end

owner.start, owner.stop, owner.frame = LuaExportStart, LuaExportStop, LuaExportAfterNextFrame
owner.previousStart, owner.previousStop, owner.previousFrame = _prevLuaExportStart, _prevLuaExportStop, _prevLuaExportAfterNextFrame
owner.shutdown = function()
    kiki.active = false
    closeServer()
    producerTrace('script_replaced_unknown')
end
producerTrace('script_loaded_unknown')

-- Export.lua can launch child processes that inherit open Windows sockets.
-- Open only from LuaExportStart, after the loader has finished those launches.
