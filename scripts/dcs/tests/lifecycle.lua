-- Run from the repository root with Lua 5.1: lua scripts/dcs/tests/lifecycle.lua
local failures, passed = 0, 0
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
            s[name] = function(self) assert(not self.closed); return operation(name) end
        end
        function s:close()
            self.closed = true
            self.closeCount = (self.closeCount or 0) + 1
            if h.closeThrows then error('injected close throw') end
            if h.closeFails then return nil, 'injected close return' end
            return 1
        end
        function s:receive() assert(not self.closed); return table.remove(self.inputs, 1), 'timeout' end
        function s:send(payload) assert(not self.closed); h.sends = h.sends + 1; self.last = payload; return 1 end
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
    e.log = {INFO = 1, WARNING = 2, ERROR = 3, write = function(_, _, message) h.logs[#h.logs + 1] = message end}
    e.require = function(name)
        if name == 'socket' then return h.socket end
        if name == 'JSON' then return {encode = function() return '{}' end} end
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
    e.DCS = {getMissionOptions = function() return {difficulty = {}} end, getVersion = function() return {1} end}
    e.coalition = {side = {NEUTRAL = 0}}
    e.Export = {LoGetModelTime = function() return h.model end}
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
        h.client = h.socket.tcp(); h.wall = h.wall + 1; h.env.LuaExportAfterNextFrame()
        h.env.LuaExportStop(); h:closed()
    end
    eq(starts, 2); eq(stops, 2); eq(caps, 2); assert(h.sends >= 4)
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
        if path == panel then startPanel(h) else h.env.LuaExportStart() end
        h.closeFails = true
        if path == panel then h.env.vaicom.init.stop() else h.env.LuaExportStop() end
        assert(table.concat(h.logs, '\n'):find('injected close return', 1, true), 'missing close failure: ' .. path)
        h:closed()
    end
end)
print(string.format('%d passed; %d failed', passed, failures))
os.exit(failures == 0 and 0 or 1)
