-- Run with Lua5.1 and KIKI_TEST_JSON_LIBRARY pointing to DCS Scripts/JSON.lua.
-- Exercise the existing DCS JSON codec rather than shipping another parser.
local jsonPath = assert(os.getenv('KIKI_TEST_JSON_LIBRARY'), 'Set KIKI_TEST_JSON_LIBRARY to DCS Scripts/JSON.lua')
local DcsJSON = assert(loadfile(jsonPath))()
local failures, passed = 0, 0
local coreHello = '{"protocol":1,"role":"core","challenge":"core-nonce","producer_id":null,"stream_id":null}\n'
local activeCoreHello = coreHello:gsub('core%-nonce', '0123456789abcdef0123456789abcdef')
local navigationWire = {}
local function test(name, fn)
    local ok, err = pcall(fn)
    if ok then passed = passed + 1; print('PASS ' .. name)
    else failures = failures + 1; print('FAIL ' .. name .. ': ' .. tostring(err)) end
end
local function eq(actual, expected, message)
    assert(actual == expected, (message or 'mismatch') .. ': ' .. tostring(actual) .. ' ~= ' .. tostring(expected))
end
local function harness()
    local h = { wall = 10, model = 50, sockets = {}, callbacks = {}, calls = 0, sends = 0, step = 0, logs = {} }
    local function operation(name)
        h.step = h.step + 1
        if h.fail == h.step or h.failName == name then return nil, 'injected ' .. name end
        return 1
    end
    local function create(kind)
        local ok, err = operation(kind)
        if not ok then return nil, err end
        local s = { closed = false, kind = kind, inputs = {} }
        h.sockets[#h.sockets + 1] = s
        for _, name in ipairs({'setpeername', 'setsockname', 'settimeout', 'bind', 'listen'}) do
            s[name] = function(self, host)
                assert(not self.closed)
                if name == 'bind' then h.bindHost = host end
                return operation(name)
            end
        end
        function s:close()
            self.closed = true
            self.closeCount = (self.closeCount or 0) + 1
            if h.closeThrows then error('injected close throw') end
            if h.closeFails then return nil, 'injected close return' end
            return 1
        end
        function s:receive() assert(not self.closed); return table.remove(self.inputs, 1), 'timeout' end
        function s:send(payload) assert(not self.closed); h.sends = h.sends + 1; self.last = payload; return #payload end
        function s:accept() local client = h.client; h.client = nil; return client end
        return s
    end
    h.socket = { udp = function() return create('udp') end, tcp = function() return create('tcp') end,
        gettime = function() return h.wall end,
        try = function(ok, err) if not ok then error(h.tableErrors and {err} or err) end; return ok end }
    local e = setmetatable({}, {__index = _G})
    e._G, e.base = e, e
    e.package = {path = '', cpath = ''}
    e.print = function() end
    e.log = {INFO = 1, WARNING = 2, ERROR = 3, write = function(source, _, message)
        if source == 'KIKI_PRODUCER_TRACE' then
            h.traceWrites = (h.traceWrites or 0) + 1
            if h.traceThrows then error('trace logging failed') end
        end
        h.logs[#h.logs + 1] = message
    end}
    e.io = {open = function() if h.trace then return {close = function() end} end end}
    e.require = function(name)
        if name == 'socket' then return h.socket end
        if name == 'JSON' then return h.jsonModule or DcsJSON end
        if name == 'optionsEditor' then return {getOption = function() end} end
        if name == 'dxgui' then return {
            SetupApplicationUpdateCallback = function() end, EnableHighSpeedUpdate = function() end,
            AddUpdateCallback = function(fn) h.callbacks[#h.callbacks + 1] = fn end,
            RemoveUpdateCallback = function(fn)
                for i = #h.callbacks, 1, -1 do if h.callbacks[i] == fn then table.remove(h.callbacks, i) end end
            end
        } end
        error('unexpected require ' .. name)
    end
    e.data = { initialized = true, pUnit = {} }
    e.RecepientState = {VOID = 1, TUNED = 2, CAN_BE_TUNED = 3, CANNOT_BE_TUNED = 4}
    e.utils = {COLOR = {LIGHT_GRAY = 1, WHITE = 2}}
    e.lfs = {writedir = function() return '' end, currentdir = function() return '' end}
    e.loadfile = function(path)
        if path == '/Scripts/JSON.lua' then
            h.jsonFileLoads = (h.jsonFileLoads or 0) + 1
            return loadfile(jsonPath)
        end
        return loadfile(path)
    end
    e.DCS = {getMissionOptions = function() return {difficulty = {}} end, getVersion = function() return {1} end}
    e.DCS.setUserCallbacks = function(callbacks) h.hooks = callbacks end
    e.net = {get_my_player_id = function() return 1 end}
    e.coalition = {side = {NEUTRAL = 0}}
    h.seat = 0
    e.Export = {
        LoGetModelTime = function() return h.model end,
        LoIsOwnshipExportAllowed = function() return true end,
        LoGetPlayerSeat = function() return h.seat end,
    }
    e.GetDevice = function() return {performClickableAction = function() h.calls = h.calls + 1 end} end
    e.release = function() e.data.initialized = false; e.data.pUnit = nil end
    h.env = e
    function h:load(path) local chunk = assert(loadfile(path)); setfenv(chunk, e); chunk() end
    function h:tick() local copy = {}; for i, f in ipairs(self.callbacks) do copy[i] = f end; for _, f in ipairs(copy) do f() end end
    function h:closed() for _, s in ipairs(self.sockets) do assert(s.closed, 'leaked ' .. s.kind) end end
    function h:queue()
        e.vaicom.devicecontrol.queue = {{executeAt = self.model + 5, device = 1, command = 1, value = 1}}
        e.vaicom.devicecontrol.busy = true
    end
    return h
end
local panel = 'scripts/vaicom-lua/Append.Core.RadioCommandDialogsPanel.lua'
local exporter = 'scripts/vaicom-lua/Append.Core.VAICOMPRO.export.lua'
local kiki = 'scripts/dcs/KikiExport.lua'
local function loadPanel(h)
    h:load(panel)
end

test('panel creates no inheritable sockets until simulation time advances', function()
    local h = harness(); loadPanel(h); h.env.vaicom.init.start()
    for _ = 1, 3 do h:tick() end
    eq(#h.sockets, 0, 'loading-time child processes must not inherit panel sockets')
    h.model = h.model + 1; h:tick()
    assert(h.env.vaicom.receiver)
    local receiver = h.env.vaicom.receiver
    for _ = 1, 3 do h:tick() end
    eq(h.env.vaicom.receiver, receiver, 'established sockets survive pause')
    h.env.vaicom.init.stop(); h:closed()
end)

test('KikiExport creates no inheritable listener while Export.lua is loading', function()
    local h = harness(); h:load(kiki); h.env.LuaExportAfterNextFrame()
    eq(#h.sockets, 0, 'Export.lua autostarts must not inherit the listener')
    h.env.LuaExportStart(); eq(#h.sockets, 1)
    h.env.LuaExportStop(); h:closed()
end)

local function startPanel(h)
    h.env.vaicom.init.start()
    h:tick()
    h.model = h.model + 0.01
    h:tick()
end

test('panel requires a current match for explicit Kiki recipients', function()
    local h = harness(); loadPanel(h)
    local e, state = h.env, h.env.vaicom.state
    e.updateMainCaption = function() end
    state.update.all = function() end
    e.Message = {type = {}, playMode = {}, wMsgLeaderRequestRearming = 2}
    e.vaicom.sender = {send = function() return 1 end}
    local tuned, sent, rearmed
    e.selectAndTuneCommunicator = function(comm) tuned = assert(comm) end
    e.data.pComm = {sendRawMessage = function(_, _, params) sent = assert(params[1]) end}
    e.MissionResourcesDialog = {onRadioMenuRearm = function() rearmed = true end}
    local function unit(id) return {id_ = id, getCommunicator = function() return id end} end
    state.availablerecipients.ATC = {unit(1), unit(2)}
    state.availabilitycounter.ATC = 2
    local function check(client, id, expected, command)
        tuned, sent = nil, nil
        state.rawcommand = DcsJSON:encode({client = client, type = e.vaicom.messagetype.aicomms,
            command = command or 1, reccat = 'ATC', selectunit = id, insert = true, debug = false})
        e.ProcessRemoteCommand()
        eq(tuned, expected, 'tuned recipient')
        eq(sent, expected, 'sent recipient')
    end
    state.selectedrecipients.ATC = unit(3)
    check('KIKI', 3, nil)
    state.selectedrecipients.ATC = nil
    check('KIKI', 0, 1)
    check('KIKI', 2, 2)
    check('KIKI', 3, nil)
    check('VAICOM', 3, 2)
    check('KIKI', 3, nil, e.Message.wMsgLeaderRequestRearming)
    assert(rearmed)
end)

test('panel startup failure closes every partial socket and retries', function()
    for failure = 1, 9 do
        local h = harness(); loadPanel(h); h.fail = failure
        assert(pcall(startPanel, h), 'setup error escaped')
        eq(h.env.vaicom.receiver, nil); h:closed(); eq(#h.callbacks, 1)
        h.fail = nil; h.wall = h.wall + 2; h.model = h.model + 1; h:tick()
        assert(h.env.vaicom.sender and h.env.vaicom.receiver and h.env.vaicom.relay)
        h.env.vaicom.init.stop(); h:closed(); eq(#h.callbacks, 0)
    end
end)
test('panel duplicate starts and reload replace callback ownership', function()
    local h = harness(); loadPanel(h)
    startPanel(h); startPanel(h); eq(#h.callbacks, 1)
    loadPanel(h); startPanel(h); eq(#h.callbacks, 1)
    h.env.vaicom.init.stop(); h.env.vaicom.init.stop(); eq(#h.callbacks, 0); h:closed()
end)
test('panel cleanup continues after thrown and returned close failures', function()
    for _, field in ipairs({'closeThrows', 'closeFails'}) do
        local h = harness(); loadPanel(h); startPanel(h); h:queue(); h[field] = true
        assert(pcall(h.env.vaicom.init.stop)); h:closed()
        eq(h.env.vaicom.sender, nil); eq(h.env.vaicom.receiver, nil); eq(h.env.vaicom.relay, nil)
        eq(#h.env.vaicom.devicecontrol.queue, 0); eq(h.env.vaicom.devicecontrol.busy, false)
    end
end)
test('panel reload preserves the current native release function', function()
    local h = harness(); loadPanel(h); startPanel(h)
    local released = 0
    h.env.release = function() released = released + 1 end
    loadPanel(h); startPanel(h); h.env.release()
    eq(released, 1); h:closed(); eq(#h.callbacks, 0)
end)
test('panel readiness loss cancels actions before device access and resumes', function()
    local h = harness(); loadPanel(h); startPanel(h); h:queue()
    h.env.data.initialized = false; h.model = 100; h:tick()
    eq(h.calls, 0); eq(h.sends, 0); eq(#h.env.vaicom.devicecontrol.queue, 0); h:closed()
    eq(#h.callbacks, 1)
    h.env.data.initialized = true; h.wall = h.wall + 2; h:tick(); h.model = h.model + 1; h:tick()
    assert(h.env.vaicom.receiver); h:queue(); h.model = 110; h:tick(); eq(h.calls, 1)
end)
test('panel model-time reset and release discard pending work', function()
    local h = harness(); loadPanel(h); startPanel(h); h:tick(); h:queue()
    h.model = 0; h:tick(); h.model = 100; h:tick(); eq(h.calls, 0); eq(h.sends, 0)
    h:queue(); h.env.release(); eq(#h.callbacks, 0); h:closed()
    eq(#h.env.vaicom.devicecontrol.queue, 0)
end)
test('panel detects rewind after a transient clock failure', function()
    local h = harness(); loadPanel(h); startPanel(h)
    local oldReceiver = assert(h.env.vaicom.receiver)
    h:queue()
    local reads = 0
    h.env.Export.LoGetModelTime = function()
        reads = reads + 1
        if reads == 1 then error('clock unavailable') end
        return h.model
    end
    h:tick()
    h.model = 0; h:tick()
    assert(oldReceiver.closed)
    eq(#h.env.vaicom.devicecontrol.queue, 0)
    h.model = 100; h:tick()
    eq(h.calls, 0)
end)
test('panel bind retry is throttled', function()
    local h = harness(); loadPanel(h); h.failName = 'setsockname'; startPanel(h)
    local count = #h.sockets; for _ = 1, 10 do h.model = h.model + 0.01; h:tick() end; eq(#h.sockets, count)
    h.failName = nil; h.wall = h.wall + 2; h.model = h.model + 1; h:tick(); assert(h.env.vaicom.receiver)
end)
test('panel unit replacement discards pending commands and buffered input', function()
    local h = harness(); loadPanel(h); startPanel(h); h:tick(); h:queue()
    local receiver = h.env.vaicom.receiver; receiver.inputs = {'old command'}
    h.env.data.pUnit = {}; h.model = 100; h:tick()
    eq(h.calls, 0); eq(h.sends, 0); assert(receiver.closed)
    assert(h.env.vaicom.receiver ~= receiver)
end)
test('panel callback survives a frame exception without replaying queued actions', function()
    local h = harness(); loadPanel(h); startPanel(h); h:queue()
    h.env.vaicom.receiver.receive = function() error('receive failure') end
    h:tick(); h:closed(); eq(#h.callbacks, 1); eq(#h.env.vaicom.devicecontrol.queue, 0)
    h.wall = h.wall + 2; h.model = 100; h:tick(); eq(h.calls, 0)
    assert(h.env.vaicom.receiver)
end)

local function loadExport(h)
    h:load(exporter)
    h.env.vaicom.insert.InitProbe = function() end
    h.env.vaicom.insert.PollProbe = function() end
    h.env.vaicom.insert.CloseProbe = function() end
end
test('export socket setup failures clean up, preserve hooks, and recover', function()
    for failure = 1, 9 do
        local h = harness(); local previous = 0
        h.env.LuaExportStart = function() previous = previous + 1 end
        loadExport(h); h.fail = failure
        h.env.LuaExportStart(); eq(previous, 1); h:closed(); eq(h.env.vaicom.receivefromclient, nil)
        h.fail = nil; h.wall = h.wall + 2; h.env.LuaExportBeforeNextFrame()
        assert(h.env.vaicom.receivefromclient)
        h.env.LuaExportStop(); h:closed()
        h.env.LuaExportBeforeNextFrame(); h:closed()
    end
end)
test('export repeated start/stop and failing owned hook preserve previous hook', function()
    local h = harness(); local previous = 0
    h.env.LuaExportBeforeNextFrame = function() previous = previous + 1 end
    loadExport(h); h.env.LuaExportStart(); h.env.LuaExportStart()
    h.env.vaicom.insert.PollProbe = function() error('probe failed') end
    h.env.LuaExportBeforeNextFrame(); eq(previous, 1)
    h.closeThrows = true; h.env.LuaExportStop(); h.env.LuaExportStop(); h:closed()
end)
test('export reload replaces its wrappers and preserves previous hooks once', function()
    local h = harness(); local previous = 0
    h.env.LuaExportStart = function() previous = previous + 1 end
    loadExport(h); h.env.LuaExportStart(); loadExport(h); h:closed()
    h.env.LuaExportStart(); eq(previous, 2)
    h.env.LuaExportStop(); h:closed()
end)
test('export reload beneath another exporter leaves old ownership inactive', function()
    local h = harness(); loadExport(h); h.env.LuaExportStart()
    local old = h.env.LuaExportStart
    h.env.LuaExportStart = function() old() end
    loadExport(h)
    local count = 0; h.env.vaicom.insert.InitProbe = function() count = count + 1 end
    h.env.LuaExportStart(); eq(count, 1); h.env.LuaExportStop(); h:closed()
end)
test('KikiExport resumes listener and resets capabilities on mission start', function()
    local h = harness(); local starts, stops, caps = 0, 0, 0
    h.env.LuaExportStart = function() starts = starts + 1 end
    h.env.LuaExportStop = function() stops = stops + 1 end
    h.env.Export.LoIsOwnshipExportAllowed = function() caps = caps + 1; return false end
    h.env.LoGetIndicatedAirSpeed = function() return 0 end
    h.env.LoGetVerticalVelocity = function() return 0 end
    h.env.LoGetMachNumber = function() return 0 end
    h.env.LoGetModelTime = function() return h.model end
    h:load(kiki)
    for mission = 1, 2 do
        h.env.LuaExportStart()
        h.client = h.socket.tcp(); h.client.inputs = {activeCoreHello}
        h.wall = h.wall + 1; h.env.LuaExportAfterNextFrame()
        h.env.LuaExportAfterNextFrame() -- drain the queued telemetry on the next frame
        h.env.LuaExportStop(); h:closed()
    end
    eq(starts, 2); eq(stops, 2); assert(caps >= 2); assert(h.sends >= 4)
end)
test('KikiExport bind failure retries and never suppresses chained frame hook', function()
    local h = harness(); local frames = 0
    h.env.LuaExportAfterNextFrame = function() frames = frames + 1 end
    h.failName = 'bind'; h:load(kiki); h:closed()
    h.env.LuaExportStart(); h:closed()
    h.failName = nil; h.wall = h.wall + 6; h.env.LuaExportAfterNextFrame()
    assert(not h.sockets[#h.sockets].closed); eq(frames, 1)
    h.closeThrows = true; h.env.LuaExportStop(); h:closed()
end)
test('KikiExport cleans all setup failures and preserves previous hooks on errors', function()
    for failure = 1, 4 do
        local h = harness(); local stops = 0
        h.env.LuaExportStart = function() error('previous start error') end
        h.env.LuaExportStop = function() stops = stops + 1; error('previous stop error') end
        h.fail = failure; h:load(kiki); h.env.LuaExportStart(); h:closed()
        h.fail = nil; h.env.LuaExportStart(); h.closeThrows = true
        h.env.LuaExportStop(); eq(stops, 1); h:closed()
    end
end)
test('lifecycle logs preserve LuaSocket errors and failed cleanup in DCS log', function()
    for _, path in ipairs({panel, exporter, kiki}) do
        local h = harness(); h.tableErrors = true
        h.failName = path == kiki and 'bind' or 'setsockname'
        if path == panel then loadPanel(h); startPanel(h)
        elseif path == exporter then loadExport(h); h.env.LuaExportStart()
        else h:load(kiki); h.env.LuaExportStart() end
        assert(table.concat(h.logs, '\n'):find('injected ' .. h.failName, 1, true), 'missing actual socket error: ' .. path)
        h.failName = nil; h.wall = h.wall + 6
        if path == panel then startPanel(h)
        elseif path == kiki then h.env.LuaExportAfterNextFrame()
        else h.env.LuaExportStart() end
        h.closeFails = true
        if path == panel then h.env.vaicom.init.stop() else h.env.LuaExportStop() end
        assert(table.concat(h.logs, '\n'):find('injected close return', 1, true), 'missing close failure: ' .. path)
        h:closed()
    end
end)

test('KikiExport duplicate active starts preserve the loopback listener', function()
    local h = harness(); local starts = 0
    h.env.LuaExportStart = function() starts = starts + 1 end
    h:load(kiki); h.env.LuaExportStart(); local listener = h.sockets[1]
    h.env.LuaExportStart(); eq(#h.sockets, 1); eq(starts, 2)
    eq(h.bindHost, '127.0.0.1'); assert(not listener.closed)
    h.env.LuaExportStop(); h.env.LuaExportStart()
    assert(listener.closed); eq(#h.sockets, 2)
    h.env.LuaExportStop(); h:closed()
end)

test('KikiExport replacement fences old wrappers beneath another exporter', function()
    local h = harness(); local starts = 0
    h.env.LuaExportStart = function() starts = starts + 1 end
    h:load(kiki); h.env.LuaExportStart()
    local oldStart = h.env.LuaExportStart
    h.env.LuaExportStart = function(...) oldStart(...) end
    h:load(kiki); h:closed()
    h.env.LuaExportStart(); eq(starts, 2); eq(#h.sockets, 2)
    oldStart(); eq(#h.sockets, 2)
    h.env.LuaExportStop(); h:closed()
end)

local function capturedMessage()
    local meta = {__index = {tonumber = function(entity) return entity.id_ end}, __eq = function(a, b) return a.id_ == b.id_ end}
    local sender = setmetatable({id_ = 1}, meta)
    local receiver = setmetatable({id_ = 2}, meta)
    return {getSender = function() return sender end, getReceiver = function() return receiver end,
        getEvent = function() return 42 end, getTable = function() return {} end}
end

local function prepareRadio(h)
    h.env.data.pComm = {}
    h.env.fsm = {state = 'idle'}
    h.env.commById = {}
    h.env.getMessageColor = function() end
    h.env.vaicom.helper.messagekey = function() return 'test' end
    return capturedMessage()
end

test('retained prior radio callbacks cannot use replacement relay sockets', function()
    local h = harness(); loadPanel(h); startPanel(h)
    local message = prepareRadio(h)
    local oldStart = h.env.onMsgStart
    oldStart(message, h.env.data.pComm); eq(h.sends, 1)
    eq(DcsJSON:decode(h.env.vaicom.relay.last).domsg, true)
    local finished = 0
    h.env.commandDialogsPanel = {onMsgFinish = function() finished = finished + 1 end}
    h.env.data.pComm = message:getReceiver()
    h.env.onMsgFinish(message, h.env.data.pComm)
    eq(finished, 1); eq(h.sends, 1)
    h.env.data.pComm = {}
    startPanel(h)
    oldStart(message, h.env.data.pComm); eq(h.sends, 1, 'revoked callback emitted through new relay')
    h.env.onMsgStart(message, h.env.data.pComm); eq(h.sends, 2)
    h.env.vaicom.init.stop(); h:closed()
end)

test('native setUnit cancels cockpit work and preserves mission radio', function()
    local h = harness(); local changes = 0
    h.env.setUnit = function() changes = changes + 1 end
    loadPanel(h); startPanel(h); h:queue()
    local message = prepareRadio(h); local oldStart = h.env.onMsgStart
    local receiver, relay = h.env.vaicom.receiver, h.env.vaicom.relay
    h.env.setUnit({}); eq(changes, 1); assert(receiver.closed); assert(not relay.closed)
    eq(#h.env.vaicom.devicecontrol.queue, 0)
    h.wall = h.wall + 2; h.model = h.model + 1; h:tick()
    oldStart(message, h.env.data.pComm); eq(h.sends, 1)
    h.env.onMsgStart(message, h.env.data.pComm); eq(h.sends, 2)
    h.env.vaicom.init.stop(); h:closed()
end)

test('authoritative seat changes invalidate cockpit work and retain radio callbacks', function()
    local h = harness(); h.seat = 0
    h.env.get_param_handle = function() return {get = function() return 99 end} end
    loadPanel(h); startPanel(h)
    local message = prepareRadio(h); local oldStart = h.env.onMsgStart
    h:queue(); h.seat = 1; h.model = h.model + 1; h:tick()
    eq(#h.env.vaicom.devicecontrol.queue, 0)
    oldStart(message, h.env.data.pComm); eq(h.sends, 1)
    h.env.onMsgStart(message, h.env.data.pComm); eq(h.sends, 2)
    h.env.vaicom.init.stop(); h:closed()
end)

test('radio capture observes seat change before a GUI tick', function()
    local h = harness(); loadPanel(h); startPanel(h)
    local message = prepareRadio(h); local oldStart = h.env.onMsgStart
    h:queue(); h.seat = 1; oldStart(message, h.env.data.pComm); eq(h.sends, 1)
    eq(#h.env.vaicom.devicecontrol.queue, 0)
    h.model = h.model + 1; h:tick()
    h.env.onMsgStart(message, h.env.data.pComm); eq(h.sends, 2)
    oldStart(message, h.env.data.pComm); eq(h.sends, 3)
    h.env.vaicom.init.stop(); h:closed()
end)

test('seat export denial invalidates cockpit work without discarding mission radio', function()
    local h = harness(); loadPanel(h); startPanel(h)
    local message = prepareRadio(h); local oldStart = h.env.onMsgStart
    h.env.Export.LoIsOwnshipExportAllowed = function() return false end
    h.env.Export.LoGetPlayerSeat = function() error('restricted accessor called') end
    h:queue(); oldStart(message, h.env.data.pComm); eq(h.sends, 1)
    eq(#h.env.vaicom.devicecontrol.queue, 0)
    h.env.vaicom.init.stop(); h:closed()
end)

test('unsupported seat APIs keep legacy traffic unassociated without SEAT fallback', function()
    local h = harness(); h.trace = true
    h.env.Export.LoGetPlayerSeat = nil
    h.env.get_param_handle = function() error('aircraft-specific fallback called') end
    loadPanel(h); startPanel(h)
    h.env.onMsgStart(prepareRadio(h), h.env.data.pComm); eq(h.sends, 1)
    assert(table.concat(h.logs, '\n'):find('status=unsupported', 1, true))
    h.env.vaicom.init.stop(); h:closed()
end)

test('invalid seat reads withhold cockpit facts and preserve unattributed radio', function()
    for _, value in ipairs({-1, 0.5, math.huge, 'pilot'}) do
        local h = harness(); loadPanel(h); startPanel(h)
        local message = prepareRadio(h)
        h.env.Export.LoGetPlayerSeat = function() return value end
        h.env.onMsgStart(message, h.env.data.pComm); eq(h.sends, 1)
        h.env.vaicom.init.stop(); h:closed()
    end
    local h = harness(); loadPanel(h); startPanel(h)
    h.env.Export.LoGetPlayerSeat = function() error('unavailable') end
    h.env.onMsgStart(prepareRadio(h), h.env.data.pComm); eq(h.sends, 1)
    h.env.vaicom.init.stop(); h:closed()
end)

test('state sender discards data without a matching seat observation collection', function()
    local h = harness(); loadPanel(h); startPanel(h)
    h.env.vaicom.state.sendupdateall(); eq(h.sends, 0)
    h.env.vaicom.init.stop(); h:closed()
end)

local function prepareState(h)
    local e = h.env
    e.data.pUnit = {
        getDesc = function() return {attributes = {}} end,
        inAir = function() return false end,
        getCallsign = function() return 'Test' end,
    }
    e.data.communicators = {}
    e.fsm = {state = 'idle'}
    e.env = {mission = {theatre = 'Test', start_time = 0}}
    e.view = {getCamType = function() return 0 end, getCamPoint = function() return {} end}
    e.DebriefingMissionData = {getPlayerUnitInfo = function() return {} end}
    e.Export.LoGetMissionStartTime = function() return 0 end
    e.Export.LoGetPayloadInfo = function() return {} end
    e.Export.LoGetSelfData = function() return {Position = {}} end
    e.Export.LoGetPilotName = function() return 'Test' end
    e.DCS.getPlayerCoalition = function() return 0 end
    e.DCS.getPause = function() return false end
    e.DCS.isMultiplayer = function() return false end
    e.DCS.HMD_isActive = function() return false end
    e.DCS.getPlayerUnitType = function() return 'F-14B' end
    e.DCS.getMissionName = function() return 'Test' end
    e.DCS.getPlayerBriefing = function()
        if h.changeDuringSend then h.seat = 1 end
        return {}
    end
    e.getSelectedRadio = function() return '' end
    for _, name in ipairs({'Player', 'Flight', 'JTAC', 'ATC', 'AWACS', 'Tanker', 'Crew', 'Aux', 'Moose', 'Cargo', 'Allies'}) do
        e.vaicom.get.missiondata.listby[name] = function() return {} end
    end
end

test('state chunks publish only within a matching authoritative seat observation', function()
    local h = harness(); loadPanel(h); startPanel(h); prepareState(h)
    h.env.vaicom.state.update.all(); h.env.vaicom.state.sendupdateall(); eq(h.sends, 11)
    h.env.vaicom.state.update.all(); h.seat = 1
    h.env.vaicom.state.sendupdateall(); eq(h.sends, 11, 'stale collected state emitted')
    h.env.vaicom.init.stop(); h:closed()
end)

test('seat change during state construction discards every chunk', function()
    local h = harness(); loadPanel(h); startPanel(h); prepareState(h)
    h.env.vaicom.state.update.all(); h.changeDuringSend = true
    h.env.vaicom.state.sendupdateall(); eq(h.sends, 0)
    h.env.vaicom.init.stop(); h:closed()
end)

test('seat change during state collection cannot be published later', function()
    local h = harness(); loadPanel(h); startPanel(h); prepareState(h)
    h.env.DebriefingMissionData.getPlayerUnitInfo = function() h.seat = 1; return {} end
    h.env.vaicom.state.update.all(); h.env.vaicom.state.sendupdateall(); eq(h.sends, 0)
    h.env.vaicom.init.stop(); h:closed()
end)

test('producer diagnostics are opt-in, bounded and cannot throw into hooks', function()
    local quiet = harness(); quiet:load(kiki); quiet.env.LuaExportStart()
    eq(quiet.traceWrites, nil); quiet.env.LuaExportStop()
    local h = harness(); h.trace = true; h:load(kiki); h.env.LuaExportStart()
    for _ = 1, 2100 do h.env.LuaExportStart() end
    eq(h.traceWrites, 2000)
    assert(table.concat(h.logs, '\n'):find('trace_limit_reached', 1, true))
    h.env.LuaExportStop(); h:closed()
    local broken = harness(); broken.trace = true; broken.traceThrows = true
    broken:load(kiki); broken.env.LuaExportStart(); broken.env.LuaExportStop(); broken:closed()
end)

test('manual diagnostic hook observes notifications without filter decisions', function()
    local h = harness(); h.trace = true
    h:load('scripts/dcs/KikiProducerTraceHook.lua')
    eq(h.hooks.onPlayerChangeSlot(1), nil)
    eq(h.hooks.onSimulationStart(), nil)
    assert(table.concat(h.logs, '\n'):find('local_player=true', 1, true))
    for _ = 1, 2100 do h.hooks.onPlayerChangeSlot(2) end
    eq(h.traceWrites, 2000)
    assert(table.concat(h.logs, '\n'):find('trace_limit_reached', 1, true))
end)
local function exportBridge(jsonModule, trace)
    local h = harness()
    h.trace = trace
    h.jsonModule = jsonModule
    h.env.LoGetIndicatedAirSpeed = function() return 0 end
    h.env.LoGetVerticalVelocity = function() return 0 end
    h.env.LoGetMachNumber = function() return 0 end
    h.env.LoGetModelTime = function() return h.model end
    h:load(kiki); h.env.LuaExportStart()
    function h:frame() self.wall = self.wall + 0.11; self.env.LuaExportAfterNextFrame() end
    function h:peer(input)
        local peer = self.socket.tcp(); peer.writes = {}
        function peer:send(bytes, offset)
            offset = offset or 1
            if self.blocked then return nil, 'timeout', offset - 1 end
            local last = self.limit and math.min(#bytes, offset + self.limit - 1) or #bytes
            self.writes[#self.writes + 1] = bytes:sub(offset, last)
            if last < #bytes then return nil, 'timeout', last end
            return last
        end
        if input then peer.inputs = {input} end
        self.client = peer; self:frame(); return peer
    end
    return h
end
local panelHello = '{"protocol":1,"role":"radio_panel","challenge":"panel-nonce","producer_id":"panel","stream_id":"stream"}\n'

test('F-14 TID capture distinguishes readout, blank, redacted and unavailable', function()
    local h = exportBridge()
    h.env.LoIsOwnshipExportAllowed = function() return true end
    h.env.LoGetSelfData = function() return {Name = 'F-14B'} end
    local values = {'', "LN 31@35.9'", "LE 34@30.4'", '', ''}
    local function indication()
        local separator = string.rep('-', 41) .. '\n'
        local result = separator .. 'readout_symbols\n\nchildren are {\n'
        for i, value in ipairs(values) do result = result .. separator .. '{AB-' .. i .. '}\n' .. value .. '\n' end
        return result .. '}\n'
    end
    local recorded, displays
    h.env.list_indication = function(index)
        if index == 4 then return recorded or indication() end
        return displays and displays[index] or ''
    end
    local peer = h:peer(coreHello:gsub('core%-nonce', '0123456789abcdef0123456789abcdef'))
    local function capture()
        peer.writes = {}; h:frame(); h:frame()
        local latest
        for line in table.concat(peer.writes):gmatch('[^\n]+') do
            local frame = DcsJSON:decode(line)
            if frame.kind == 'state' then latest = frame.payload end
        end
        return assert(latest)
    end
    h.env.GetDevice = function(id)
        eq(id, 0)
        return {get_argument_value = function(_, n) return ({[80]=2/3, [82]=-0.25})[n] end}
    end
    local az = assert(capture().f14_azimuth)
    eq(az.wheel, 'closed'); eq(az.center, -0.25); eq(az.half_width, 40)
    displays = {[28]='unrecognized menu'}
    eq(capture().f14_azimuth.wheel, 'other')
    displays = nil
    h.env.GetDevice = nil
    eq(capture().f14_azimuth, nil)
    h.env.LoGetPayloadInfo = function() return {Cannon={shells=0}} end
    eq(capture().weapon_stations, nil)
    h.env.LoGetPayloadInfo = function() return {Stations={},Cannon={shells=0}} end
    local empty = capture()
    eq(#empty.weapon_stations,0); eq(empty.cannon_shells,0)
    h.env.LoGetPayloadInfo = function() return {Stations={{count=1}}} end
    eq(capture().weapon_stations[1].count,1)
    h.env.LoGetPayloadInfo = nil
    local tid = capture().f14_tid
    assert(tid and tid.available); eq(tid.input, ''); eq(tid.left, "LN 31@35.9'")
    eq(tid.right, "LE 34@30.4'"); eq(tid.track_br, false)
    values = {'', '', '', '', ''}
    tid = capture().f14_tid; assert(tid.available); eq(tid.left, ''); eq(tid.right, '')
    values = {"LN 04@32'3", "LN 43@23.4'", "LE 0@00.0'", '', ''}
    tid = capture().f14_tid; eq(tid.input, "LN 04@32'3"); eq(tid.right, "LE 0@00.0'")
    values = {'', 'AL -0', '', '', ''}
    tid = capture().f14_tid; eq(tid.left, 'AL -0')
    values = {'', 'GS 27', 'MD 135', '', ''}
    tid = capture().f14_tid; eq(tid.left, 'GS 27'); eq(tid.right, 'MD 135')
    values = {'', 'GS 303', 'MC 33', '', ''}
    tid = capture().f14_tid; eq(tid.left, 'GS 303'); eq(tid.right, 'MC 33')
    values = {'', 'GS 303', 'BR 33', '', ''}
    tid = capture().f14_tid; assert(tid.track_br); eq(tid.left, nil)
    values = {'', 'AL +6000', 'BR 102', 'LT 25', ''}
    tid = capture().f14_tid; assert(tid.available and tid.track_br and tid.track_aspect); eq(tid.left, nil)
    values = {'', 'unexpected', '', '', ''}
    tid = capture().f14_tid; assert(tid.available); eq(tid.left, nil)
    local function node(name, value, children)
        local out = string.rep('-', 41) .. '\n' .. name .. '\n' .. (value or '') .. '\n'
        if children then out = out .. 'children are {\n' .. table.concat(children) .. '}\n' end
        return out
    end
    local function anonymous(value, children) return node('{AB-CD}', value, children) end
    local nav = anonymous('', {
        anonymous(''), anonymous(''), anonymous('132'), anonymous('027'), anonymous(''), anonymous(''),
        node('tas_string', '0297'), anonymous('0302'),
    })
    local dest = anonymous('', {anonymous('', {anonymous('')}), anonymous(''), anonymous(''), anonymous('022. ')})
    displays = {[6] = node('HSD_base', '') .. dest .. nav, [7] = node('HSD_base', '') .. dest .. nav}
    recorded = node('tactical_symbols', '', {anonymous('IN')})
    local synthetic = capture().f14_nav_displays
    eq(synthetic.tid.mode, 'IN'); eq(synthetic.tid.alignment_visible, false)
    eq(synthetic.hsd.distance, '022. '); eq(synthetic.ecmd.wind_direction, '132')
    eq(synthetic.hsd.tas, '0297'); eq(synthetic.ecmd.gs, '0302')
    displays[6] = 'invalid indicator'; synthetic = capture().f14_nav_displays
    eq(synthetic.hsd.available, false); assert(synthetic.ecmd.available)
    recorded, displays = nil, nil
    local root = os.getenv('KIKI_TID_REPLAY_ROOT')
    if root then
        local cases = {
            {'741-slot-raw-1796391320/WPT2.raw', "LN 31@35.9'", "LE 34@30.4'"},
            {'741-caucasus-093102/wpt1-alt.raw', 'AL -0', ''},
            {'741-air-091216/wind-confirm-4.raw', 'GS 27', 'MD 135'},
            {'741-air-091216/gs-confirm-4.raw', 'GS 303', 'MC 33'},
        }
        for _, case in ipairs(cases) do
            local f = assert(io.open(root .. '/' .. case[1], 'rb'))
            recorded = f:read('*a'); f:close()
            tid = capture().f14_tid
            assert(tid.available, case[1]); eq(tid.left, case[2], case[1]); eq(tid.right, case[3], case[1])
        end
        local function sample(path, wanted)
            local journal = assert(io.open(path, 'rb'))
            local found
            while true do
                local header = journal:read('*l')
                if not header then break end
                local timestamp, indicator, size = header:match('^(%S+) (%S+) %S+ (%d+)$')
                assert(size, header)
                local frame = journal:read(tonumber(size)); assert(journal:read(1) == '\n')
                if timestamp == wanted and indicator == '4' then found = frame; break end
            end
            journal:close()
            return assert(found, 'recorded TID sample missing at ' .. wanted)
        end
        recorded = sample(assert(os.getenv('KIKI_TID_OWN_JOURNAL')), '534.227')
        local observed = capture()
        tid = observed.f14_tid; eq(tid.left, "LN 41@29.0'"); eq(tid.right, "LE 40@28.0'")
        assert(observed.f14_nav_displays.tid.available)
        eq(observed.f14_nav_displays.tid.mode, 'MV')
        eq(observed.f14_nav_displays.tid.alignment_visible, false)
        recorded = sample(assert(os.getenv('KIKI_TID_TRACK_JOURNAL')), '1301.245')
        tid = capture().f14_tid
        assert(tid.available and tid.track_br and tid.track_aspect)
        eq(tid.left, nil); eq(tid.right, nil); eq(tid.extra_right, nil)
        local function raw(path)
            local file = assert(io.open(root .. '/' .. path, 'rb'))
            local value = file:read('*a'); file:close(); return value
        end
        displays = { [6] = raw('741-air-091216/before-6.raw'), [7] = raw('741-air-091216/before-7.raw') }
        observed = capture().f14_nav_displays
        assert(observed.hsd.available and observed.ecmd.available)
        eq(observed.hsd.wind_direction, '132'); eq(observed.hsd.wind_speed, '027')
        eq(observed.hsd.tas, '0297'); eq(observed.hsd.gs, '0302')
        eq(observed.ecmd.wind_direction, '135'); eq(observed.ecmd.gs, '0302')
        for _, step in ipairs({{'dest1','035. '}, {'dest3','147. '}, {'return1','035. '}}) do
            local prefix = '741-air-091216/' .. step[1]
            displays = {[6] = raw(prefix .. '-6.raw'), [7] = raw(prefix .. '-7.raw')}
            observed = capture().f14_nav_displays
            for _, display in ipairs({observed.hsd, observed.ecmd}) do
                eq(display.distance_source, 'dest'); eq(display.distance, step[2])
            end
        end
        displays = { [6] = raw('741-marianas-modes-1796425675/wp1-6.raw'), [7] = raw('741-marianas-modes-1796425675/wp1-7.raw') }
        observed = capture().f14_nav_displays
        eq(observed.hsd.distance, '022. '); eq(observed.ecmd.distance, '022. '); eq(observed.hsd.distance_source, 'dest')
        displays = { [6] = raw('741-marianas-modes-1796425675/wp3-6.raw'), [7] = raw('741-marianas-modes-1796425675/wp3-7.raw') }
        observed = capture().f14_nav_displays
        eq(observed.hsd.distance, '026. '); eq(observed.ecmd.distance, '026. ')
        displays = { [6] = raw('741-marianas-modes-1796425675/tacan-6.raw'), [7] = raw('741-marianas-modes-1796425675/tacan-7.raw') }
        observed = capture().f14_nav_displays
        eq(observed.hsd.distance, '000.1'); eq(observed.ecmd.distance, '000.1'); eq(observed.ecmd.distance_source, 'tacan')
        eq(observed.hsd.tas, nil); eq(observed.ecmd.gs, nil)
    end
    recorded = nil
    for _, variant in ipairs({'F-14B', 'F-14A-135-GR', 'F-14A-135-GR-Early', 'f-14b'}) do
        h.env.LoGetSelfData = function() return {Name = variant} end
        assert(capture().f14_tid, variant)
    end
    local calls = 0
    h.env.list_indication = function(index)
        if index == 4 then calls = calls + 1 end
        error('unavailable')
    end
    local failed = capture(); tid = failed.f14_tid; eq(tid.available, false)
    eq(failed.f14_nav_displays.tid.available, false)
    eq(failed.f14_nav_displays.hsd.available, false); eq(failed.f14_nav_displays.ecmd.available, false)
    eq(calls, 2, 'one TID read per state frame')
    h.env.LoGetSelfData = function() return {Name = 'F-16C_50'} end
    eq(capture().f14_tid, nil)
    h.env.LuaExportStop(); h:closed()
end)

test('navigation route diagnostics are opt-in, permission-gated and do not invent cockpit labels', function()
    for _, tracing in ipairs({false, true}) do
        local h = exportBridge(nil, tracing)
        local routeCalls = 0
        h.env.LoIsOwnshipExportAllowed = function() return true end
        h.env.LoGetRoute = function()
            routeCalls = routeCalls + 1
            return {goto_point = 2, route = {{this_point_num = 2, point_action = 'Turning Point',
                world_point = {x = 123, y = 456, z = -789}}}}
        end
        h.env.LoLoCoordinatesToGeoCoordinates = function(x, z)
            eq(x, 123); eq(z, -789)
            return {latitude = 36.2, longitude = -115.0}
        end
        local peer = h:peer(activeCoreHello)
        h:frame()
        eq(routeCalls, tracing and 1 or 0)
        if tracing then
            local logs = table.concat(h.logs, '\n')
            assert(logs:find('navigation_point number=2', 1, true))
            assert(logs:find('latitude_deg=36.2', 1, true))
            assert(not logs:find('WAY PT', 1, true))
            h.env.LoIsOwnshipExportAllowed = function() return false end
            h.wall = h.wall + 3; h:frame()
            eq(routeCalls, 1)
            assert(table.concat(h.logs, '\n'):find('navigation_route status=restricted', 1, true))
        end
        for line in table.concat(peer.writes):gmatch('[^\n]+') do
            local capture = DcsJSON:decode(line)
            if capture.kind == 'references' then
                eq(capture.payload.available, false)
                eq(next(capture.payload.references), nil)
            end
        end
        h.env.LuaExportStop(); h:closed()
    end
end)

test('ownship capture uses DCS conversion and independently withdraws unavailable accessors', function()
    local h = exportBridge()
    local peer = h:peer(activeCoreHello)
    h.env.LoIsOwnshipExportAllowed = function() return true end
    h.env.LoGetSelfData = function() return {Position = {x = 123, y = 456, z = -789}} end
    h.env.LoCoordinatesToGeoCoordinates = function(x, z)
        eq(x, 123); eq(z, -789)
        return {latitude = 36.236738491, longitude = -115.034124567}
    end
    h.env.LoGetMagneticYaw = function() return -math.pi / 2 end
    local function capture()
        peer.writes = {}; h:frame(); h:frame()
        local latest
        for line in table.concat(peer.writes):gmatch('[^\n]+') do
            local value = DcsJSON:decode(line)
            if value.kind == 'state' then latest = value.payload end
        end
        return assert(latest)
    end
    local payload = capture()
    eq(payload.ownship_position.latitude_deg, 36.236738491)
    eq(payload.ownship_position.altitude_m, nil)
    assert(math.abs(payload.magnetic_yaw_rad + math.pi / 2) < 1e-12)
    -- The installed DCS Export.lua names the doubled-Lo accessor; keep the
    -- documented single-Lo alias compatible without assuming either exists.
    h.env.LoLoCoordinatesToGeoCoordinates = h.env.LoCoordinatesToGeoCoordinates
    h.env.LoCoordinatesToGeoCoordinates = function() error('wrong alias selected') end
    payload = capture(); eq(payload.ownship_position.latitude_deg, 36.236738491)
    h.env.LoLoCoordinatesToGeoCoordinates = nil
    h.env.LoCoordinatesToGeoCoordinates = function() error('unsupported') end
    payload = capture(); eq(payload.ownship_position, nil); assert(math.abs(payload.magnetic_yaw_rad + math.pi / 2) < 1e-12)
    h.env.LoGetMagneticYaw = function() return 0/0 end
    payload = capture(); eq(payload.magnetic_yaw_rad, nil)
    h.env.LoCoordinatesToGeoCoordinates = function() return {latitude = 91, longitude = 0} end
    payload = capture(); eq(payload.ownship_position, nil)
    h.env.LoIsOwnshipExportAllowed = function() return false end
    h.env.LoGetSelfData = function() error('must not provide new ownship data') end
    payload = capture(); eq(payload.ownship_position, nil); eq(payload.magnetic_yaw_rad, nil)
    h.env.LuaExportStop(); h:closed()
end)

test('export bridge survives an incompatible shared JSON module cache', function()
    for _, cached in ipairs({{}, true, {encode = function() end}}) do
        local h = exportBridge(cached)
        local core = h:peer(coreHello:gsub('core%-nonce', string.rep('a', 32)))
        h:frame()
        local wire = table.concat(core.writes)
        eq(h.jsonFileLoads, 1)
        assert(wire:find('"phase":"active"', 1, true))
        assert(wire:find('"kind":"state"', 1, true))
        assert(not wire:find('"type":"telemetry"', 1, true))
        assert(not core.closed)
        h.env.LuaExportStop(); h:closed()
    end
end)

test('bridge sends nothing until PeerHello and welcomes Core before registered state', function()
    local h = exportBridge(); local peer = h:peer()
    h:frame(); h:frame(); eq(#peer.writes, 0)
    peer.inputs = {activeCoreHello}; h:frame(); h:frame()
    local wire = table.concat(peer.writes)
    local welcome = DcsJSON:decode(wire:match('^[^\n]+'))
    eq(welcome.phase, 'active')
    assert(wire:find('"kind":"state"', 1, true))
    assert(not wire:find('"type":"telemetry"', 1, true))
    h.env.LuaExportStop(); h:closed()
end)

test('bridge challenged roles remain unknown and independent', function()
    local h = exportBridge(); local core = h:peer(coreHello); h:frame()
    local wire = table.concat(core.writes)
    assert(wire:find('"challenge":"core%-nonce"') and wire:find('"phase":"unknown"'))
    assert(wire:find('"epoch":null') and wire:find('"registrations":%[%]'))
    assert(not wire:find('"type":"telemetry"') and not wire:find('"kind":"state"'))
    local panelPeer = h:peer(panelHello); h:frame(); h:frame()
    wire = table.concat(panelPeer.writes)
    assert(wire:find('"owner_snapshot":null') and not wire:find('"type":"telemetry"'))
    assert(not core.closed)
    h:peer(coreHello); assert(core.closed); assert(not panelPeer.closed)
    h.env.LuaExportStop(); h:closed()
end)

test('bridge fragmented escaped identifiers survive partial socket writes', function()
    local h = exportBridge(); local peer = h:peer(); peer.limit = 7
    local hello = coreHello:gsub('core%-nonce', '\\u0063ore-\\ud83d\\ude80')
    for i = 1, #hello do peer.inputs = {hello:sub(i, i)}; h:frame() end
    for _ = 1, 150 do h:frame() end
    assert(not peer.closed)
    local wire = table.concat(peer.writes)
    assert(wire:find('"challenge":"core%-' .. string.char(240, 159, 154, 128) .. '"'))
    assert(wire:find('"phase":"unknown"'))
    h.env.LuaExportStop(); h:closed()
end)

test('bridge malformed hellos cannot replace the valid Core peer', function()
    local invalid = {
        (coreHello:gsub('"protocol":1', '"protocol":2')),
        (coreHello:gsub('"protocol":1', '"protocol":"1"')),
        (coreHello:gsub('"protocol":1', '"protocol":01')),
        (coreHello:gsub('"protocol":1', '"protocol":1e')),
        (coreHello:gsub('"role":"core"', '"role":"core","role":"core"')),
        (coreHello:gsub('"role":"core"', '"role":"other"')),
        (coreHello:gsub('"producer_id":null,', '')),
        (coreHello:gsub('"stream_id":null', '"stream_id":"x"')),
        (coreHello:gsub('core%-nonce', string.rep('x', 129))),
        (coreHello:gsub('core%-nonce', '\\ud800')),
        (coreHello:gsub('core%-nonce', string.char(192, 128))),
        (coreHello:gsub('"protocol":1', '"extra":null,"protocol":1')),
        (coreHello:gsub('}\n', ',}\n')),
        (coreHello:gsub('}\n', '}garbage\n')), '{bad}\n',
    }
    for _, input in ipairs(invalid) do
        local h = exportBridge(); local core = h:peer(coreHello)
        local other = h:peer(input); assert(other.closed, 'accepted malformed hello: ' .. input)
        assert(not core.closed); h.env.LuaExportStop(); h:closed()
    end
end)

test('bridge accepts valid integer-valued JSON version spellings', function()
    for _, spelling in ipairs({'1.0', '1e0', '0.1e1', '10e-1'}) do
        local h = exportBridge(); local peer = h:peer(coreHello:gsub('"protocol":1', '"protocol":' .. spelling))
        h:frame(); assert(not peer.closed, spelling)
        assert(table.concat(peer.writes):find('"phase":"unknown"'))
        h.env.LuaExportStop(); h:closed()
    end
end)

test('bridge wire limit includes newline and retained fragments', function()
    for _, size in ipairs({65536, 65537}) do
        local h = exportBridge(); local peer = h:peer()
        local frame = coreHello:sub(1, -2) .. string.rep(' ', size - #coreHello) .. '\n'
        eq(#frame, size)
        for i = 1, #frame, 4096 do
            if not peer.closed then peer.inputs = {frame:sub(i, i + 4095)}; h:frame() end
        end
        eq(peer.closed, size > 65536)
        h.env.LuaExportStop(); h:closed()
    end
end)

test('bridge queue overflow closes slow Core without blocking panel', function()
    local h = exportBridge(); local core = h:peer(activeCoreHello); core.blocked = true
    local panelPeer = h:peer(panelHello)
    h.env.LoGetPilotName = function() return string.rep('x', 63000) end
    for _ = 1, 7 do h:frame() end
    assert(core.closed, 'unsent queue exceeded bound'); assert(not panelPeer.closed)
    h.env.LuaExportStop(); h:closed()
end)

test('bridge peer count duplicate handshakes and replacement are bounded', function()
    local h = exportBridge(); local open = {}
    for i = 1, 66 do open[i] = h:peer() end
    assert(h:peer().closed)
    open[1].inputs = {coreHello .. coreHello}; h:frame(); assert(open[1].closed)
    h:load(kiki); h:closed()
end)

test('bridge read error revokes only the affected peer', function()
    local h = exportBridge(); local core = h:peer(coreHello); local panelPeer = h:peer(panelHello)
    function panelPeer:receive() return nil, 'closed', 'partial' end
    h:frame(); assert(panelPeer.closed); assert(not core.closed)
    h.env.LuaExportStop(); h:closed()
end)

local radioHello = panelHello:gsub('"producer_id":"panel"', '"producer_id":"kiki_panel_radio"')
local stateHello = panelHello:gsub('"producer_id":"panel"', '"producer_id":"kiki_panel_state"')
local function wireField(peer, field)
    return table.concat(peer.writes):match('"' .. field .. '":"([^"]+)"')
end

test('ordinary session survives reconnect and changes on observed restart', function()
    local h = exportBridge(); local first = h:peer(activeCoreHello); h:frame()
    local epoch = assert(wireField(first, 'epoch'))
    assert(table.concat(first.writes):find('"phase":"active"'))
    h.env.LuaExportStart(); h:frame(); eq(wireField(first, 'epoch'), epoch)
    local replacement = h:peer(activeCoreHello); h:frame()
    assert(first.closed); eq(wireField(replacement, 'epoch'), epoch)
    h.env.LuaExportStop(); h:closed()
    assert(table.concat(replacement.writes):find('"phase":"ended"'))
    h.env.LuaExportStart(); local restarted = h:peer(activeCoreHello); h:frame()
    assert(wireField(restarted, 'epoch') ~= epoch)
    h.env.LuaExportStop(); h:closed()
end)

test('radio registration survives observed seat invalidation while state registration closes', function()
    local h = exportBridge(); local core = h:peer(activeCoreHello)
    local radio = h:peer(radioHello); local state = h:peer(stateHello); h:frame()
    local epoch, registration = assert(wireField(radio, 'epoch')), assert(wireField(radio, 'registration_id'))
    assert(wireField(state, 'player_epoch'))
    assert(table.concat(radio.writes):find('"player_epoch":null'))
    h.seat = 1; h:frame()
    assert(state.closed); assert(not radio.closed); eq(wireField(radio, 'registration_id'), registration)
    local newState = h:peer(stateHello); h:frame()
    eq(wireField(newState, 'epoch'), epoch)
    assert(wireField(newState, 'registration_id') ~= wireField(state, 'registration_id'))
    assert(wireField(newState, 'player_epoch') ~= wireField(state, 'player_epoch'))
    assert(not core.closed)
    h.env.LuaExportStop(); h:closed()
end)

test('restored seat permission renews previously unknown cockpit registration', function()
    local h = exportBridge()
    h.env.Export.LoIsOwnshipExportAllowed = function() return false end
    h:peer(activeCoreHello)
    local state = h:peer(stateHello); h:frame()
    assert(not wireField(state, 'player_epoch'))
    h.env.Export.LoIsOwnshipExportAllowed = function() return true end
    h:frame(); assert(state.closed)
    local recovered = h:peer(stateHello); h:frame()
    assert(wireField(recovered, 'player_epoch'))
    h.env.LuaExportStop(); h:closed()
end)

test('compatibility commands keep their connection and never execute through the owner bridge', function()
    local h = exportBridge(); local core = h:peer(activeCoreHello)
    core.inputs = {'{"type":"ping","id":"probe"}\n'}; h:frame()
    assert(not core.closed); eq(h.calls, 0)
    core.inputs = {'{"type":"ping"}\n'}; h:frame(); assert(core.closed)
    h.env.LuaExportStop(); h:closed()
end)

test('relay admits exact registration and a reused stream gets a fresh registration', function()
    local h = exportBridge()
    local requireBefore = h.env.require
    h.env.require = function(name)
        if name == 'JSON' then return {decode = function(_, text) assert(text == '{}'); return {} end} end
        return requireBefore(name)
    end
    local core = h:peer(activeCoreHello); local radio = h:peer(radioHello); h:frame()
    local function capture(peer, registration)
        return '{"protocol":1,"producer_id":"kiki_panel_radio","registration_id":"' .. registration
            .. '","epoch":"' .. wireField(peer, 'epoch') .. '","stream_id":"stream","sequence":1,'
            .. '"player_epoch":null,"frame_id":null,"kind":"radio","payload":{}}\n'
    end
    local oldRegistration = assert(wireField(radio, 'registration_id'))
    radio.inputs = {capture(radio, oldRegistration)}; h:frame(); h:frame()
    assert(table.concat(core.writes):find('"kind":"radio"'))
    local replacement = h:peer(radioHello); h:frame()
    assert(radio.closed); assert(wireField(replacement, 'registration_id') ~= oldRegistration)
    replacement.inputs = {capture(replacement, oldRegistration)}; h:frame()
    assert(replacement.closed); assert(not core.closed)
    h.env.LuaExportStop(); h:closed()
end)

local function panelBridgeHarness(trace)
    local h = harness()
    h.trace = trace
    h.bridgeErrors = {}
    h.env.pcall = function(fn, ...)
        local result = {pcall(fn, ...)}
        if not result[1] then h.bridgeErrors[#h.bridgeErrors + 1] = tostring(result[2]) end
        return unpack(result)
    end
    local requireBefore, tcpBefore = h.env.require, h.socket.tcp
    h.env.require = function(name) if name == 'JSON' then return DcsJSON end; return requireBefore(name) end
    h.bridgeSockets, h.registrationCount = {}, 0
    h.socket.tcp = function()
        local peer = tcpBefore(); peer.writes = {}
        function peer:connect() return 1 end
        function peer:getpeername() return '127.0.0.1', 44100 end
        function peer:send(bytes, offset)
            assert(not self.closed)
            if self.blocked then return nil, 'timeout', 0 end
            if self.limit and #bytes > self.limit then
                self.writes[#self.writes + 1] = bytes:sub(1, self.limit)
                return nil, 'timeout', self.limit
            end
            self.writes[#self.writes + 1] = bytes:sub(offset or 1)
            for line in bytes:gmatch('[^\n]+') do
                if line:find('"role":"radio_panel"', 1, true) then
                    local producer = assert(line:match('"producer_id":"([^"]+)"'))
                    local challenge = assert(line:match('"challenge":"([^"]+)"'))
                    h.registrationCount = h.registrationCount + 1
                    local welcome = {protocol = 1, challenge = challenge, phase = 'active', epoch = 'observed-session',
                        registration_id = 'registration-' .. h.registrationCount, lifecycle_sequence = 1,
                        player_epoch = producer == 'kiki_panel_state' and 'current-player' or nil}
                    local body = DcsJSON:encode(welcome):sub(1, -2) .. ',"owner_snapshot":null'
                        .. (welcome.player_epoch and '' or ',"player_epoch":null') .. '}'
                    self.inputs[#self.inputs + 1] = body .. '\n'
                    self.producer, self.registration = producer, welcome.registration_id
                    h.bridgeSockets[producer] = self
                end
            end
            return #bytes
        end
        return peer
    end
    h.env.commById = {}
    return h
end


test('panel bridge captures radio across seats with the same mission registration', function()
    local h = panelBridgeHarness(); loadPanel(h); startPanel(h)
    h.wall = h.wall + 2; h:tick(); h:tick()
    local radio, state = assert(h.bridgeSockets.kiki_panel_radio), assert(h.bridgeSockets.kiki_panel_state)
    h.env.data.pComm = {}; local message = capturedMessage()
    h.model = 0
    h.env.Export.LoGetMissionStartTime = function() error('unavailable') end
    h.env.onMsgStart(message, {}, 'Before seat change')
    h:queue(); h.seat = 1
    h.model = 7
    h.env.onMsgStart(message, {}, 'After seat change')
    h.env.Export.LoGetModelTime = function() error('clock unavailable') end
    h.env.onMsgStart(message, {}, 'Clock unavailable')
    h.env.Export.LoGetModelTime = function() return h.model end
    h.model = 55
    eq(#h.env.vaicom.devicecontrol.queue, 0)
    assert(state.closed); assert(not radio.closed)
    h:tick()
    local wire = table.concat(radio.writes)
    local count = 0
    for line in wire:gmatch('[^\n]+') do
        if line:find('"kind":"radio"', 1, true) then
            count = count + 1
            local clock = DcsJSON:decode(line).game_time
            if count <= 2 then
                eq(clock.elapsed_s, count == 1 and 0 or 7)
                eq(clock.mission_start_s, nil)
            else
                eq(clock, nil); eq(DcsJSON:decode(line).payload.text, 'Clock unavailable')
            end
            assert(line:find('"registration_id":"' .. radio.registration .. '"', 1, true))
            assert(line:find('"epoch":"observed-session"', 1, true))
            assert(line:find('"player_epoch":null', 1, true))
        end
    end
    eq(count, 3, wire .. ' inputs=' .. #radio.inputs .. ' closed=' .. tostring(radio.closed) .. table.concat(h.bridgeErrors, '\n'))
    h.env.vaicom.init.stop(); h:closed()
end)

test('panel bridge stamps an entire state frame before collecting chunks', function()
    local h = panelBridgeHarness(); loadPanel(h); prepareState(h); startPanel(h)
    h.wall = h.wall + 2; h:tick(); h:tick()
    local state = assert(h.bridgeSockets.kiki_panel_state)
    h.env.Export.LoGetMissionStartTime = function() return 86399 end
    local captured = h.model + 2
    h.model = captured; h.env.vaicom.state.update.all()
    h.model = captured + 5; h.env.vaicom.state.sendupdateall(); h:tick()
    local count, frame = 0, nil
    for line in table.concat(state.writes):gmatch('[^\n]+') do
        if line:find('"kind":"state"', 1, true) then
            count = count + 1
            local identity = assert(line:match('"frame_id":"([^"]+)"'))
            frame = frame or identity; eq(identity, frame)
            local clock = DcsJSON:decode(line).game_time
            eq(clock.elapsed_s, captured); eq(clock.mission_start_s, 86399)
            assert(line:find('"registration_id":"' .. state.registration .. '"', 1, true))
            assert(line:find('"player_epoch":"current-player"', 1, true))
        end
    end
    eq(count, 11, table.concat(state.writes) .. ' inputs=' .. #state.inputs .. ' closed=' .. tostring(state.closed) .. table.concat(h.bridgeErrors, '\n'))
    h.env.vaicom.init.stop(); h:closed()
end)

local function collectState(h, briefing)
    h.env.DCS.getPlayerBriefing = function() return {descText = briefing} end
    h.env.vaicom.state.update.all()
    h.env.vaicom.state.availablerecipients.ATC = {{}}
    local values = {id = 42, missioncallsign = 'Fixture recipient', range = 100,
        pos = {x = 1, y = 2, z = 3}, displayname = 'Fixture recipient', coalition = 2,
        altfreq = 0, frequency = 250000000, modulation = 'AM', human = false, playerid = 0}
    for name, value in pairs(values) do
        local captured = value
        h.env.vaicom.properties[name] = function() return captured end
    end
end

local function registeredPanel(trace)
    local h = panelBridgeHarness(trace); loadPanel(h); prepareState(h); startPanel(h)
    h.wall = h.wall + 2; h:tick(); h:tick()
    return h, assert(h.bridgeSockets.kiki_panel_state)
end

test('missing player enumeration cannot certify an empty roster', function()
    for _,mode in ipairs({'empty', 'missing', 'nil'}) do
        local h = panelBridgeHarness(true); loadPanel(h)
        local allies = h.env.vaicom.get.missiondata.listby.Allies
        prepareState(h); startPanel(h)
        h.env.vaicom.get.missiondata.listby.Allies = allies
        h.env.data.pUnit.getCoalition = function() return 1 end
        if mode == 'empty' then h.env.coalition.getPlayers = function() return {} end end
        if mode == 'nil' then h.env.coalition.getPlayers = function() return nil end end
        h.wall = h.wall + 2; h:tick(); h:tick()
        local state = assert(h.bridgeSockets.kiki_panel_state)
        h.env.vaicom.state.update.all(); h.env.vaicom.state.sendupdateall(); h:tick()
        local chunk
        for line in table.concat(state.writes):gmatch('[^\n]+') do
            local frame = DcsJSON:decode(line)
            if frame.kind == 'state' and frame.payload.cid == 8 then chunk = frame.payload end
        end
        eq(assert(chunk).roster_count, mode == 'empty' and 0 or nil, mode)
        h.env.vaicom.init.stop(); h:closed()
    end
end)

test('an unreadable ATC frequency still contributes to the associated count', function()
    local h = panelBridgeHarness(true); loadPanel(h)
    local e = h.env
    local list = e.vaicom.get.missiondata.listby.ATC
    prepareState(h); startPanel(h)
    h.wall = h.wall + 2; h:tick(); h:tick()
    local state = assert(h.bridgeSockets.kiki_panel_state)
    local props = e.vaicom.properties
    local primary, alternates = props.frequency, props.altfreq
    collectState(h, 'Fixture')
    props.frequency, props.altfreq = primary, alternates
    local frequency
    local radio = {hasTransiver = function() return true end, countTransivers = function() return 2 end,
        getFrequency = function(_, index)
            if index == 1 then return 252000000 end
            return frequency
        end}
    local unit = {getCommunicator = function() return radio end}
    e.data.pUnit.getCoalition = function() return 1 end
    e.coalition.side = {NEUTRAL = 0}
    e.coalition.service = {ATC = 1}
    e.coalition.getServiceProviders = function(side) return side == 1 and {unit} or {} end
    e.vaicom.get.missiondata.listby.ATC = list
    for _,hz in ipairs({251000000, 0, 251000000}) do
        frequency = hz ~= 0 and hz or nil
        state.writes = {}
        e.vaicom.state.update.all(); e.vaicom.state.sendupdateall(); h:tick()
        local chunks = {}
        for line in table.concat(state.writes):gmatch('[^\n]+') do
            local frame = DcsJSON:decode(line)
            if frame.kind == 'state' then chunks[frame.payload.cid] = frame.payload end
        end
        eq(#chunks, 11)
        local row = chunks[5].availablerecipients.ATC[1]
        eq(tonumber(row.freq), hz)
        eq(row.altfreq[1], 252000000)
        eq(chunks[8].roster_count, 1)
    end
    e.vaicom.init.stop(); h:closed()
end)

test('associated roster count includes omitted entries and stays off legacy UDP', function()
    local h, state = registeredPanel(true)
    collectState(h, 'Fixture')
    h.env.vaicom.state.availablerecipients.ATC[50] = {}
    local legacy = {}
    function h.env.vaicom.sender:send(bytes) legacy[#legacy + 1] = bytes; return #bytes end
    h.env.vaicom.state.sendupdateall(); h:tick()
    local total
    for line in table.concat(state.writes):gmatch('[^\n]+') do
        local frame = DcsJSON:decode(line)
        if frame.kind == 'state' and frame.payload.cid == 8 then total = frame.payload.roster_count end
    end
    eq(total, 2)
    eq(DcsJSON:decode(legacy[8]).roster_count, nil)
    h.env.vaicom.init.stop(); h:closed()
end)

test('panel diagnostics identify frame and queue bounds without payload text', function()
    local h, state = registeredPanel(true)
    collectState(h, 'PRIVATE_BRIEFING' .. string.rep('x', 65536))
    h.env.vaicom.state.sendupdateall()
    assert(state.closed)
    local logs = table.concat(h.logs, '\n')
    assert(logs:find('reason=frame_bound cid=3 wire_bytes=', 1, true))
    assert(not logs:find('PRIVATE_BRIEFING', 1, true))
    assert(not logs:find('Fixture recipient', 1, true))
    h.env.vaicom.init.stop(); h:closed()

    h, state = registeredPanel(true); state.blocked = true
    for _ = 1, 6 do
        collectState(h, string.rep('x', 60000)); h.env.vaicom.state.sendupdateall()
    end
    assert(state.closed)
    assert(table.concat(h.logs, '\n'):match('reason=queue_bound cid=%d+ wire_bytes=%d+'))
    h.env.vaicom.init.stop(); h:closed()
end)

test('legacy state send failure is diagnosed and retains throwing behavior', function()
    for _, throws in ipairs({false, true}) do
        local h, state = registeredPanel(true)
        collectState(h, 'private mission text')
        function h.env.vaicom.sender:send()
            if throws then error('synthetic private send exception') end
            return nil, 'synthetic private send error'
        end
        local ok = pcall(h.env.vaicom.state.sendupdateall)
        assert(not ok)
        local logs = table.concat(h.logs, '\n')
        local reason = throws and 'exception' or 'returned_error'
        assert(logs:find('event=legacy_state_send', 1, true))
        assert(logs:find('reason=' .. reason .. ' cid=1 wire_bytes=', 1, true))
        assert(not logs:find('synthetic private', 1, true))
        -- The first associated chunk was queued before the unchanged legacy throw.
        assert(not state.closed); h:tick()
        h.env.vaicom.init.stop(); h:closed()
    end
end)

test('new panel failure diagnostics remain opt-in and tolerate a broken logger', function()
    for _, trace in ipairs({false, true}) do
        local h, state = registeredPanel(trace)
        h.traceThrows = true
        collectState(h, string.rep('x', 65536))
        assert(pcall(h.env.vaicom.state.sendupdateall))
        assert(state.closed)
        if not trace then eq(h.traceWrites, nil) end
        h.env.vaicom.init.stop(); h:closed()
    end
end)

test('Export diagnostics separate parser and issued-registration rejection', function()
    for _, malformed in ipairs({false, true}) do
        local h = exportBridge(nil, true); local core = h:peer(activeCoreHello)
        local state = h:peer(stateHello); h:frame()
        if malformed then state.inputs = {'{"private_mission_text":"do not log"}\n'}
        else
            state.inputs = {'{"protocol":1,"producer_id":"kiki_panel_state","stream_id":"stream",'
                .. '"registration_id":"wrong","epoch":"' .. wireField(state, 'epoch')
                .. '","sequence":1,"player_epoch":"' .. wireField(state, 'player_epoch')
                .. '","frame_id":"f","kind":"state","payload":{"cid":1}}\n'}
        end
        h:frame(); assert(state.closed); assert(not core.closed)
        local logs = table.concat(h.logs, '\n')
        assert(logs:find('reason=' .. (malformed and 'parse_field' or 'registration_mismatch'), 1, true))
        assert(not logs:find('private_mission_text', 1, true))
        h.env.LuaExportStop(); h:closed()
    end
end)

test('nonempty panel frames survive partial sends and actual Export admission', function()
    local h, state = registeredPanel(true)
    state.limit = 127
    local start = #state.writes
    collectState(h, 'Fixture briefing' .. string.rep('x', 60000)); h.env.vaicom.state.sendupdateall()
    for _ = 1, 700 do h:tick() end
    local lines = {}
    for i = start + 1, #state.writes do lines[#lines + 1] = state.writes[i] end
    local wire = table.concat(lines)
    local count = 0
    for line in wire:gmatch('[^\n]+') do
        local frame = DcsJSON:decode(line)
        if frame.kind == 'state' then
            count = count + 1
            if frame.payload.cid == 5 then eq(frame.payload.availablerecipients.ATC[1].id_, 42) end
        end
    end
    eq(count, 11); assert(not state.closed)
    h.env.vaicom.init.stop(); h:closed()

    -- Rebind the generated envelopes to an actual issued Export tuple. Payload
    -- bytes still come from the production panel serializer and DCS JSON codec.
    local owner = exportBridge(nil, true); local core = owner:peer(activeCoreHello)
    local peer = owner:peer(stateHello); owner:frame()
    local admitted = 0
    for line in wire:gmatch('[^\n]+') do
        local frame = DcsJSON:decode(line)
        if frame.kind == 'state' then
        frame.registration_id = wireField(peer, 'registration_id')
        frame.epoch = wireField(peer, 'epoch'); frame.player_epoch = wireField(peer, 'player_epoch')
        frame.stream_id = 'stream'
        local bytes = DcsJSON:encode(frame) .. '\n'
        for i = 1, #bytes, 127 do peer.inputs[#peer.inputs + 1] = bytes:sub(i, i + 126) end
        while #peer.inputs > 0 and not peer.closed do owner:frame() end
        assert(not peer.closed, 'production panel frame rejected at cid ' .. frame.payload.cid)
        admitted = admitted + 1
        end
    end
    eq(admitted, 11)
    local relayed = table.concat(core.writes)
    assert(relayed:find('Fixture recipient', 1, true))
    assert(not table.concat(owner.logs, '\n'):find('Fixture recipient', 1, true))
    assert(not core.closed)
    owner.env.LuaExportStop(); owner:closed()
end)

local function relayStateWire(owner, peer, wire)
    local count = 0
    for line in wire:gmatch('[^\n]+') do
        local frame = DcsJSON:decode(line)
        if frame.kind == 'state' then
            frame.registration_id = wireField(peer, 'registration_id')
            frame.epoch = wireField(peer, 'epoch'); frame.player_epoch = wireField(peer, 'player_epoch')
            frame.stream_id = 'stream'
            local bytes = DcsJSON:encode(frame) .. '\n'
            for i = 1, #bytes, 127 do peer.inputs[#peer.inputs + 1] = bytes:sub(i, i + 126) end
            while #peer.inputs > 0 and not peer.closed do owner:frame() end
            assert(not peer.closed, 'production panel frame rejected at cid ' .. frame.payload.cid)
            count = count + 1
        end
    end
    return count
end

test('associated state repairs malformed native UTF8 without changing legacy bytes', function()
    local replacement = string.char(239, 191, 189)
    local cases = {
        {'ASCII "quoted" \\ nul' .. string.char(0), nil, 0},
        {string.char(194, 128, 223, 191), nil, 0},
        {string.char(224, 160, 128, 237, 159, 191, 238, 128, 128), nil, 0},
        {string.char(240, 144, 128, 128, 244, 143, 191, 191), nil, 0},
        {string.char(233), replacement, 1},
        {string.char(128, 191), replacement:rep(2), 2},
        {string.char(192, 175), replacement:rep(2), 2},
        {string.char(194) .. 'X', replacement .. 'X', 1},
        {string.char(224, 128, 128), replacement:rep(3), 3},
        {string.char(237, 160, 128), replacement:rep(3), 3},
        {string.char(240, 128, 128, 128), replacement:rep(4), 4},
        {string.char(244, 144, 128, 128), replacement:rep(4), 4},
        {string.char(245, 128, 128, 128), replacement:rep(4), 4},
        {string.char(226, 130), replacement:rep(2), 2},
        {string.char(240, 159, 146), replacement:rep(3), 3},
        {string.char(254, 255), replacement:rep(2), 2},
        {string.char(195, 169, 255, 226, 130, 172), string.char(195, 169) .. replacement .. string.char(226, 130, 172), 1},
    }
    for _, case in ipairs(cases) do
        local input, expected, replaced = case[1], case[2] or case[1], case[3]
        local h, state = registeredPanel(true)
        collectState(h, 'Synthetic briefing')
        h.env.vaicom.properties.displayname = function() return input end
        local legacy = {}
        function h.env.vaicom.sender:send(bytes) legacy[#legacy + 1] = bytes; return #bytes end
        h.env.vaicom.state.sendupdateall(); h:tick()
        eq(#legacy, 11)
        local wire = table.concat(state.writes)
        for line in wire:gmatch('[^\n]+') do
            if line:find('"kind":"state"', 1, true) then
                local frame = DcsJSON:decode(line)
                local rawPayload = assert(line:match(',"payload":(.*)}$'))
                local original = DcsJSON:decode(legacy[frame.payload.cid])
                if frame.payload.cid == 5 then
                    eq(frame.payload.availablerecipients.ATC[1].fullname, expected)
                    eq(frame.payload.availablerecipients.ATC[1].id_, 42)
                    eq(original.availablerecipients.ATC[1].fullname, input)
                    if replaced == 0 then eq(rawPayload, legacy[5], 'valid JSON bytes changed') end
                elseif frame.payload.cid == 8 then
                    eq(frame.payload.roster_count, 1)
                    eq(original.roster_count, nil)
                else eq(rawPayload, legacy[frame.payload.cid], 'unaffected chunk bytes changed') end
            end
        end
        local logs = table.concat(h.logs, '\n')
        if replaced > 0 then
            assert(logs:find('state_utf8_replaced replaced_bytes=' .. replaced, 1, true))
        else assert(not logs:find('state_utf8_replaced', 1, true)) end
        h.env.vaicom.init.stop(); h:closed()

        local owner = exportBridge(nil, true); local core = owner:peer(activeCoreHello)
        local peer = owner:peer(stateHello); owner:frame()
        eq(relayStateWire(owner, peer, wire), 11)
        assert(not core.closed)
        owner.env.LuaExportStop(); owner:closed()
    end
end)

test('normalization expansion retains the existing final frame bound', function()
    local h, state = registeredPanel(true)
    collectState(h, string.char(233):rep(22000))
    local legacy = {}
    function h.env.vaicom.sender:send(bytes) legacy[#legacy + 1] = bytes; return #bytes end
    h.env.vaicom.state.sendupdateall()
    assert(#legacy[3] < 65536)
    assert(state.closed)
    local logs = table.concat(h.logs, '\n')
    assert(logs:find('state_utf8_replaced replaced_bytes=22000', 1, true))
    assert(logs:find('reason=frame_bound cid=3', 1, true))
    h.env.vaicom.init.stop(); h:closed()
end)

test('repaired state repeats on one binding and real seat changes still withdraw it', function()
    local h, state = registeredPanel(true)
    local owner = exportBridge(nil, true); local core = owner:peer(activeCoreHello)
    local peer = owner:peer(stateHello); owner:frame()
    local registration = wireField(peer, 'registration_id')
    local player = wireField(peer, 'player_epoch')
    local firstOldFrame
    for _ = 1, 3 do
        local start = #state.writes
        collectState(h, 'Synthetic briefing')
        h.env.vaicom.properties.displayname = function() return 'Synthetic' .. string.char(233) end
        h.env.vaicom.state.sendupdateall(); h:tick()
        local pieces = {}
        for i = start + 1, #state.writes do pieces[#pieces + 1] = state.writes[i] end
        eq(relayStateWire(owner, peer, table.concat(pieces)), 11)
        eq(wireField(peer, 'registration_id'), registration)
        eq(wireField(peer, 'player_epoch'), player)
        assert(not state.closed and not peer.closed and not core.closed)
    end
    for line in table.concat(core.writes):gmatch('[^\n]+') do
        if line:find('"kind":"state"', 1, true) then firstOldFrame = firstOldFrame or line end
    end
    assert(firstOldFrame)
    h.seat = 1; h:tick(); assert(state.closed)
    owner.seat = 1; owner:frame(); assert(peer.closed)
    local replacement = owner:peer(stateHello); owner:frame()
    assert(wireField(replacement, 'registration_id') ~= registration)
    assert(wireField(replacement, 'player_epoch') ~= player)
    replacement.inputs = {firstOldFrame .. '\n'}; owner:frame()
    assert(replacement.closed, 'old state tuple admitted after actual seat invalidation')
    assert(not core.closed)
    h.env.vaicom.init.stop(); h:closed()
    owner.env.LuaExportStop(); owner:closed()
end)

test('Export still rejects malformed UTF8 arriving from an unsanitized peer', function()
    local owner = exportBridge(nil, true); local core = owner:peer(activeCoreHello)
    local peer = owner:peer(stateHello); owner:frame()
    peer.inputs = {'{"protocol":1,"producer_id":"kiki_panel_state","stream_id":"stream",'
        .. '"registration_id":"' .. wireField(peer, 'registration_id') .. '","epoch":"' .. wireField(peer, 'epoch')
        .. '","sequence":1,"player_epoch":"' .. wireField(peer, 'player_epoch')
        .. '","frame_id":"f","kind":"state","payload":{"cid":5,"fullname":"' .. string.char(233) .. '"}}\n'}
    owner:frame(); assert(peer.closed); assert(not core.closed)
    assert(table.concat(owner.logs, '\n'):find('reason=parse_object', 1, true))
    owner.env.LuaExportStop(); owner:closed()
end)

test('panel navigation probe uses own coalition and actual terrain conversion only while permitted', function()
    local h = panelBridgeHarness()
    h.trace = true
    local bullseyeCalls, terrainCalls = 0, 0
    h.env.data.pUnit.getCoalition = function() return 2 end
    h.env.coalition.getMainRefPoint = function(side)
        eq(side, 2); bullseyeCalls = bullseyeCalls + 1
        return {x = 123, y = 0, z = -789}
    end
    h.env.Export.LoLoCoordinatesToGeoCoordinates = function(x, z)
        eq(x, 123); eq(z, -789)
        return {latitude = 36.2, longitude = -115.0}
    end
    local previousRequire = h.env.require
    h.env.require = function(name)
        if name == 'terrain' then return {
            GetTerrainConfig = function(key)
                eq(key, 'Airdromes'); terrainCalls = terrainCalls + 1
                return {[1] = {reference_point = {x = 12, y = 34}}}
            end,
            convertMetersToLatLon = function(x, y) eq(x, 12); eq(y, 34); return 41.0, 44.0 end
        } end
        return previousRequire(name)
    end
    loadPanel(h); startPanel(h)
    eq(bullseyeCalls, 1); eq(terrainCalls, 1)
    local logs = table.concat(h.logs, '\n')
    assert(logs:find('navigation_bullseye status=observed side=2', 1, true))
    assert(logs:find('navigation_airfield id=1 x=12 y=34 latitude_deg=41', 1, true))
    h.env.Export.LoIsOwnshipExportAllowed = function() return false end
    h.wall = h.wall + 3; h:tick()
    eq(bullseyeCalls, 1); eq(terrainCalls, 1)
    h.env.vaicom.init.stop(); h:closed()
end)

local function referenceMessages(peer)
    local messages = {}
    for line in table.concat(peer.writes):gmatch('[^\n]+') do
        if line:find('"kind":"references"', 1, true) then
            assert(#line + 1 <= 65536)
            messages[#messages + 1] = {frame = DcsJSON:decode(line), wire = line}
        end
    end
    return messages
end

test('export clock failures preserve telemetry and references use their own observations', function()
    local h = exportBridge()
    local elapsed = 0
    h.env.LoGetModelTime = function() local at = elapsed; elapsed = elapsed + 1; return at end
    h.env.LoGetMissionStartTime = function() return 86399 end
    local core = h:peer(activeCoreHello); h:frame(); h:frame()
    local sample, reference
    for line in table.concat(core.writes):gmatch('[^\n]+') do
        local frame = DcsJSON:decode(line)
        if frame.kind == 'state' and not sample then sample = frame end
        if frame.kind == 'references' then reference = frame end
    end
    eq(sample.payload.seat_index, 0)
    eq(sample.game_time.elapsed_s, sample.payload.model_time_s)
    eq(sample.game_time.mission_start_s, 86399)
    assert(reference.game_time.elapsed_s > sample.game_time.elapsed_s)
    h.env.LoGetModelTime = function() error('unavailable') end
    core.writes = {}; h:frame(); h:frame()
    local observed
    for line in table.concat(core.writes):gmatch('[^\n]+') do
        local frame = DcsJSON:decode(line)
        if frame.kind == 'state' and frame.game_time == nil then observed = frame end
    end
    eq(observed.payload.indicated_airspeed_kt, 0); eq(observed.payload.mission_start_s, 86399)
    h.env.LuaExportStop(); h:closed()
end)

test('route publication is explicitly unavailable even when raw candidates exist', function()
    local h = exportBridge()
    h.env.LoGetRoute = function() return {route = {{this_point_num = 1}}} end
    local core = h:peer(activeCoreHello); h:frame(); h:frame()
    local rows = referenceMessages(core)
    eq(#rows, 1)
    local frame = rows[1].frame
    eq(frame.payload.source, 'ownship_route'); eq(frame.payload.available, false)
    eq(#frame.payload.references, 0); eq(frame.payload.omitted_count, 0)
    assert(frame.player_epoch); assert(rows[1].wire:find('"frame_id":null', 1, true))
    assert(frame.payload.limitations[1]:find('unqualified', 1, true))
    navigationWire[#navigationWire + 1] = rows[1].wire
    h.env.LuaExportStop(); h:closed()
end)

test('panel references use actual own-coalition and terrain coordinates with strict nullable altitude', function()
    local h, state = registeredPanel(false)
    h:tick()
    state.writes = {}
    local bullCalls, fieldCalls = 0, 0
    h.env.data.pUnit.getCoalition = function() return 2 end
    h.env.coalition.getMainRefPoint = function(side)
        eq(side, 2); bullCalls = bullCalls + 1; return {x = 123, z = -789}
    end
    h.env.Export.LoLoCoordinatesToGeoCoordinates = function(x, z)
        eq(x, 123); eq(z, -789); return {latitude = 36.2, longitude = -115.0}
    end
    local previousRequire = h.env.require
    h.env.require = function(name)
        if name == 'terrain' then return {
            GetTerrainConfig = function(key)
                eq(key, 'Airdromes'); fieldCalls = fieldCalls + 1
                return {[12] = {names = {en = 'Field "A"'}, reference_point = {x = 12, y = 34}},
                    [13] = {reference_point = {x = 13, y = 34}},
                    [14] = {display_name = string.char(233), reference_point = {x = 14, y = 34}}}
            end,
            convertMetersToLatLon = function(x, y) eq(y, 34); return x == 13 and 91 or 36.25, -115.13 end,
        } end
        return previousRequire(name)
    end
    h.wall = h.wall + 3; h:tick(); h:tick()
    local rows = referenceMessages(state); eq(#rows, 3)
    local bull, fields = rows[1].frame.payload, rows[2].frame.payload
    eq(bull.source, 'own_coalition_bullseye'); eq(bull.available, true)
    eq(bull.references[1].id, 'bullseye:2'); eq(bull.references[1].position.latitude_deg, 36.2)
    eq(fields.source, 'terrain_airfield'); eq(fields.available, true)
    eq(#fields.references, 2); eq(fields.omitted_count, 1)
    eq(fields.references[1].id, 'airfield:12'); eq(fields.references[1].label, 'Field "A"')
    eq(fields.references[1].position.longitude_deg, -115.13)
    eq(fields.references[2].label, string.char(239, 191, 189))
    for _, row in ipairs({rows[1], rows[2]}) do
        assert(row.wire:find('"altitude_m":null', 1, true)); assert(row.wire:find('"frame_id":null', 1, true))
        navigationWire[#navigationWire + 1] = row.wire
    end
    h:tick(); eq(bullCalls, 1); eq(fieldCalls, 1)
    h.env.Export.LoIsOwnshipExportAllowed = function() return false end
    state.writes = {}; h.wall = h.wall + 3; h:tick(); h:tick()
    local restricted = referenceMessages(state); eq(#restricted, 0)
    assert(state.closed, 'permission loss must revoke the cockpit producer before more references')
    eq(bullCalls, 1); eq(fieldCalls, 1)
    h.env.vaicom.init.stop(); h:closed()
end)

test('airfield publications bound scan and escaped wire bytes without inventing omitted coordinates', function()
    local h, state = registeredPanel(false); h:tick(); state.writes = {}
    local fields = {}
    for i = 1, 140 do fields[i] = {display_name = string.rep('"', 128), reference_point = {x = i, y = 1}} end
    local calls, previousRequire = 0, h.env.require
    h.env.require = function(name)
        if name == 'terrain' then return {GetTerrainConfig = function() return fields end,
            convertMetersToLatLon = function() calls = calls + 1; return 36.2, -115.0 end} end
        return previousRequire(name)
    end
    h.wall = h.wall + 3; h:tick(); h:tick()
    local rows = referenceMessages(state); eq(#rows, 3)
    local payload = rows[2].frame.payload
    assert(payload.available); assert(calls <= 128); assert(#payload.references <= 128)
    assert(payload.omitted_count > 1, 'escaped byte cap should omit additional complete rows')
    assert(#rows[2].wire < 49000)
    assert(payload.limitations[2]:find('lower bound', 1, true))
    h.env.vaicom.init.stop(); h:closed()
end)

test('panel publishes only the player F-14 group mission plan with explicit uncertain slots', function()
    local h, state = registeredPanel(false)
    local group = {name = 'Elvis5', groupId = 409, units = {{name = 'Elvis54', type = 'F-14B', unitId = 1028}},
        route = {points = {
            [1] = {type = 'TakeOffParking', linkUnit = 71, x = -382463.2727335, y = 529320.44802316},
            [2] = {type = 'Turning Point', x = -170064.02875838, y = 468115.52089111, alt = 5000, alt_type = 'BARO'},
        }}, NavTargetPoints = {
            {text_comment = 'FP', x = -194405.342899, y = 497536.99276183},
            {text_comment = 'IP', x = -330026.18280698, y = 60423.351963669},
            {text_comment = 'ST', x = -332400.00617041, y = 60476.103593967},
            {text_comment = 'DP', x = -335037.58768533, y = 60370.60033337},
            {text_comment = 'HA', x = -337809.33264336, y = 60365.341889107},
        }}
    local player = h.env.data.pUnit
    player.getName = function() return 'Elvis54' end
    player.getTypeName = function() return 'F-14B' end
    player.getCoalition = function() return 2 end
    player.getID = function() return 1028 end
    player.getGroup = function() return {getName = function() return 'Elvis5' end, getID = function() return 409 end} end
    h.env.env = {mission = {coalition = {blue = {country = {{plane = {group = {group}}}}}}}}
    -- The coordinate lookup reproduces the independently converted Elvis54
    -- mission inputs recorded in the native investigation.
    local geographic = {
        [-382463.2727335] = {529320.44802316, 41.44567185859097, 40.52538563938025},
        [-170064.02875838] = {468115.52089111, 43.39016186268995, 40.00763500450561},
        [-194405.342899] = {497536.99276183, 43.15001575699043, 40.34166748637277},
        [-330026.18280698] = {60423.351963669, 42.14860089788805, 34.935708737907596},
        [-332400.00617041] = {60476.103593967, 42.12722263317511, 34.935695733164046},
        [-335037.58768533] = {60370.60033337, 42.10350237470956, 34.933697865198546},
        [-337809.33264336] = {60365.341889107, 42.07855389592842, 34.93287640539043},
    }
    local function convert(x, y)
        local geo = assert(geographic[x]); eq(geo[1], y)
        return {latitude = geo[2], longitude = geo[3]}
    end
    h.env.Export.LoLoCoordinatesToGeoCoordinates = convert
    local function plan()
        state.writes = {}; h.wall = h.wall + 3; h:tick(); h:tick()
        local rows = referenceMessages(state)
        for i = #rows, 1, -1 do
            local item = rows[i]
            if item.frame.payload.source == 'f14_mission_plan' then
                assert(item.frame.player_epoch); return item.frame.payload, item.wire
            end
        end
        error('mission plan publication missing')
    end
    local payload, wire = plan()
    assert(payload.available, table.concat(h.bridgeErrors, '\n')); eq(#payload.slots, 7); eq(#payload.unknown_slots, 0)
    local fixturePath = os.getenv('KIKI_F14_PLAN_FIXTURE')
    if fixturePath then
        local file = assert(io.open(fixturePath, 'wb')); file:write(wire, '\n'); file:close()
    end
    local bySlot = {}; for _, row in ipairs(payload.slots) do bySlot[row.slot] = row end
    local fixture = assert(io.open('contracts/fixtures/f14-elvis54-panel-plan.json', 'rb'))
    local fixtureFrame = DcsJSON:decode(fixture:read('*a')); fixture:close()
    eq(fixtureFrame.payload.source, payload.source); eq(#fixtureFrame.payload.slots, #payload.slots)
    eq(#fixtureFrame.payload.unknown_slots, #payload.unknown_slots)
    for _, row in ipairs(fixtureFrame.payload.slots) do
        local actual = assert(bySlot[row.slot], row.slot)
        eq(actual.latitude_deg, row.latitude_deg); eq(actual.longitude_deg, row.longitude_deg)
        eq(actual.planned_altitude_m, row.planned_altitude_m)
        eq(actual.provenance.kind, row.provenance.kind); eq(actual.provenance.index, row.provenance.index)
        eq(actual.provenance.point_type, row.provenance.point_type)
        eq(actual.provenance.text_comment, row.provenance.text_comment)
        eq(actual.provenance.alt_type, row.provenance.alt_type)
    end
    eq(bySlot['WAY PT 1'].provenance.index, 2)
    eq(bySlot['WAY PT 1'].provenance.point_type, 'Turning Point')
    eq(bySlot['WAY PT 1'].planned_altitude_m, 5000); eq(bySlot['WAY PT 1'].provenance.alt_type, 'BARO')
    assert(math.abs(bySlot['WAY PT 1'].latitude_deg - geographic[-170064.02875838][2]) < 1e-10)
    eq(bySlot.HB.provenance.kind, 'route_candidate'); eq(bySlot.HB.provenance.index, 1)
    for _, slot in ipairs({'FP', 'IP', 'DP', 'HA', 'ST'}) do
        eq(bySlot[slot].provenance.text_comment, slot)
        local found; for _, point in ipairs(group.NavTargetPoints) do if point.text_comment == slot then found = point end end
        assert(math.abs(bySlot[slot].latitude_deg - geographic[found.x][2]) < 1e-10)
        assert(math.abs(bySlot[slot].longitude_deg - geographic[found.x][3]) < 1e-10)
    end
    -- Nevada ground starts have three turning points following the departure.
    local turning = group.route.points[2]
    group.route.points[3], group.route.points[4] = turning, turning
    for _, departure in ipairs({'TakeOffGroundHot', 'TakeOffGround', 'TakeOffParkingHot', 'TakeOff'}) do
        group.route.points[1].type = departure
        local observed = {}
        for _, row in ipairs(plan().slots) do observed[row.slot] = row end
        for i = 1, 3 do eq(observed['WAY PT ' .. i].provenance.index, i + 1) end
    end
    group.route.points[3], group.route.points[4] = nil, nil
    local requireWithoutStations = h.env.require
    h.env.require = function(name)
        if name == 'terrain' then return {getBeacons = function() return {
            {type = 4, callsign = 'UAM', channel = 54, positionGeo = {latitude = 13.591233, longitude = 144.946600},
                position = {11615.371094, 179.119533, 16240.750977}},
            {type = 5, callsign = 'ABC', channel = 54, modeChannel = 'Y', positionGeo = {latitude = 1, longitude = 2}},
            {type = 8, callsign = 'SN', channel = 1},
        } end} end
        return requireWithoutStations(name)
    end
    local stations = assert(plan().fixed_beacons)
    eq(#stations, 2)
    local byBand = {}; for _, v in ipairs(stations) do byBand[v.band] = v end
    eq(byBand.X.identifier, 'UAM'); eq(byBand.X.antenna_elevation_m, 179.119533)
    eq(byBand.Y.identifier, 'ABC'); eq(byBand.Y.antenna_elevation_m, nil)
    h.env.require = requireWithoutStations
    group.route.points[1].type = 'Turning Point'
    payload = plan(); assert(payload.available); eq(#payload.slots, 5); eq(#payload.unknown_slots, 4)
    group.route.points[1].type = 'TakeOffParking'
    group.NavTargetPoints[6] = group.NavTargetPoints[1]
    payload = plan(); eq(payload.available, false); eq(#payload.slots, 0); eq(#payload.unknown_slots, 0)
    group.NavTargetPoints[6] = nil
    h.env.Export.LoLoCoordinatesToGeoCoordinates = function(x, y)
        if x == -194405.342899 then error('FP conversion failure') end
        return convert(x, y)
    end
    payload = plan(); assert(payload.available); eq(#payload.slots, 6); eq(#payload.unknown_slots, 1)
    eq(payload.unknown_slots[1], 'FP')
    group.route.points = {}
    payload = plan(); assert(payload.available); eq(#payload.slots, 4); eq(#payload.unknown_slots, 5)
    group.groupId = 410
    payload = plan(); eq(payload.available, false)
    group.groupId = 409; group.units[1].unitId = 1029
    payload = plan(); eq(payload.available, false)
    group.units[1].unitId = 1028
    player.getID = function() return '1028' end
    payload = plan(); assert(payload.available)
    player.getID = nil
    player.getGroup = function() return {getName = function() return 'Elvis5' end} end
    payload = plan(); assert(payload.available)
    player.getName = function() return 'Other' end
    payload = plan(); eq(payload.available, false)
    h.env.vaicom.init.stop(); h:closed()
end)

test('Export relays reference captures only on the exact issued state tuple and null frame', function()
    for _, producer in ipairs({'kiki_panel_state', 'kiki_panel_radio'}) do
        local h = exportBridge(); local core = h:peer(activeCoreHello)
        local peer = h:peer(producer == 'kiki_panel_state' and stateHello or radioHello); h:frame()
        local bytes = '{"protocol":1,"producer_id":"' .. producer .. '","registration_id":"' .. wireField(peer, 'registration_id')
            .. '","epoch":"' .. wireField(peer, 'epoch') .. '","stream_id":"stream","sequence":1,"player_epoch":'
            .. (producer == 'kiki_panel_state' and '"' .. wireField(peer, 'player_epoch') .. '"' or 'null')
            .. ',"frame_id":null,"kind":"references","payload":{"source":"terrain_airfield","available":false,"references":[],"omitted_count":0,"limitations":[]}}\n'
        peer.inputs = {bytes}; h:frame(); h:frame()
        eq(not peer.closed, producer == 'kiki_panel_state')
        if not peer.closed then
            assert(table.concat(core.writes):find(bytes, 1, true))
            peer.inputs = {bytes:gsub('"frame_id":null', '"frame_id":"bad"')}; h:frame(); assert(peer.closed)
        end
        h.env.LuaExportStop(); h:closed()
    end
end)

-- Optional local interop evidence: these bytes come from production serializers
-- using the actual native JSON codec, for independent Rust boundary replay.
local navigationPath = os.getenv('KIKI_NAV_PUBLICATION_WIRE')
if navigationPath and failures == 0 then
    local file = assert(io.open(navigationPath, 'wb'))
    file:write(table.concat(navigationWire, '\n') .. '\n'); file:close()
end
print(string.format('%d passed; %d failed', passed, failures))
os.exit(failures == 0 and 0 or 1)
