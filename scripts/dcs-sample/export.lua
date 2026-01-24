local Tacviewlfs=require('lfs');dofile(Tacviewlfs.writedir()..'Scripts/TacviewGameExport.lua')
--[[ VAICOM BEGIN EXPORT BLOCK ]]
-- Load VAICOMPRO Export Script Safely
local lfs_status, lfs = pcall(require, 'lfs')
if lfs_status and lfs and type(lfs.writedir) == "function" then
    local exportPath = lfs.writedir() .. [[Scripts\VAICOMPRO\VAICOMPRO.export.lua]]
    local export_status, err = pcall(dofile, exportPath)
    if not export_status then
        log.write("VAICOM", log.ERROR, "Failed to execute VAICOMPRO.export.lua: " .. tostring(err))
    end
else
    log.write("VAICOM", log.ERROR, "Failed to load LuaFileSystem or invalid lfs.writedir()")
end
--[[ VAICOM END EXPORT BLOCK ]]

--[[ JARVIS BEGIN EXPORT BLOCK ]]
local lfs_status, lfs = pcall(require, 'lfs')
if lfs_status and lfs and type(lfs.writedir) == "function" then
    local exportPath = lfs.writedir() .. [[Scripts\Jarvis\Jarvis.lua]]
    local export_status, err = pcall(dofile, exportPath)
    if not export_status then
        log.write("JARVIS", log.ERROR, "Failed to execute Jarvis.lua: " .. tostring(err))
    end
else
    log.write("JARVIS", log.ERROR, "Failed to load LuaFileSystem")
end
--[[ JARVIS END EXPORT BLOCK ]]

pcall(function() local dcsSr=require('lfs');dofile(dcsSr.writedir()..[[Mods\Services\DCS-SRS\Scripts\DCS-SimpleRadioStandalone.lua]]); end,nil)


dofile(lfs.writedir() .. [[Scripts\DCS-BIOS\BIOS.lua]])
--[[RKAPPS_REFERENCE]]dofile("C:\\Users\\ryumi\\LocalPrograms\\SimHaptic/Plugins\\DCS\\rkApps_Export.lua")
--[[SIMHAPTIC_AUTOSTART]]os.execute('start "" "C:\\Users\\ryumi\\LocalPrograms\\SimHaptic\\SimHaptic.exe"')
--[[DCREALISTIC_AUTOSTART]]os.execute('start "" "C:\\Users\\ryumi\\LocalPrograms\\DCRealistic\\DCRealistic.exe"')
