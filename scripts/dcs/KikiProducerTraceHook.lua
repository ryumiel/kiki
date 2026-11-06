-- Optional, manual-install diagnostic hook. Never issues association tokens.
-- Install/rollback: docs/tools/vaicom-live-test.md#producer-association-recording
local enabled = false
pcall(function()
    local marker = io.open(lfs.writedir() .. 'Scripts/KikiProducerTrace.enabled', 'r')
    if marker then marker:close(); enabled = true end
end)
if not enabled then return end

local sequence = 0
local function trace(event, player)
    if sequence >= 2000 then return end
    sequence = sequence + 1
    pcall(function()
        local localPlayer = 'unknown'
        if player ~= nil and net and net.get_my_player_id then
            local id = net.get_my_player_id()
            if id ~= nil then localPlayer = tostring(id == player) end
        end
        if sequence == 2000 then event = 'trace_limit_reached' end
        log.write('KIKI_PRODUCER_TRACE', log.INFO,
            'hook seq=' .. sequence .. ' event=' .. event .. ' local_player=' .. localPlayer)
    end)
end

local callbacks = {
    onSimulationStart = function() trace('simulation_start') end,
    onSimulationStop = function() trace('simulation_stop') end,
    onNetMissionChanged = function() trace('net_mission_changed') end,
    onPlayerChangeSlot = function(id) trace('player_change_slot', id) end,
    onPlayerStart = function(id) trace('player_start', id) end,
    onPlayerStop = function(id) trace('player_stop', id) end,
}
-- Return no filter decisions; leave slot admission and other owners unchanged.
local ok = pcall(function() DCS.setUserCallbacks(callbacks) end)
trace(ok and 'hook_registered' or 'hook_registration_failed')
