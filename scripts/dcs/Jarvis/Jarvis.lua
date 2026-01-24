-- Jarvis Export Module
-- Install: Copy Jarvis folder to Scripts/Jarvis/
-- Add to Export.lua: dofile(lfs.writedir()..[[Scripts\Jarvis\Jarvis.lua]])

local jarvisSim = {}

jarvisSim.initialized = false
jarvisSim.messageQueue = {}

local function getBridge()
    return _G.JarvisBridge
end

local function logInfo(msg)
    if log and log.write then
        log.write("JARVIS", log.INFO, msg)
    end
end

local function logError(msg)
    if log and log.write then
        log.write("JARVIS", log.ERROR, msg)
    end
end

local messageEventHandler = {
    onEvent = function(self, event)
        if event.id == world.event.S_EVENT_MESSAGE then
            local sender = nil
            if event.initiator then
                local ok, name = pcall(event.initiator.getName, event.initiator)
                if ok then sender = name end
            end
            
            table.insert(jarvisSim.messageQueue, {
                text = event.text or "",
                sender = sender,
                timestamp = timer and timer.getTime() or 0,
                message_type = "radio"
            })
        end
    end
}

jarvisSim.insert = {
    Start = function(self)
        local ok, err = pcall(function()
            world.addEventHandler(messageEventHandler)
        end)
        
        if ok then
            logInfo("Message event handler registered")
            jarvisSim.initialized = true
        else
            logError("Failed to register message handler: " .. tostring(err))
        end
    end,

    BeforeNextFrame = function(self)
        if #jarvisSim.messageQueue == 0 then return end
        
        local bridge = getBridge()
        if not bridge or not bridge.queueMessage then return end
        
        for _, msg in ipairs(jarvisSim.messageQueue) do
            bridge.queueMessage(msg.text, msg.sender, msg.message_type, nil)
        end
        jarvisSim.messageQueue = {}
    end,

    AfterNextFrame = function(self)
    end,

    Stop = function(self)
        logInfo("Export module stopping")
        jarvisSim.initialized = false
        jarvisSim.messageQueue = {}
    end
}

local function append_export_hook(hook_name, fn)
    local existing = _G[hook_name]
    _G[hook_name] = function(...)
        fn(jarvisSim.insert)
        if existing then existing(...) end
    end
end

append_export_hook("LuaExportStart", function(self) self:Start() end)
append_export_hook("LuaExportBeforeNextFrame", function(self) self:BeforeNextFrame() end)
append_export_hook("LuaExportAfterNextFrame", function(self) self:AfterNextFrame() end)
append_export_hook("LuaExportStop", function(self) self:Stop() end)
