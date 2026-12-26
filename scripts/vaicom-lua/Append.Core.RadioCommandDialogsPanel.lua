-- VAICOM PRO server-side script
-- RadioCommandDialogsPanel.lua (append)
-- www.vaicompro.com

base.package.path  = base.package.path..";.\\LuaSocket\\?.lua;"
base.package.cpath = base.package.cpath..";.\\LuaSocket\\?.dll;"

local	socket 		= base.require('socket')
local 	JSON    	= base.require('JSON')
local 	dcsoptions 	= base.require('optionsEditor')
local   Gui         = base.require('dxgui')

-- One immutable callback owner per installation. These are local generations,
-- never evidence of a DCS mission/player association.
base.KikiPanelTraceState = base.KikiPanelTraceState or { sequence = 0, generation = 0 }
local traceState = base.KikiPanelTraceState
local traceEnabled = false
base.pcall(function()
	local marker = base.io.open(base.lfs.writedir() .. 'Scripts/KikiProducerTrace.enabled', 'r')
	if marker then marker:close(); traceEnabled = true end
end)
local function readSeconds(getter)
	local ok, seconds = base.pcall(getter)
	if ok and base.type(seconds) == 'number' and seconds >= 0 and seconds < base.math.huge then return seconds end
end

local function captureGameTime()
	local api = base.Export
	local elapsed = api and readSeconds(api.LoGetModelTime)
	local start = api and readSeconds(api.LoGetMissionStartTime)
	return elapsed and {elapsed_s = elapsed, mission_start_s = start}, start
end

local function producerTrace(event, generation)
	if not traceEnabled or traceState.sequence >= 2000 then return end
	traceState.sequence = traceState.sequence + 1
	base.pcall(function()
		if traceState.sequence == 2000 then event = 'trace_limit_reached' end
		base.log.write('KIKI_PRODUCER_TRACE', base.log.INFO,
			'panel seq=' .. traceState.sequence .. ' generation=' .. (generation or 0) .. ' event=' .. event
			.. ' model_time=' .. base.tostring(base.Export.LoGetModelTime and base.Export.LoGetModelTime() or 'unknown'))
	end)
end
local radioGeneration
local invalidateCockpit, captureRadio, beginStateFrame, sendStateChunk
local pumpBridges, closeBridges, closeStateBridge
local function revokeRadioCallbacks(reason)
	if radioGeneration and not radioGeneration.revoked then
		radioGeneration.revoked = true
		producerTrace(reason, radioGeneration.id)
	end
end

local seatObservation = { initialized = false, revision = 0 }
local function readPlayerSeat()
	local api = base.Export
	if not api or base.type(api.LoGetPlayerSeat) ~= 'function' then return nil, 'unsupported' end
	if base.type(api.LoIsOwnshipExportAllowed) ~= 'function' then return nil, 'permission_unknown' end
	local permitted, allowed = base.pcall(api.LoIsOwnshipExportAllowed)
	if not permitted or allowed ~= true then return nil, 'restricted' end
	local ok, seat = base.pcall(api.LoGetPlayerSeat)
	if not ok or base.type(seat) ~= 'number' or seat < 0 or seat > 9007199254740991 or seat % 1 ~= 0 then
		return nil, 'unavailable'
	end
	return seat, 'available'
end
local function observePlayerSeat(context)
	local seat, status = readPlayerSeat()
	if not seatObservation.initialized or seat ~= seatObservation.seat or status ~= seatObservation.status then
		if seatObservation.initialized and seatObservation.seat ~= nil then
			if invalidateCockpit then invalidateCockpit() end
		end
		seatObservation.initialized = true
		seatObservation.seat, seatObservation.status = seat, status
		seatObservation.revision = seatObservation.revision + 1
		producerTrace('seat_observed seat_index=' .. base.tostring(seat or 'unknown')
			.. ' source=LoGetPlayerSeat status=' .. status .. ' at=' .. context,
			radioGeneration and radioGeneration.id)
	end
	return seat, seatObservation.revision
end
local collectedSeatRevision, collectedFrame, collectedRoster
-- Existing list helpers tolerate missing providers by merging an empty
-- contribution. Keep that legacy behavior but withhold coverage for this frame.
local function rosterSource(rows)
    if base.type(rows) ~= 'table' then collectedRoster = false end
    return rows
end

local colorByRecepientState = {
		[RecepientState.VOID] 				= utils.COLOR.LIGHT_GRAY,	 
		[RecepientState.TUNED] 				= utils.COLOR.WHITE, 		 
		[RecepientState.CAN_BE_TUNED] 		= utils.COLOR.LIGHT_GRAY, 	 
		[RecepientState.CANNOT_BE_TUNED] 	= utils.COLOR.LIGHT_GRAY     
	}

function initialize(pUnitIn, easyComm, intercomId, communicators)
	revokeRadioCallbacks('initialize_begin')
	count=count+1	
	base.assert(COMMUNICATOR_VOID ~= nil)
	base.assert(COMMUNICATOR_AUTO ~= nil)
	data.curCommunicatorId = COMMUNICATOR_VOID
	base.assert(data.initialized == false)
	setEasyComm(easyComm == nil or easyComm)
	setUnit_(pUnitIn)	
	data.intercomId = data.intercomId or intercomId
	base.assert(data.communicators == nil)
	data.communicators = {}
	if communicators ~= nil then
		for communicatorId, communicator in base.pairs(communicators) do
			data.communicators[communicatorId] = communicator
		end
	end	
	local dialogsData = {
		dialogs 	= {},
		triggers 	= {}
	}	
	local function TO_STAGE(dialogName, stageName, pushToStack)
		return TO_DIALOG_STAGE(dialogsData, dialogName, stageName, pushToStack)
	end	
	local groundUnitScriptNameDefault = 'Scripts/UI/RadioCommandDialogPanel/Config/GroundUnit.lua'
	local specificScriptName = nil
	if pUnitIn ~= nil then
		specificScriptName = pUnitIn:hasAttribute('Air') and base.Objects[pUnitIn:getTypeName()].HumanCommPanelPath or groundUnitScriptNameDefault
	end
	local scriptNameDefault = 'Scripts/UI/RadioCommandDialogPanel/Config/default.lua'	
	local env =
	{
		table						= base.table,
		math						= base.math,
		pairs						= base.pairs,
		getfenv						= base.getfenv,
		require						= base.require,
		assert						= base.assert,
		print						= base.print,	
		tostring					= base.tostring,
		string						= base.string,
		_ 							= _,
		db							= base.db,	
		world						= base.world,
		Object						= base.Object,
		Airbase						= base.Airbase,
		Message						= base.Message,
		coalition					= base.coalition,
		MissionResourcesDialog		= base.MissionResourcesDialog,		
		utils						= base.utils,	
		data 						= data,
		getSelectedReceiver			= function()
			return self.curDialogIt.element_.receiver
		end,
		RecepientState 				= RecepientState,
		getRecepientsState  		= getRecepientsState,
		getRecepientColor 			= getRecepientColor,
		getRecepientsColor 			= getRecepientsColor,
		selectAndTuneCommunicator 	= selectAndTuneCommunicator,		
		setBehaviorOption			= setBehaviorOption,
		sendMessage					= sendMessage,
		buildRecepientsMenu 		= buildRecepientsMenu,
		buildRecepientsMenuATC2		= buildRecepientsMenuATC2,
		buildRecepientsMenuATC		= buildRecepientsMenuATC,
		buildCargosMenu				= buildCargosMenu, 
		buildMooseMenu				= buildMooseMenu, -- Pene Do we need to buildMooseMenu?
		buildCargosMenuForAircraft	= buildCargosMenuForAircraft,
		buildDescentsMenu			= buildDescentsMenu,		
		staticParamsEvent			= staticParamsEvent,			
		events 						= events,
		dialogsData 				= dialogsData,
		TERMINATE					= TERMINATE,
		TO_STAGE 					= TO_STAGE,
		RETURN_TO_STAGE 			= RETURN_TO_STAGE,
		DialogStartTrigger 			= DialogStartTrigger
	}	
	local scriptName = specificScriptName or scriptNameDefault	
	if scriptName ~= nil then
		local aircraftRadioCommandPanel, errMsg = utils.loadfileIn(scriptName, env)
		if aircraftRadioCommandPanel == nil then
			base.error(errMsg)
		end
		aircraftRadioCommandPanel()
	end	
	heightMenu = commandDialogsPanel.initialize(self, data.menus, data.rootItem, dialogsData)
	base.world.addEventHandler(worldEventHandler)	
	self:toggle(true)
	data.initialized = true
	setHeightCommandMenu( heightMenu )
	base.vaicom.init.stop()
	base.vaicom.init.start()
	producerTrace('initialize_complete', radioGeneration and radioGeneration.id)
end
function checkRadioCommunicatorTuned(target, communicator, communicatorId)
	local tuned = false
	local radioavail = base.GetDevice(data.intercomId):is_communicator_available(communicatorId)	
	local freqModTbl = target:getFrequenciesModulations()	
	if radioavail and (freqModTbl ~= nil) then	
		local radiofreq = base.GetDevice(communicatorId).get_frequency and base.GetDevice(communicatorId):get_frequency() or 0
		local radiomod = base.GetDevice(communicatorId).get_modulation and base.GetDevice(communicatorId):get_modulation() or 0			
		for transiverId, freqMod in base.pairs(freqModTbl) do
			local tgtmod = freqMod.modulation
			if (radiomod == tgtmod) and (base.math.abs(radiofreq - freqMod.frequency) < 2500) then				
				tuned = true
				break
			end			
		end	
	end	
	return tuned
end
function checkRadioCommunicatorAvailability(target, communicator, communicatorId)
	if target == nil then
		return true
	end	
	local freqModTbl = target:getFrequenciesModulations()
	if freqModTbl ~= nil then
		for transiverId, freqMod in base.pairs(freqModTbl) do
			if checkCommunicator(communicator, freqMod.frequency, freqMod.modulation) then
				if base.GetDevice(data.intercomId):is_communicator_available(communicatorId) then
					return true
				end
			end
		end
	end
	return false
end
function selectCommunicatorDeviceId(targetCommunicator)
	if data.intercomId == nil or data.communicators == nil then	
		return nil
	end
	if targetCommunicator == nil then
		return data.intercomId
	end
	local ID = nil
	if (data.curCommunicatorId == COMMUNICATOR_VOID) or (data.curCommunicatorId == COMMUNICATOR_AUTO) or (data.curCommunicatorId == 0) then
		for communicatorId, communicator in base.pairs(data.communicators) do 
			if base.GetDevice(communicatorId) and base.GetDevice(communicatorId).is_on and base.GetDevice(communicatorId):is_on() and checkRadioCommunicatorTuned(targetCommunicator, communicator, communicatorId) then
				ID = communicatorId 
				break
			end
		end
		if not ID then
			for communicatorId, communicator in base.pairs(data.communicators) do 
				if base.GetDevice(communicatorId) and base.GetDevice(communicatorId).is_on and base.GetDevice(communicatorId):is_on() and checkRadioCommunicatorAvailability(targetCommunicator, communicator, communicatorId) then
					ID = communicatorId 
					break
				end
			end		
		end	 
	else
		local communicatorId = data.curCommunicatorId
		if checkRadioCommunicatorAvailability(targetCommunicator, data.communicators[communicatorId], communicatorId) then 
			ID = communicatorId 
		end
	end
	return ID
end
function selectAndTuneCommunicator(targetCommunicator)
	if data.intercomId == nil or data.communicators == nil then	
		return nil
	end
	local communicatorId = selectCommunicatorDeviceId(targetCommunicator) or data.curCommunicatorId
	if (communicatorId == COMMUNICATOR_VOID) or (communicatorId == COMMUNICATOR_AUTO) or (communicatorId == 0) then
		return nil
	end
	base.GetDevice(data.intercomId):make_setup_for_communicator(communicatorId)
	if data.radioAutoTune or ((not base.vaicom.state.activemessage.havedial) or base.vaicom.settings.operatedial) then  
		base.GetDevice(data.intercomId):set_communicator(communicatorId)
	end	
	local communicator = data.communicators[communicatorId]		
	if not communicator.interphone then 
		local commDevice = base.GetDevice(communicatorId)
		if data.radioAutoTune or base.vaicom.state.activemessage.forcetune then	
			local freqModTbl = targetCommunicator:getFrequenciesModulations()			
			for transiverId, freqMod in base.pairs(freqModTbl) do
				local haveFreq = false
				if communicator.channels then
					local channelNum = findCommunicatorChannel(communicator.channels, freqMod.frequency)
					if channelNum ~= nil then
						haveFreq = true
						commDevice:set_channel(channelNum)
					end
				else
					if commDevice:is_frequency_in_range(freqMod.frequency) then
						local dcsId = base.vaicom.state.dcsid
						-- The UH-1H needs to have the UHF radio manually tuned (unlike it's VHF radios).
						-- The normal set_frequency function does tune it, but it then reverts back
						-- to the previous frequency.
						if dcsId == "UH-1H" and communicator.displayName == "CB UHF" then
							local currentFreq = base.tostring(commDevice:get_frequency())
							local newFreq = base.tostring(freqMod.frequency)
							-- Tune each individual radio knob based on the position of the digits in the frequency
							-- associated with that knob. The clickableId is the knob to be turned and the increment
							-- is the number it goes up in.
							manuallyTuneFrequency(commDevice, 3002, 1, base.tonumber(base.string.sub(currentFreq, 1, 2)), base.tonumber(base.string.sub(newFreq, 1, 2)))
							manuallyTuneFrequency(commDevice, 3003, 1, base.tonumber(base.string.sub(currentFreq, 3, 3)), base.tonumber(base.string.sub(newFreq, 3, 3)))
							manuallyTuneFrequency(commDevice, 3004, 5, base.tonumber(base.string.sub(currentFreq, 4, 5)), base.tonumber(base.string.sub(newFreq, 4, 5)))
						else
							commDevice:set_frequency(freqMod.frequency)
						end
						haveFreq = true
					end
				end
				if haveFreq then
					if communicator.AM and communicator.FM then --try only setting modulation for radios that have both AM and FM.
						commDevice:set_modulation(freqMod.modulation)
					end
					break
				end
			end
		else
		end
	end	
	return communicatorId
end
function banMouse(self, on)
end
function setCommunicatorId(curCommunicatorIdIn)
	data.curCommunicatorId = curCommunicatorIdIn 	
	updateMainCaption()	
end
function manuallyTuneFrequency(commDevice, clickableId, increment, currentValue, newValue)
	local difference = currentValue - newValue
	-- 0.0 goes up and 1.0 goes down
	local direction = difference > 0 and 1.0 or 0.0
	local startTime = base.timer.getTime()
	local delay = 0.2
	-- Loop through each knob turn with a delay for each. The increment is due to
	-- some knobs going up/down by 1 and others by 5.
	for i = 1, (base.math.abs(difference) / increment) do
		-- DCS requires a delay between each knob turn to ensure they are processed
		local scheduledTime = startTime + (i * delay)
		base.timer.scheduleFunction(turnRadioKnob, { commDevice = commDevice, clickableId = clickableId, direction = direction }, scheduledTime)
	end
end
function turnRadioKnob(args)
	local commDevice = args.commDevice
	commDevice:performClickableAction(args.clickableId, args.direction)
	
	-- nil means don't reschedule
	return nil 
end
-- Thanks to the amazing DCS SRS folk for their logic and permission
-- to use parts of their codebase for the below functions to get the
-- currently selected radio in modules that use a radio selector.
function getListIndicatorValue(indicatorId)
    local listIindicator = base.list_indication(indicatorId)
    local result = {}

    if listIindicator == "" then
        return nil
    end

    local listindicatorMatch = listIindicator:gmatch("-----------------------------------------\n([^\n]+)\n([^\n]*)\n")
    while true do
        local key, value = listindicatorMatch()
        if not key then
            break
        end
        result[key] = value
    end

	return result
end
function getSelectorPosition(arg, step)
    local value = base.GetDevice(0):get_argument_value(arg)
    if value ~= nil then
        return base.math.abs(base.tonumber(base.string.format("%.0f", (value) / step)))
    end

    return nil
end
function nearlyEqual(a, b, diff)
	return base.math.abs(a - b) < diff
end
local function normalizeRadioName(name)
    return base.string.lower(name):gsub("[^%w]", "")
end
local function findRadioDisplayName(...)
    if data.communicators == nil then
        return nil
    end
    local lookup = {}
    for _, name in base.pairs({ ... }) do
        lookup[normalizeRadioName(name)] = true
    end
    for _, communicator in base.pairs(data.communicators) do
        if communicator.displayName ~= nil then
            local normalizedName = normalizeRadioName(communicator.displayName)
            if lookup[normalizedName] then
                return communicator.displayName
            end
        end
    end
    return nil
end
function getSelectedRadio(dcsId)
	base.print("dcsId: "..dcsId) -- print the dcsId for debugging
	local selectedRadio = ""
	if dcsId == "AH-64D_BLK_II" then
		-- get pilot or CP/G
		local seat = base.get_param_handle("SEAT"):get()
		if seat ~= nil then
			local eufdDevice = nil
			if seat == 0 then
				eufdDevice = getListIndicatorValue(18)
			else
				eufdDevice = getListIndicatorValue(19)
			end
			if eufdDevice ~= nil then
				-- get selected radio
				if eufdDevice['Rts_VHF_'] == '<' then
					selectedRadio = "VHF AM"
				elseif eufdDevice['Rts_UHF_'] == '<' then
					selectedRadio = "CB UHF"
				elseif eufdDevice['Rts_FM1_'] == '<' then
					selectedRadio = "FM1: ARC-201D"
				elseif eufdDevice['Rts_FM2_'] == '<' then
					selectedRadio = "FM2: ARC-201D"
				elseif eufdDevice['Rts_HF_'] == '<' then
					selectedRadio = "HF"
				end
			end
		end
	elseif dcsId == "CH-47Fbl1" then
		-- pilot (seat 0) has offset 591 for the selector, copilot (seat 1) has offset 624
		local selectorOffset = 591
		local selectorPosition = getSelectorPosition(selectorOffset + 22, 0.05)
		if selectorPosition ~= nil then
			if selectorPosition == 1 then
				--return "FM1: ARC-201D"  (AN/ARC-201 FM1) -- not currently implemented
			end
			if selectorPosition == 2 then
				return "CB UHF"
			end
			if selectorPosition == 3 then
				return "VHF ARC-186"
			end
			if selectorPosition == 4 then
				--return "HF"   (AN/ARC-220 HF) -- not currently implemented
			end
			if selectorPosition == 5 then
				--return "AN/ARC-201 FM2" -- not currently implemented
			end
			if selectorPosition == 9 then
				-- backup radio is in use
				local switchPosition = base.GetDevice(0):get_argument_value(1466)
				if switchPosition < 0.5 then
					return selectorOffset == 591 and "VHF ARC-186" or "CB UHF"
				else
					return selectorOffset == 591 and "CB UHF" or "VHF ARC-186"
				end
			end
		end
	elseif dcsId == "C-130J-30" then
		local seat = base.get_param_handle("SEAT"):get()
		local selectorId = nil
		if seat == 0 then
			selectorId = 294
		elseif seat == 1 then
			selectorId = 296
		elseif seat == 3 then
			selectorId = 298
		end
		if selectorId ~= nil then
			local selectorValue = base.GetDevice(0):get_argument_value(selectorId)
			if selectorValue ~= nil then
				local selectorPosition = base.math.floor(selectorValue * 9 + 0.5) + 1
				selectorPosition = selectorPosition + 1
				if selectorPosition > 9 then
					selectorPosition = 1
				end
				if selectorPosition == 1 then
					selectedRadio = findRadioDisplayName("INTERCOM", "Interphone", "INT") or selectedRadio
				elseif selectorPosition == 2 then
					selectedRadio = findRadioDisplayName("UHF1", "UHF-1", "UHF 1") or selectedRadio
				elseif selectorPosition == 3 then
					selectedRadio = findRadioDisplayName("UHF2", "UHF-2", "UHF 2") or selectedRadio
				elseif selectorPosition == 4 then
					selectedRadio = findRadioDisplayName("VHF1", "VHF-1", "VHF 1") or selectedRadio
				elseif selectorPosition == 5 then
					selectedRadio = findRadioDisplayName("VHF2", "VHF-2", "VHF 2") or selectedRadio
				elseif selectorPosition == 6 then
					selectedRadio = findRadioDisplayName("HF1", "HF-1", "HF 1") or selectedRadio -- not currently implemented
				elseif selectorPosition == 7 then
					selectedRadio = findRadioDisplayName("HF2", "HF-2", "HF 2") or selectedRadio -- not currently implemented
				elseif selectorPosition == 8 then
					selectedRadio = findRadioDisplayName("VHF AM(ARC-210)", "VHF AM", "ARC-210") or selectedRadio -- not currently implemented
				elseif selectorPosition == 9 then
					selectedRadio = findRadioDisplayName("PVT", "PVT 1", "PVT-1") or selectedRadio
				end
			end
		end
	elseif dcsId == "UH-1H" then
		local selectorValue = base.GetDevice(0):get_argument_value(30)
		if selectorValue ~= nil then
			if nearlyEqual(selectorValue, 0.1, 0.03) then
				selectedRadio = findRadioDisplayName("Intercom", "Interphone", "INTERCOM", "INT") or selectedRadio
			elseif nearlyEqual(selectorValue, 0.2, 0.03) then
				selectedRadio = findRadioDisplayName("AN/ARC-131", "ARC-131", "VHF FM") or selectedRadio
			elseif nearlyEqual(selectorValue, 0.3, 0.03) then
				selectedRadio = findRadioDisplayName("AN/ARC-51BX - UHF", "AN/ARC-51BX", "CB UHF", "UHF") or selectedRadio
			elseif nearlyEqual(selectorValue, 0.4, 0.03) then
				selectedRadio = findRadioDisplayName("AN/ARC-134", "ARC-134", "VHF AM") or selectedRadio
			end
		end
	end
	return selectedRadio
end

function updateMainCaption()
	if not data.initialized or not hasUnit() then
		return
	end
	local mainCaption = ''
	if base.vaicom.flags.remote then	
		mainCaption = base.tostring(base.vaicom.state.activemessage.tgtdevname or "----")
	else
		if data.curCommunicatorId == COMMUNICATOR_AUTO then
			mainCaption = _('AUTO')
		elseif data.curCommunicatorId ~= COMMUNICATOR_VOID then
			local communicator = data.communicators[data.curCommunicatorId]
			if communicator then
				mainCaption =  communicator.displayName
			else
				mainCaption = '???'
			end
		end
	end
	if data.VoIP then
		mainCaption = mainCaption.._(' ...VoIP...')
	end
	commandDialogsPanel.setMainCaption(self, mainCaption)
end
function setShowMenu(on)
	if data.initialized and hasUnit() then 
		
		on = on and not base.vaicom.settings.menuinvisible	
		self.mainCaption:setVisible(on)
		commandDialogsPanel.setShowMenu(self, on)
		return	
			
	end
end
function RemoteInputs() --check remote Inputs for errors
	local returnvalue = false			
	datareadout = base.vaicom.receiver:receive()
	if datareadout then 
		base.vaicom.state.rawcommand	= datareadout
		returnvalue = true
	else 
		base.vaicom.state.rawcommand	= base.vaicom.flags.raw
		returnvalue = false
	end
	return returnvalue
end 
function DecodeMessage(rawdata)
	local decodeerror = false	
	base.vaicom.state.activemessage = {}
	function JSON:onDecodeError(message, text, location, etc)
		if not decodeerror then
		end
		decodeerror = true
	end
	local msg = JSON:decode(rawdata)
	if decodeerror then 
		return nil 
	end
	if not decodeerror and base.type(msg) ~= "table"  then 
		decodeerror = true
		return nil
	end
	base.vaicom.state.activemessage = msg		
	returnclient = msg.client or false
	return returnclient
end		
function ProcessRemoteCommand()

	if not DecodeMessage(base.vaicom.state.rawcommand) then
		socket.try(base.vaicom.sender:send(base.vaicom.flags.raw))
		return
	end
	
	local clientmessage = base.vaicom.state.activemessage 
	
	updateMainCaption()	
	base.vaicom.state.update.all()
	
	if clientmessage.dspmsg 									~=nil	then
		base.trigger.action.outTextForGroup(data.pUnit:getGroup().id_, clientmessage.dspmsg,clientmessage.msgdur or 5)
	end
	if clientmessage.exec 										~=nil	then
		base.assert(base.loadstring(clientmessage.exec))()
		socket.try(base.vaicom.sender:send(base.vaicom.flags.raw))
		return
	end
	if clientmessage.type == base.vaicom.messagetype.undefined 			then						
		socket.try(base.vaicom.sender:send(base.vaicom.flags.raw))
		return
	end
	
	ApplySettings(clientmessage)
	
	if clientmessage.type == base.vaicom.messagetype.settingschange 	then		
		socket.try(base.vaicom.sender:send(base.vaicom.flags.raw))
		return
	end		
	if clientmessage.type == base.vaicom.messagetype.requestupdate  	then			
		base.vaicom.state.sendupdateall()		
		return
	end				
	if clientmessage.type == base.vaicom.messagetype.devicecontrol  	then
		local now = base.Export.LoGetModelTime and base.Export.LoGetModelTime() or 0
		local cumulativeDelay = 0
		local function queueActions(actions)
			for i = 1, #actions do
				local action = actions[i]
				base.table.insert(base.vaicom.devicecontrol.queue,
					{
						executeAt = now + cumulativeDelay,
						device = action.device,
						command = action.command,
						value = action.value
					})
				local d = action.delayMs or 0
				if d > 0 then
					cumulativeDelay = cumulativeDelay + (d / 1000)
				end
			end
		end

		queueActions(clientmessage.extsequence)
		queueActions(clientmessage.devsequence)
		base.vaicom.devicecontrol.busy = true
		return
	end
	if clientmessage.type == base.vaicom.messagetype.commandsequence	then	
		if clientmessage.showmenu then
			self.mainCaption:setVisible(true)
			commandDialogsPanel.setShowMenu(self, true)		
		end
		for i= 1, #clientmessage.cmdsequence do
		  base.Export.LoSetCommand(clientmessage.cmdsequence[i])
		end	
		socket.try(base.vaicom.sender:send(base.vaicom.flags.raw))
		return
	end
	if clientmessage.type == base.vaicom.messagetype.actionsequence 	then
		for i= 1, #clientmessage.actionsequence do
		  base.missionCommands.doAction(clientmessage.actionsequence[i])
		end	
		socket.try(base.vaicom.sender:send(base.vaicom.flags.raw))
		return
	end
	if clientmessage.type == base.vaicom.messagetype.aicomms			then
		local requireMatch = clientmessage.client == "KIKI" and (clientmessage.selectunit or 0) > 0
		local unitcomm, tgtunit = SetTargetComm(requireMatch)
		if clientmessage.command == base.Message.wMsgLeaderRequestRearming then
			base.MissionResourcesDialog.onRadioMenuRearm()
			return
		end
		if requireMatch and not tgtunit then return end
		data.curCommunicatorId = clientmessage.tgtdevid or data.curCommunicatorId
		selectAndTuneCommunicator(unitcomm)
		local messagesendcommand	= clientmessage.command
		local messagesendparams     = SetParameters(unitcomm)
		if messagesendcommand == base.Message.wMsgLeaderSpecialCommand then
			purgeMessage =	{
							type = base.Message.type.TYPE_CONSTRUCTABLE,
							playMode = base.Message.playMode.PLAY_MODE_LIMITED_DURATION,						
							event = base.Message[clientmessage.dcsid] or messagesendcommand,
							params = clientmessage.parameters or {},
							perform = function(self,parameters)
								data.pComm:sendMessage({	type		= self.type,
															playMode	= self.playMode,
															event		= self.event,
															parameters	= self.params,
															})											
							end	
							}			
		end
		if messagesendcommand ~= base.Message.wMsgLeaderSpecialCommand then					
			purgeMessage =	{	
							type = base.Message.type.TYPE_CONSTRUCTABLE,
							playMode = base.Message.playMode.PLAY_MODE_LIMITED_DURATION,	
							event = base.Message[clientmessage.dcsid] or messagesendcommand,
							parameters = messagesendparams,
							perform = function(self, parameters)
								local messageParameters = {}
								local command = self.event
								if self.parameters then
									for i, p in base.pairs(self.parameters) do
										base.table.insert(messageParameters, p)
									end
								elseif self.getParameter then
									base.table.insert(messageParameters, self.getParameter())	
								end
								data.pComm:sendRawMessage(command, messageParameters)
							end
							}	
		end
		socket.try(base.vaicom.sender:send(base.vaicom.flags.raw))		
		base.setmetatable(purgeMessage, sendMessage)
		purgeMessage:perform()
	end			

end
function ApplySettings(message)
	base.vaicom.set.debugmode(message.debug)
	if message.menuinvisible      	~= nil 			then 
		if (message.menuinvisible ~= base.vaicom.settings.menuinvisible) then
			local on = not base.vaicom.state.activemessage.menuinvisible
			self.mainCaption:setVisible(on or data.VoIP)
			commandDialogsPanel.setShowMenu(self, on)
		end
		base.vaicom.settings.menuinvisible = message.menuinvisible
	end	
	if message.disableplayervoice 	~= nil 			then
		local on = message.disableplayervoice	
		base.vaicom.settings.playervoicedisabled = on
			if on then
				base.common.role.PLAYER.dir = 'DISABLED_Player'
				if base.common.role.PLAYER_NAVY then
					base.common.role.PLAYER_NAVY.dir = 'DISABLED_Player'
				end
			else
				base.common.role.PLAYER.dir = 'PLAYER'
				if base.common.role.PLAYER_NAVY then
					base.common.role.PLAYER_NAVY.dir = 'NAVY_Player'
				end
			end
	end		
	if message.forcelanguage      	~= nil 			then
		base.vaicom.settings.forcelanguage = message.forcelanguage
	end	
	if message.forcedlanguage      	~= nil 			then
		base.vaicom.settings.forcedlanguage = message.forcedlanguage	
	end	
	if message.forcenatoprotocol  	~= nil 			then
		local on = message.forcenatoprotocol
		base.vaicom.settings.forcenatoatcnames = on		
		if on then
			base.common.getAirdromeNameVariant = function(language)
				return 'NATO'
			end
		else
			base.common.getAirdromeNameVariant = function(language)
				if language == 'RUS' then
					return 'USSR'
				else 
					if base.vaicom.settings.forcedlanguage then
						return 'USSR'
					else
						return 'NATO'
					end
				end
			end
		end	
	end		
	if message.forcecallsigns 		~= nil 			then
		local on = message.forcecallsigns
		base.vaicom.settings.forcecallsigns = on		
		if on then
			base.common.hasNumericCallsign = function(pUnit)
				return base.vaicom.settings.forcedcallsigns == 'RUS'
			end
		else
			base.common.hasNumericCallsign = function(pUnit)
				local country = pUnit:getCountry()
				local forcesName = pUnit:getForcesName()
				return 	country == base.country.RUSSIA or
						country == base.country.UKRAINE or
						country == base.country.BELARUS or
						country == base.country.INSURGENTS or
						country == base.country.ABKHAZIA or
						country == base.country.SOUTH_OSETIA or
						country == base.country.CHINA or
						country == base.country.VIETNAM or 
						country == base.country.USSR or
						country == base.country.YUGOSLAVIA or
						country == base.country.GDR
						--or (country == nations.USA and forcesName == 'NAVY')	-- TODO: Make correct Numeric Callsign for US NAVY
			end
		end		
	end
	if message.forcedcallsigns      ~= nil 			then
		base.vaicom.settings.forcedcallsigns = message.forcedcallsigns	
	end	
	if message.operatedial 		    ~= nil 			then
		base.vaicom.settings.operatedial = message.operatedial
	end
	if message.tunenum				~= nil 			then
		local tune = message.tgtdevid and base.GetDevice(message.tgtdevid)
		local setchn = tune and message.tunechn and base.GetDevice(message.tgtdevid).set_channel and base.GetDevice(message.tgtdevid):set_channel(message.tunechn)
		for i= 1, #message.tunefrq do
			if tune and message.tunefrq and base.GetDevice(message.tgtdevid).set_frequency and base.GetDevice(message.tgtdevid):is_frequency_in_range(message.tunefrq[i]) and base.GetDevice(message.tgtdevid):set_frequency(message.tunefrq[i]) then
				break
			end
		end
		local setmod = tune and message.tunemod and base.GetDevice(message.tgtdevid).set_modulation and base.GetDevice(message.tgtdevid):set_modulation(message.tunemod)
	end
	if message.redirect_world_speech~= nil 		    then
		local on = message.redirect_world_speech
		base.vaicom.settings.redirect_world_speech = on
		local route1
		local route2
		if on then 
			route1 = ""
			route2 = base.vaicom.state.activemessage.fc3 and "" or ""
		else
			route1 = ""
			route2 = ""
		end
		base.common.role.WINGMAN.dir					= route1..'Wingman'
		base.common.role.ATC.dir 						= route1..'ATC'
		base.common.role.AWACS.dir 						= route1..'AWACS'
		base.common.role.TANKER.dir 					= route1..'Tanker'
		base.common.role.JTAC.dir 						= route1..'JTAC'
		base.common.role.CCC.dir 						= route1..'CCC'
		base.common.role.ALLIED_FLIGHT.dir 				= route1..'Allied Flight'
		base.common.role.BETTY.dir 						= route2..'Betty'
		base.common.role.ALMAZ.dir 						= route1..'ALMAZ'
		base.common.role.RI65.dir 						= route1..'RI65'
		base.common.role.ExternalCargo.dir 				= route1..'External Cargo'
		base.common.role.A10_VMU.dir 					= route2..'A-10 VMU'
		base.common.role.GROUND_CREW.dir 				= route1..'Ground Crew'		
		base.common.role.ATC_NAVY_APPROACH_TOWER.dir	= route1..'ATC_NAVY_Approach_Tower'
		base.common.role.ATC_NAVY_DEPARTURE.dir			= route1..'ATC_NAVY_Departure'
		base.common.role.ATC_NAVY_LSO.dir				= route1..'ATC_NAVY_LSO'
		base.common.role.ATC_NAVY_MARSHALL.dir			= route1..'ATC_NAVY_Marshal'		
	end
	if message.carriersuppressauto 	~= nil 			then
		base.vaicom.settings.carriersuppressauto = message.carriersuppressauto
	end	
	if message.kneeboard			~= nil			then
		base.Export.LoSetCommand(1587,message.kneeboard)
		local dev = base.GetDevice(255)
		if base.type(dev)== 'table' and dev.performClickableAction then
			dev:performClickableAction(3001,message.kneeboard)
		end
	end
	if message.dictmode				~= nil			then
		local dev = base.GetDevice(255)
		if base.type(dev)== 'table' and dev.performClickableAction then
			dev:performClickableAction(3006,message.dictmode and 1 or 0)
		end
	end
end
function SetTargetComm(requireMatch)
	local returncomm = nil
	local matched = false
	for n, k in base.pairs(base.vaicom.state.availablerecipients[base.vaicom.state.activemessage.reccat]) do
		if k.id_ == base.vaicom.state.activemessage.selectunit then
			base.vaicom.state.selectedrecipients[base.vaicom.state.activemessage.reccat] = k
			matched = true
		end				
	end		
	if requireMatch and not matched then return end
	local selectunit = nil
	if base.vaicom.state.availabilitycounter[base.vaicom.state.activemessage.reccat] > 0 then
		if base.vaicom.state.selectedrecipients[base.vaicom.state.activemessage.reccat] then 
			selectunit = base.vaicom.state.selectedrecipients[base.vaicom.state.activemessage.reccat]	
		else 
			if base.vaicom.state.activemessage.reccat == "Flight" and (#base.vaicom.state.availablerecipients[base.vaicom.state.activemessage.reccat] > 1) then
				selectunit = base.vaicom.state.availablerecipients[base.vaicom.state.activemessage.reccat][2]
			else
				selectunit = base.vaicom.state.availablerecipients[base.vaicom.state.activemessage.reccat][1]
			end
		end
	end				
	if selectunit then returncomm = selectunit:getCommunicator() end	
	if not returncomm then 
		returncomm = nil
	end 		
	return returncomm, selectunit	
end
function SetParameters(recipientcomm)
	local returnparams = {}
		if base.vaicom.state.activemessage.insert then 
		base.table.insert(returnparams,recipientcomm)  
		end	
		if base.vaicom.state.activemessage.parameters then	
			for i= 1, #base.vaicom.state.activemessage.parameters do
				local paramval = base.vaicom.state.activemessage.parameters[i]
				base.table.insert(returnparams,paramval)
			end			
		end
	return returnparams		
end
local function radioMessageStart(generation, pMessage, pRecepient, text)
	if not data.initialized then
		return
	end	
	local pMsgSender	= pMessage:getSender()
	local pMsgReceiver	= pMessage:getReceiver()
	local event			= pMessage:getEvent()
	base.assert(pMsgSender.id_ ~= nil)
	local ttt = { id_ = pMsgSender.id_ }
	base.setmetatable(ttt, base.getmetatable(pMsgSender) )
	base.assert(pMsgSender == ttt)
	if pMsgSender ~= nil then
		commById[pMsgSender:tonumber()] = pMsgSender
	end
	if pMsgReceiver ~= nil then
		commById[pMsgReceiver:tonumber()] = pMsgReceiver
	end	
	if 	data.pComm == nil or
		pRecepient ~= data.pComm then
		return
	end
	local textColor = getMessageColor(pMsgSender, pMsgReceiver, event)
	if pMsgReceiver == data.pComm or pMsgSender == data.pComm then
		for msgHandlerIndex, msgHandler in base.pairs(data.msgHandlers) do
			local internalEvent, receiverAsRecepient = msgHandler:onMsg(pMessage, pRecepient)
			if internalEvent ~= nil then
				self:onEvent(internalEvent, pMsgSender and pMsgSender, pMsgReceiver:tonumber() and pMsgReceiver:tonumber(), receiverAsRecepient)
			end
		end
		self:onEvent(event, pMsgSender and pMsgSender:tonumber(), pMsgReceiver and pMsgReceiver:tonumber())
	end
	if pMsgReceiver == data.pComm or pMsgSender == data.pComm then
		commandDialogsPanel.onMsgStart(self, pMsgSender:tonumber(), pMsgReceiver and pMsgReceiver:tonumber(), text, textColor)
	end
	sendtbl = {}
	sendtbl.domsg			= true
	sendtbl.pMsgSender 		= pMsgSender
	sendtbl.pMsgReceiver	= pMsgReceiver
	sendtbl.eventid			= event
	sendtbl.eventkey		= base.vaicom.helper.messagekey(event)
	sendtbl.text			= text
	sendtbl.parameters 		= pMessage:getTable().parameters
	sendtbl.speech 			= base.vaicom.state.currentspeech
	sendtbl.fsm				= base.tostring(base.fsm.state)
	if not generation.revoked and base.vaicom.relay then
		base.pcall(function() socket.try(base.vaicom.relay:send(JSON:encode(sendtbl))) end)
	end
end
local function radioMessageFinish(pMessage, pRecepient, text)
	if not data.initialized then
		return
	end
	local pMsgSender	= pMessage:getSender()
	local pMsgReceiver	= pMessage:getReceiver()
	if pMsgSender ~= nil then
		commById[pMsgSender:tonumber()] = pMsgSender
	end
	if pMsgReceiver ~= nil then
		commById[pMsgReceiver:tonumber()] = pMsgReceiver
	end	
	if pMsgReceiver == data.pComm or pMsgSender == data.pComm then
		commandDialogsPanel.onMsgFinish(self, pMsgSender:tonumber(), pMsgReceiver and pMsgReceiver:tonumber(), text)
	end
end

local function installRadioCallbacks()
	revokeRadioCallbacks('callback_replaced')
	traceState.generation = traceState.generation + 1
	local generation = { id = traceState.generation, revoked = false }
	radioGeneration = generation
	onMsgStart = function(...)
		observePlayerSeat('radio_start')
		if captureRadio then base.pcall(captureRadio, generation, ...) end
		producerTrace(generation.revoked and 'radio_start_revoked' or 'radio_start', generation.id)
		return radioMessageStart(generation, ...)
	end
	onMsgFinish = function(...)
		observePlayerSeat('radio_finish')
		producerTrace(generation.revoked and 'radio_finish_revoked' or 'radio_finish', generation.id)
		return radioMessageFinish(...)
	end
	producerTrace('callback_installed', generation.id)
end
installRadioCallbacks()
revokeRadioCallbacks('awaiting_initialization')

base.vaicom = base.vaicom or {}
-- Keep the callback owner across panel reloads, so a new module cannot leak it.
local lifecycle = base.vaicom.lifecycle or {}
base.vaicom.lifecycle = lifecycle
if base.vaicom.init then base.vaicom.init.stop() end

local function errorMessage(err)
	return base.tostring(base.type(err) == 'table' and err[1] or err)
end
local function lifecycleLog(message, isError)
	if base.log and base.log.write then
		base.log.write('KIKI_VAICOM_PANEL', isError and base.log.ERROR or base.log.INFO, message)
	else base.print(message) end
end
local function closeSocket(sock, name)
	if not sock then return end
	local ok, result, err = base.pcall(function() return sock:close() end)
	if not ok or not result then
		lifecycleLog(name .. ' close failed: ' .. errorMessage(ok and err or result), true)
	end
end

local function cancelPendingCommands()
	base.vaicom.devicecontrol = { queue = {}, busy = false }
	base.vaicom.flags.remote = false
	base.vaicom.state.rawcommand = base.vaicom.flags.raw
	base.vaicom.state.activemessage = {}
end

local bridges = { radio = {producer = 'kiki_panel_radio'}, state = {producer = 'kiki_panel_state'} }
local connectionOrdinal = 0
local function bridgeTrace(channel, event, reason, cid, wireBytes)
	producerTrace(event .. ' producer=' .. channel.producer
		.. ' connection=' .. (channel.connection or 0) .. ' stage=' .. (channel.stage or 'idle')
		.. ' reason=' .. reason .. ' cid=' .. (cid or 0) .. ' wire_bytes=' .. (wireBytes or 0)
		.. ' pending_bytes=' .. (channel.pending or 0))
end
local function closeBridge(channel, reason, cid, wireBytes)
	if channel.socket then bridgeTrace(channel, 'bridge_close', reason or 'lifecycle', cid, wireBytes) end
	if channel.registration then channel.registration.alive = false end
	channel.registration, channel.partial, channel.queue, channel.pending, channel.offset = nil, '', {}, 0, 1
	local sock = channel.socket; channel.socket = nil
	closeSocket(sock, 'producer bridge')
	channel.nextRetry = socket.gettime() + 1
end
closeStateBridge = function() closeBridge(bridges.state); collectedFrame = nil end
closeBridges = function() closeBridge(bridges.radio); closeStateBridge() end
local function queueBridge(channel, frame, cid)
	if not channel.socket then return false end
	if #frame > 65536 then closeBridge(channel, 'frame_bound', cid, #frame); return false end
	if channel.pending + #frame > 262144 then closeBridge(channel, 'queue_bound', cid, #frame); return false end
	channel.queue[#channel.queue + 1] = frame
	channel.pending = channel.pending + #frame
	if cid then bridgeTrace(channel, 'state_chunk_queued', 'accepted', cid, #frame) end
	return true
end
local function stateJsonUtf8(text)
	-- The native codec preserves high bytes inside JSON strings. Keep valid
	-- UTF-8 intact; unknown native encodings must not weaken wire validation.
	local at, span, replaced, pieces = 1, 1, 0, nil
	local function continuation(v) return v and v >= 128 and v <= 191 end
	while at <= #text do
		local a, b, c, d = text:byte(at, at + 3)
		local width
		if a < 128 then width = 1
		elseif a >= 194 and a <= 223 and continuation(b) then width = 2
		elseif a >= 224 and a <= 239 and continuation(b) and continuation(c)
			and (a ~= 224 or b >= 160) and (a ~= 237 or b < 160) then width = 3
		elseif a >= 240 and a <= 244 and continuation(b) and continuation(c) and continuation(d)
			and (a ~= 240 or b >= 144) and (a ~= 244 or b < 144) then width = 4
		end
		if width then at = at + width
		else
			pieces = pieces or {}
			pieces[#pieces + 1] = text:sub(span, at - 1)
			pieces[#pieces + 1] = '\239\191\189' -- U+FFFD, one per malformed byte.
			replaced, at = replaced + 1, at + 1
			span = at
		end
	end
	if not pieces then return text, 0 end
	pieces[#pieces + 1] = text:sub(span)
	return base.table.concat(pieces), replaced
end
local function referenceJson(payload)
	if payload.source == 'f14_mission_plan' then
		local rows, unknown, stations = {}, {}, {}
		for _, row in base.ipairs(payload.slots) do rows[#rows + 1] = JSON:encode(row) end
		for _, row in base.ipairs(payload.fixed_beacons or {}) do stations[#stations + 1] = JSON:encode(row) end
		for _, slot in base.ipairs(payload.unknown_slots) do unknown[#unknown + 1] = JSON:encode(slot) end
		return '{"source":"f14_mission_plan","available":' .. JSON:encode(payload.available)
			.. ',"slots":[' .. base.table.concat(rows, ',') .. '],"unknown_slots":['
			.. base.table.concat(unknown, ',') .. ']'
			.. (#stations > 0 and ',"fixed_beacons":[' .. base.table.concat(stations, ',') .. ']' or '') .. '}'
	end
	-- The native codec omits nil object members. Write the required nullable
	-- altitude explicitly instead of inventing a height for a 2D reference.
	local rows = {}
	for _, row in base.ipairs(payload.references) do
		local p = row.position
		rows[#rows + 1] = '{"id":' .. JSON:encode(row.id) .. ',"label":' .. JSON:encode(row.label)
			.. ',"kind":' .. JSON:encode(row.kind) .. ',"meaning":' .. JSON:encode(row.meaning)
			.. ',"position":{"latitude_deg":' .. JSON:encode(p.latitude_deg)
			.. ',"longitude_deg":' .. JSON:encode(p.longitude_deg)
			.. ',"altitude_m":' .. JSON:encode(p.altitude_m) .. '}}'
	end
	return '{"source":' .. JSON:encode(payload.source) .. ',"available":' .. JSON:encode(payload.available)
		.. ',"references":[' .. base.table.concat(rows, ',') .. '],"omitted_count":'
		.. base.string.format('%.0f', payload.omitted_count) .. ',"limitations":' .. JSON:encode(payload.limitations) .. '}'
end
local function envelope(channel, registration, sequence, kind, frameId, payload, gameTime)
	if not registration or not registration.alive or channel.registration ~= registration then return false end
	channel.stage = 'encode_capture'
	local function value(v) return v and JSON:encode(v) or 'null' end
	local payloadJson, replaced
	if kind == 'references' then payloadJson = referenceJson(payload)
	else payloadJson = JSON:encode(payload) end
	replaced = 0
	if kind == 'state' then payloadJson, replaced = stateJsonUtf8(payloadJson) end
	local frame = '{"protocol":1,"producer_id":' .. value(registration.producer)
		.. ',"registration_id":' .. value(registration.id) .. ',"epoch":' .. value(registration.epoch)
		.. ',"stream_id":' .. value(registration.stream) .. ',"sequence":' .. base.string.format('%.0f', sequence)
		.. ',"player_epoch":' .. value(registration.player) .. ',"frame_id":' .. value(frameId)
		.. (gameTime and ',"game_time":' .. JSON:encode(gameTime) or '')
		.. ',"kind":' .. value(kind) .. ',"payload":' .. payloadJson .. '}\n'
	if replaced > 0 then
		bridgeTrace(channel, 'state_utf8_replaced replaced_bytes=' .. replaced, 'invalid_native_utf8', payload.cid, #frame)
	end
	return queueBridge(channel, frame, kind == 'state' and payload.cid or nil)
end
captureRadio = function(generation, message, _, text)
	local registration = generation.registration
	if generation.revoked or not registration or not registration.alive then return end
	if registration.sequence >= 9007199254740991 then closeBridge(bridges.radio); return end
	local gameTime = captureGameTime()
	registration.sequence = registration.sequence + 1
	producerTrace('radio_capture registration=' .. registration.id .. ' sequence=' .. base.string.format('%.0f', registration.sequence), generation.id)
	local sender, receiver = message:getSender(), message:getReceiver()
	local function identity(entity)
		local id = entity and entity.id_
		return {id_ = base.type(id) == 'number' and id >= 0 and id <= 9007199254740991 and id % 1 == 0 and id or 0}
	end
	envelope(bridges.radio, registration, registration.sequence, 'radio', nil,
		{domsg = true, eventid = message.getEvent and message:getEvent() or 0,
		text = text or '', pMsgSender = identity(sender), pMsgReceiver = identity(receiver)}, gameTime)
end
beginStateFrame = function(gameTime)
	local registration = bridges.state.registration
	if not registration or not registration.alive or not registration.player then return nil end
	if registration.sequence > 9007199254740991 - 11 then closeStateBridge(); return nil end
	local first = registration.sequence + 1
	if registration.sequence == 0 then producerTrace('state_stream_first_capture registration=' .. registration.id) end
	registration.sequence = registration.sequence + 11
	return {registration = registration, first = first, gameTime = gameTime,
		id = registration.stream .. ':f:' .. base.string.format('%.0f', first)}
end
sendStateChunk = function(frame, cid, payload)
	if frame then envelope(bridges.state, frame.registration, frame.first + cid - 1, 'state', frame.id, payload, frame.gameTime) end
end
local function sendLegacyState(cid, bytes)
	bridges.state.stage = 'legacy_send'
	local ok, sent, err = base.pcall(function() return base.vaicom.sender:send(bytes) end)
	local reason = 'sent'
	if not ok then reason = 'exception'
	elseif not sent then reason = 'returned_error' end
	bridgeTrace(bridges.state, 'legacy_state_send', reason, cid, #bytes)
	-- Preserve the existing throwing send behavior while recording its stage.
	if not ok then base.error(sent, 0) end
	socket.try(sent, err)
end
local function pumpBridge(channel, producer)
	if not channel.socket then
		if channel.nextRetry and socket.gettime() < channel.nextRetry then return end
		if connectionOrdinal >= 9007199254740991 then return end
		connectionOrdinal = connectionOrdinal + 1
		channel.connection, channel.stage = connectionOrdinal, 'connect'
		channel.challenge = producer .. ':' .. base.string.format('%.0f', connectionOrdinal)
		channel.stream = channel.challenge
		channel.socket = socket.try(socket.tcp())
		socket.try(channel.socket:settimeout(0))
		channel.partial, channel.queue, channel.pending, channel.offset = '', {}, 0, 1
		local connected, err = channel.socket:connect('127.0.0.1', 44100)
		if not connected and err ~= 'timeout' and err ~= 'Operation already in progress' then closeBridge(channel, 'connect_error'); return end
		channel.connectDeadline = socket.gettime() + 2
	end
	if not channel.helloSent then
		if not channel.socket:getpeername() then
			if socket.gettime() >= channel.connectDeadline then closeBridge(channel, 'connect_timeout') end
			return
		end
		queueBridge(channel, JSON:encode({protocol = 1, role = 'radio_panel', challenge = channel.challenge,
			producer_id = producer, stream_id = channel.stream}) .. '\n')
		channel.helloSent = true
	end
	channel.stage = 'receive'
	local body, err, partial = channel.socket:receive(4096)
	local bytes, at = body or partial or '', 1
	while at <= #bytes and channel.socket do
		local newline = bytes:find('\n', at, true)
		local piece = bytes:sub(at, newline and newline - 1 or #bytes)
		if #channel.partial + #piece >= 65536 then closeBridge(channel, 'receive_bound', nil, #channel.partial + #piece + 1); return end
		channel.partial = channel.partial .. piece
		if not newline then break end
		local raw = channel.partial
		channel.stage = 'decode_welcome'
		local message = JSON:decode(raw); channel.partial = ''
		if message.protocol == 1 then
			local function id(v) return base.type(v) == 'string' and #v > 0 and #v <= 128 end
			local fields = {protocol = true, challenge = true, registration_id = true, phase = true,
				epoch = true, player_epoch = true, lifecycle_sequence = true, owner_snapshot = true}
			for key in base.pairs(message) do if not fields[key] then closeBridge(channel, 'welcome_field'); return end end
			if channel.registration or message.challenge ~= channel.challenge or message.phase ~= 'active'
				or not id(message.epoch) or not id(message.registration_id)
				or (message.player_epoch ~= nil and not id(message.player_epoch))
				or (producer == 'kiki_panel_radio' and message.player_epoch ~= nil)
				or base.type(message.lifecycle_sequence) ~= 'number' or message.lifecycle_sequence < 0
				or message.lifecycle_sequence > 9007199254740991 or message.lifecycle_sequence % 1 ~= 0
				or not raw:find('"owner_snapshot"%s*:%s*null') or not raw:find('"player_epoch"%s*:')
				or message.owner_snapshot ~= nil then closeBridge(channel, 'welcome_identity'); return end
			channel.registration = {id = message.registration_id, producer = producer, stream = channel.stream,
				epoch = message.epoch, player = message.player_epoch, sequence = 0, alive = true}
			producerTrace('bridge_registered producer=' .. producer .. ' connection=' .. channel.connection .. ' epoch=' .. message.epoch
				.. ' registration=' .. message.registration_id, radioGeneration and radioGeneration.id)
			if channel == bridges.radio then
				channel.registration.player = nil
				installRadioCallbacks()
				radioGeneration.registration = channel.registration
			end
		elseif message.type ~= 'hello' then closeBridge(channel, 'unexpected_message'); return end
		at = newline + 1
	end
	if not body and err ~= 'timeout' then closeBridge(channel, 'receive_error'); return end
	if not channel.registration and socket.gettime() >= channel.connectDeadline then closeBridge(channel, 'welcome_timeout'); return end
	channel.stage = 'send'
	local pieces, budget = {}, 65536
	for index, frame in base.ipairs(channel.queue) do
		local offset = index == 1 and channel.offset or 1
		local piece = frame:sub(offset, offset + budget - 1)
		pieces[#pieces + 1], budget = piece, budget - #piece
		if budget == 0 then break end
	end
	local bytes = base.table.concat(pieces)
	if #bytes > 0 then
		local sent, sendError, last = channel.socket:send(bytes)
		local written = sent or last or 0
		if base.type(written) ~= 'number' or written < 0 or written > #bytes then closeBridge(channel, 'send_result', nil, #bytes); return end
		channel.pending = channel.pending - written
		while written > 0 do
			local count = base.math.min(written, #channel.queue[1] - channel.offset + 1)
			channel.offset, written = channel.offset + count, written - count
			if channel.offset > #channel.queue[1] then base.table.remove(channel.queue, 1); channel.offset = 1 end
		end
		if not sent and sendError ~= 'timeout' then closeBridge(channel, 'send_error', nil, #bytes) end
	end
end
pumpBridges = function(skipRadio)
	for name, producer in base.pairs({radio = 'kiki_panel_radio', state = 'kiki_panel_state'}) do
		if not (skipRadio and name == 'radio') then
		local channel = bridges[name]
		if not channel.socket then channel.helloSent = false end
		local ok = base.pcall(pumpBridge, channel, producer)
		if not ok then closeBridge(channel, 'exception') end
		end
	end
end

local function closeSockets()
	if closeBridges then closeBridges() end
	revokeRadioCallbacks('sockets_closed')
	collectedSeatRevision = nil
	lifecycle.ready = false
	for _, name in base.ipairs({"sender", "receiver", "relay"}) do
		local sock = base.vaicom[name]
		base.vaicom[name] = nil
		closeSocket(sock, name)
	end
end

local function closeCockpitSockets()
	closeStateBridge()
	collectedSeatRevision, lifecycle.ready = nil, false
	for _, name in base.ipairs({'sender', 'receiver'}) do
		local sock = base.vaicom[name]; base.vaicom[name] = nil; closeSocket(sock, name)
	end
end
invalidateCockpit = function() cancelPendingCommands(); closeCockpitSockets() end

local function openSockets()
	local now = socket.gettime()
	if lifecycle.nextRetry and now < lifecycle.nextRetry then return false end
	lifecycle.nextRetry = now + 1
	local pending = {}
	local ok, err = base.pcall(function()
		local config = base.vaicom.config
		for _, name in base.ipairs({"sender", "receiver", "relay"}) do
			if not base.vaicom[name] then
			local sock = socket.try(socket.udp())
			pending[name] = sock
			if name == "receiver" then
				socket.try(sock:setsockname(config.receiveaddress, config.receiveport))
			elseif name == "sender" then
				socket.try(sock:setpeername(config.sendaddress, config.sendport))
			else
				socket.try(sock:setpeername(config.relayaddress, config.relayport))
			end
			socket.try(sock:settimeout(0))
			end
		end
	end)
	if not ok then
		for name, sock in base.pairs(pending) do closeSocket(sock, name) end
		lifecycleLog("Socket setup failed; retrying: " .. errorMessage(err), true)
		return false
	end
	for name, sock in base.pairs(pending) do base.vaicom[name] = sock end
	lifecycle.ready = true
	if not radioGeneration or radioGeneration.revoked then installRadioCallbacks() end
	return true
end

-- Static terrain station positions include antenna elevation in metres MSL.
-- The catalog alone does not establish reception on the selected channel.
local function captureFixedTacanStations()
	local terrain = base.require('terrain')
	local entries = terrain.getBeacons()
	local stations, scanned = {}, 0
	for _, beacon in base.pairs(entries) do
		scanned = scanned + 1
		if scanned > 4096 then return nil end
		if base.type(beacon) == 'table' and (beacon.type == 4 or beacon.type == 5) then
			local geo = beacon.positionGeo or {}
			local position = beacon.position or {}
			local band = beacon.modeChannel or 'X'
			local ident = beacon.callsign
			local channel = beacon.channel
			if base.type(geo.latitude) == 'number' and base.math.abs(geo.latitude) <= 90
				and base.type(geo.longitude) == 'number' and base.math.abs(geo.longitude) <= 180
				and base.type(channel) == 'number' and channel >= 1 and channel <= 126 and channel % 1 == 0
				and (band == 'X' or band == 'Y') and base.type(ident) == 'string'
				and #ident <= 12 and ident:match('^[A-Za-z0-9]+$') then
				if #stations >= 128 then return nil end
				local height = position[2] or position.y
				if base.type(height) ~= 'number' or height ~= height or base.math.abs(height) == base.math.huge then height = nil end
				stations[#stations + 1] = {channel = channel, band = band, identifier = ident,
					latitude_deg = geo.latitude, longitude_deg = geo.longitude, antenna_elevation_m = height}
			end
		end
	end
	return stations
end

local function captureF14MissionPlan()
	local unavailable = {source = 'f14_mission_plan', available = false, slots = {}, unknown_slots = {}}
	local function readPlan()
		local api = base.Export or {}
		if api.LoIsOwnshipExportAllowed() ~= true then return unavailable end
		local unit = data.pUnit
		local name, aircraft, coalition = unit:getName(), unit:getTypeName(), unit:getCoalition()
		local variant = base.type(aircraft) == 'string' and aircraft:lower()
		if variant ~= 'f-14b' and variant ~= 'f-14a-135-gr' and variant ~= 'f-14a-135-gr-early' then return unavailable end
		local liveGroup = unit:getGroup()
		local groupName = liveGroup:getName()
		local groupId = base.type(liveGroup.getID) == 'function' and liveGroup:getID() or nil
		local unitId = base.type(unit.getID) == 'function' and unit:getID() or nil
		local function compatibleId(live, planned)
			return live == nil or planned == nil or base.tostring(live) == base.tostring(planned)
		end
		local side = ({[0] = 'neutrals', [1] = 'red', [2] = 'blue'})[coalition]
		local mission = base.env.mission
		local country = mission.coalition[side].country
		if base.type(country) ~= 'table' then return unavailable end
		local selected, matches, scanned = nil, 0, 0
		for _, entry in base.pairs(country) do
			for _, group in base.pairs((entry.plane or {}).group or {}) do
				scanned = scanned + 1
				if scanned > 4096 then return unavailable end
				if group.name == groupName and compatibleId(groupId, group.groupId) then
					for _, candidate in base.pairs(group.units or {}) do
						scanned = scanned + 1
						if scanned > 4096 then return unavailable end
						if candidate.name == name and candidate.type == aircraft
							and compatibleId(unitId, candidate.unitId) then
							selected, matches = group, matches + 1
						end
					end
				end
			end
		end
		if matches ~= 1 or base.type(selected.route) ~= 'table' or base.type(selected.route.points) ~= 'table' then return unavailable end
		local points, keys = selected.route.points, {}
		for key in base.pairs(points) do
			if base.type(key) ~= 'number' or key < 1 or key > 4294967295 or key % 1 ~= 0 or #keys >= 128 then return unavailable end
			keys[#keys + 1] = key
		end
		base.table.sort(keys)
		local result = {source = 'f14_mission_plan', available = true, slots = {}, unknown_slots = {}}
		local gotStations, stations = base.pcall(captureFixedTacanStations)
		if gotStations then result.fixed_beacons = stations end
		local converter = api.LoLoCoordinatesToGeoCoordinates or api.LoCoordinatesToGeoCoordinates
		local function add(slot, point, provenance)
			if base.type(point) ~= 'table' or base.type(point.x) ~= 'number' or base.type(point.y) ~= 'number'
				or point.x ~= point.x or point.y ~= point.y then return false end
			local converted, geo = base.pcall(converter, point.x, point.y)
			if not converted or base.type(geo) ~= 'table' or base.type(geo.latitude) ~= 'number' or base.type(geo.longitude) ~= 'number'
				or geo.latitude ~= geo.latitude or geo.longitude ~= geo.longitude or geo.latitude < -90 or geo.latitude > 90
				or geo.longitude < -180 or geo.longitude > 180 then return false end
			local row = {slot = slot, latitude_deg = geo.latitude, longitude_deg = geo.longitude, provenance = provenance}
			if provenance.kind ~= 'named' and base.type(point.alt) == 'number' and point.alt == point.alt
				and point.alt > -base.math.huge and point.alt < base.math.huge
				and (point.alt_type == 'BARO' or point.alt_type == 'RADIO') then
				row.planned_altitude_m, provenance.alt_type = point.alt, point.alt_type
			end
			result.slots[#result.slots + 1] = row
			return true
		end
		local first = keys[1] and points[keys[1]]
		local departureTypes = {TakeOff = true, TakeOffParking = true, TakeOffParkingHot = true, TakeOffGround = true, TakeOffGroundHot = true}
		local departure = base.type(first) == 'table' and departureTypes[first.type]
		if departure then
			local count = 0
			for _, key in base.ipairs(keys) do
				local point = points[key]
				if base.type(point) ~= 'table' then return unavailable end
				if point.type == 'Turning Point' and count < 3 then
					count = count + 1
					local slot = 'WAY PT ' .. count
					if not add(slot, point, {kind = 'route', index = key, point_type = point.type}) then
						result.unknown_slots[#result.unknown_slots + 1] = slot
					end
				end
			end
		else
			for i = 1, 3 do result.unknown_slots[#result.unknown_slots + 1] = 'WAY PT ' .. i end
		end
		local hasLanding = false
		for _, key in base.ipairs(keys) do
			if base.type(points[key]) == 'table' and points[key].type == 'Land' then hasLanding = true end
		end
		if departure and first.linkUnit and not hasLanding then
			if not add('HB', first, {kind = 'route_candidate', index = keys[1], point_type = first.type}) then
				result.unknown_slots[#result.unknown_slots + 1] = 'HB'
			end
		else result.unknown_slots[#result.unknown_slots + 1] = 'HB' end
		local named = selected.NavTargetPoints
		if named ~= nil and base.type(named) ~= 'table' then return unavailable end
		local wanted, seen, scannedTargets = {FP = true, IP = true, DP = true, HA = true, ST = true}, {}, 0
		for _, point in base.pairs(named or {}) do
			scannedTargets = scannedTargets + 1
			if scannedTargets > 128 or base.type(point) ~= 'table' then return unavailable end
			local slot = point.text_comment
			if wanted[slot] then
				if seen[slot] then return unavailable end
				if not add(slot, point, {kind = 'named', text_comment = slot}) then
					result.unknown_slots[#result.unknown_slots + 1] = slot
				end
				seen[slot] = true
			end
		end
		if data.pUnit ~= unit or base.env.mission ~= mission or api.LoIsOwnshipExportAllowed() ~= true then return unavailable end
		return result
	end
	local ok, plan = base.pcall(readPlan)
	return ok and plan or unavailable
end

local navigationPublicationTime, navigationPublicationRegistration = -base.math.huge, nil
local function publishNavigationSources()
	local registration = bridges.state.registration
	if not registration or not registration.alive or not registration.player then return end
	local now = socket.gettime()
	if navigationPublicationRegistration == registration and now - navigationPublicationTime < 2 then return end
	navigationPublicationRegistration, navigationPublicationTime = registration, now
	local gameTime = captureGameTime()
	local function finite(v) return base.type(v) == 'number' and v == v and v ~= base.math.huge and v ~= -base.math.huge end
	local function position(lat, lon)
		if finite(lat) and finite(lon) and lat >= -90 and lat <= 90 and lon >= -180 and lon <= 180 then
			return {latitude_deg = lat, longitude_deg = lon}
		end
	end
	local function unavailable(source, reason)
		return {source = source, available = false, references = {}, omitted_count = 0, limitations = {reason}}
	end
	local bullseye = unavailable('own_coalition_bullseye', 'Own-coalition bullseye coordinates unavailable')
	local airfields = unavailable('terrain_airfield', 'Land-airfield source or coordinate converter unavailable')
	local api = base.Export or {}
	local permitted, allowed = base.pcall(api.LoIsOwnshipExportAllowed)
	if permitted and allowed == true then
		local gotSide, side = base.pcall(function() return data.pUnit:getCoalition() end)
		if gotSide and (side == 1 or side == 2) and base.coalition then
			local gotPoint, point = base.pcall(base.coalition.getMainRefPoint, side)
			if gotPoint and base.type(point) == 'table' and finite(point.x) and finite(point.z) then
				local converted, geo = base.pcall(api.LoLoCoordinatesToGeoCoordinates or api.LoCoordinatesToGeoCoordinates, point.x, point.z)
				local p = converted and base.type(geo) == 'table' and position(geo.latitude, geo.longitude)
				if p then
					bullseye = {source = 'own_coalition_bullseye', available = true, omitted_count = 0,
						references = {{id = 'bullseye:' .. side, label = 'Own-coalition bullseye', kind = 'bullseye',
							meaning = 'fixed_reference', position = p}},
						limitations = {'Mission bullseye; not an edited cockpit YY point'}}
				end
			end
		end
		local gotTerrain, terrain = base.pcall(base.require, 'terrain')
		if gotTerrain and base.type(terrain) == 'table' and base.type(terrain.convertMetersToLatLon) == 'function' then
			local gotFields, fields = base.pcall(terrain.GetTerrainConfig, 'Airdromes')
			if gotFields and base.type(fields) == 'table' then
				airfields = {source = 'terrain_airfield', available = true, references = {}, omitted_count = 0,
					limitations = {'Land-airfield reference points; not runway thresholds, allegiance or landing availability'}}
				local keys, scanned = {}, 0
				for key in base.pairs(fields) do
					scanned = scanned + 1
					if scanned > 128 then
						airfields.omitted_count = airfields.omitted_count + 1
						airfields.limitations[#airfields.limitations + 1] = 'Airfield scan bounded; omitted count is a lower bound'
						break
					end
					if finite(key) and key >= 0 and key <= 9007199254740991 and key % 1 == 0 then keys[#keys + 1] = key
					else airfields.omitted_count = airfields.omitted_count + 1 end
				end
				base.table.sort(keys)
				for _, key in base.ipairs(keys) do
					local row = fields[key]
					local ref = base.type(row) == 'table' and row.reference_point
					local p
					if base.type(ref) == 'table' and finite(ref.x) and finite(ref.y) then
						local converted, lat, lon = base.pcall(terrain.convertMetersToLatLon, ref.x, ref.y)
						if converted then p = position(lat, lon) end
					end
					if p then
						local id = 'airfield:' .. base.string.format('%.0f', key)
						local label = row.display_name or (base.type(row.names) == 'table' and row.names.en)
						if base.type(label) == 'string' then label = stateJsonUtf8(label) end
						if base.type(label) ~= 'string' or #label == 0 or #label > 128 or label:find('[%c]') then label = 'Airfield ' .. key end
						airfields.references[#airfields.references + 1] = {id = id, label = label, kind = 'airfield',
							meaning = 'fixed_reference', position = p}
					else airfields.omitted_count = airfields.omitted_count + 1 end
				end
			end
		end
	else
		bullseye.limitations, airfields.limitations = {'Ownship export permission unavailable'}, {'Ownship export permission unavailable'}
	end
	for _, payload in base.ipairs({bullseye, airfields}) do
		-- Bound escaped wire bytes as well as rows before adding the envelope.
		while #payload.references > 0 and #referenceJson(payload) > 48000 do
			base.table.remove(payload.references)
			payload.omitted_count = payload.omitted_count + 1
		end
		if registration.sequence >= 9007199254740991 then closeStateBridge(); return end
		registration.sequence = registration.sequence + 1
		envelope(bridges.state, registration, registration.sequence, 'references', nil, payload, gameTime)
	end
	local plan = captureF14MissionPlan()
	observePlayerSeat('mission_plan_capture')
	if not registration.alive or bridges.state.registration ~= registration then return end
	if registration.sequence >= 9007199254740991 then closeStateBridge(); return end
	registration.sequence = registration.sequence + 1
	envelope(bridges.state, registration, registration.sequence, 'references', nil, plan, gameTime)
end

local navigationProbeTime = -base.math.huge
local function probeNavigationSources()
	local now = socket.gettime()
	if not traceEnabled or now - navigationProbeTime < 2 then return end
	navigationProbeTime = now
	local api = base.Export or {}
	local permitted, allowed = base.pcall(api.LoIsOwnshipExportAllowed)
	if not permitted or allowed ~= true then producerTrace('navigation_sources status=restricted'); return end
	local gotSide, side = base.pcall(function() return data.pUnit:getCoalition() end)
	local point
	if gotSide and (side == 1 or side == 2) and base.coalition then
		local ok, value = base.pcall(base.coalition.getMainRefPoint, side)
		if ok and base.type(value) == 'table' then point = value end
	end
	local convert = api.LoLoCoordinatesToGeoCoordinates or api.LoCoordinatesToGeoCoordinates
	local geographic
	if point then
		local ok, value = base.pcall(convert, point.x, point.z)
		if ok and base.type(value) == 'table' then geographic = value end
	end
	producerTrace('navigation_bullseye status=' .. (point and 'observed' or 'unavailable')
		.. ' side=' .. base.tostring(gotSide and side or 'unknown')
		.. ' x=' .. base.tostring(point and point.x) .. ' y=' .. base.tostring(point and point.y)
		.. ' z=' .. base.tostring(point and point.z)
		.. ' latitude_deg=' .. base.tostring(geographic and geographic.latitude)
		.. ' longitude_deg=' .. base.tostring(geographic and geographic.longitude))
	local gotTerrain, terrain = base.pcall(base.require, 'terrain')
	local airdromes
	if gotTerrain and base.type(terrain) == 'table' then
		local ok, value = base.pcall(terrain.GetTerrainConfig, 'Airdromes')
		if ok and base.type(value) == 'table' then airdromes = value end
	end
	local keys, scanned = {}, 0
	for key in base.pairs(airdromes or {}) do
		scanned = scanned + 1
		if scanned > 128 then break end
		if base.type(key) == 'number' then keys[#keys + 1] = key end
	end
	base.table.sort(keys)
	producerTrace('navigation_airfields status=' .. (airdromes and 'observed' or 'unavailable') .. ' count=' .. #keys)
	for index = 1, base.math.min(#keys, 3) do
		local row = airdromes[keys[index]]
		local ref = base.type(row) == 'table' and row.reference_point or nil
		if base.type(ref) ~= 'table' then ref = nil end
		local latitude, longitude
		if base.type(ref) == 'table' then
			local ok, lat, lon = base.pcall(terrain.convertMetersToLatLon, ref.x, ref.y)
			if ok then latitude, longitude = lat, lon end
		end
		producerTrace('navigation_airfield id=' .. base.tostring(keys[index])
			.. ' x=' .. base.tostring(ref and ref.x) .. ' y=' .. base.tostring(ref and ref.y)
			.. ' latitude_deg=' .. base.tostring(latitude) .. ' longitude_deg=' .. base.tostring(longitude))
	end
end

local function processVaicomFrame()
	if not lifecycle.active then return end
	-- Existing radio transport must drain even while cockpit/control sockets
	-- await fresh simulation progress after a seat change.
	local hadRadio = bridges.radio.socket ~= nil
	if hadRadio then
		local ok = base.pcall(pumpBridge, bridges.radio, 'kiki_panel_radio')
		if not ok then closeBridge(bridges.radio) end
	end
	-- Validate the mission before touching the device queue or receiving input.
	if not data.initialized or not data.pUnit then
		cancelPendingCommands()
		closeSockets()
		lifecycle.lastModelTime = nil
		lifecycle.lastUnit = nil
		lifecycle.lastSeatRevision = nil
		return
	end
	local now = base.Export and readSeconds(base.Export.LoGetModelTime)
	local previousModelTime = lifecycle.lastModelTime
	local _, seatRevision = observePlayerSeat('frame')
	if now and previousModelTime and now < previousModelTime then
		cancelPendingCommands(); closeSockets(); lifecycle.nextRetry = nil
	elseif (lifecycle.lastUnit and lifecycle.lastUnit ~= data.pUnit)
		or (lifecycle.lastSeatRevision ~= nil and lifecycle.lastSeatRevision ~= seatRevision) then
		producerTrace('polled_binding_invalidation', radioGeneration and radioGeneration.id)
		cancelPendingCommands()
		closeCockpitSockets()
		lifecycle.nextRetry = nil
	end
	-- Keep the rewind boundary across a failed observation.
	if now then lifecycle.lastModelTime = now end
	lifecycle.lastUnit = data.pUnit
	lifecycle.lastSeatRevision = seatRevision
	if not lifecycle.ready then
		-- Panel initialization precedes Export.lua autostarts. Wait for actual
		-- simulation progress so child processes cannot inherit these sockets.
		if not now or not previousModelTime or now <= previousModelTime then return end
		if not openSockets() then return end
	end
	pumpBridges(hadRadio)
	publishNavigationSources()
	probeNavigationSources()
	if base.vaicom and base.vaicom.devicecontrol and base.vaicom.devicecontrol.busy then
		local now = base.Export.LoGetModelTime and base.Export.LoGetModelTime() or 0
		while #base.vaicom.devicecontrol.queue > 0 and base.vaicom.devicecontrol.queue[1].executeAt <= now do
			local action = base.table.remove(base.vaicom.devicecontrol.queue, 1)
			local dev = base.GetDevice(action.device)
			if dev and dev.performClickableAction then
				dev:performClickableAction(action.command, action.value)
			end
		end
		if #base.vaicom.devicecontrol.queue == 0 then
			base.vaicom.devicecontrol.busy = false
			socket.try(base.vaicom.sender:send(base.vaicom.flags.raw))
		end
	end
	if base.vaicom and base.vaicom.receiver and data.initialized and data.pUnit then 
		if RemoteInputs() then 	
			base.vaicom.flags.remote = true
			ProcessRemoteCommand()
		else
			if data.initialized then 
				if base.vaicom.flags.remote then
					base.vaicom.flags.remote = false	
					return	
				end
			end
		end
	end
end
local function vaicom_loop()
	local ok, err = base.pcall(processVaicomFrame)
	if not ok then
		cancelPendingCommands()
		closeSockets()
		lifecycle.nextRetry = socket.gettime() + 1
		lifecycleLog("Frame failed; restarting sockets: " .. errorMessage(err), true)
	end
end
base.vaicom.config = {
	sendaddress 		= "127.0.0.1", 
	sendport 			= 33492,
	sendtimeout 		= 0,
	receiveaddress 		= "127.0.0.1",
	receiveport 		= 33334,
	receivetimeout 		= 0,
	relayaddress 		= dcsoptions.getOption("plugins.VAICOM.VAICOMClientIP") or "127.0.0.1",
	relayport 			= 44111,
	relaytimeout 		= 0,
}
base.vaicom.flags = {
	raw					= 4000,
	remote				= false,
}
base.vaicom.settings = {
	
	menuinvisible			= false,
	redirect_world_speech	= false,
	operatedial				= false,
	playervoicedisabled		= false,
	forcelanguage			= false,
	forcedlanguage 			= 'ENG',
	forcenatoatcnames		= false,
	forcecallsigns			= false,
	forcedcallsigns			= 'ENG',
	carriersuppressauto		= false,

}
base.vaicom.messagetype = {
	undefined			= "sim.undefined",
	settingschange 		= "sim.changesettings",	
	requestupdate 		= "mission.player.requestupdate",
	requestdevstate 	= "mission.player.requestdevstate",
	devicecontrol  		= "mission.player.devicecontrol",	
	commandsequence 	= "mission.player.cmdsequence",
	actionsequence  	= "mission.player.actionsequence",
	aicomms 			= "mission.player.aicomms",
}
base.vaicom.categories = {
	recipient = {					
				Player 		= "Player",
				Flight		= "Flight",
				JTAC		= "JTAC",
				ATC			= "ATC",			
				AWACS		= "AWACS",
				Tanker		= "Tanker",
				Crew		= "Crew",
				Aux			= "Aux",
				Cargo		= "Cargo",
				Allies		= "Allies",
				Moose		= "Moose", -- Adding Moose
				},		
	coalitions = {	
					[0] 	= "neutral",
					[1] 	= "red",
					[2] 	= "blue",	
				},		
}
base.vaicom.properties = {
	range = function(Locator)
		local range = 0
		if Locator ~= nil then
			local selfPoint = data.pUnit and data.pUnit:getPosition().p 
			if not selfPoint then
				selfPoint = Locator:getPoint()
			end
			local ipoint = Locator:getPoint()
			local distsq = (ipoint.x - selfPoint.x) * (ipoint.x - selfPoint.x) + (ipoint.z - selfPoint.z) * (ipoint.z - selfPoint.z)
			range = base.math.floor(base.math.sqrt(distsq))
		end
		return range
	end,
	pos = function(Locator)
		if Locator ~= nil and Locator.getPoint then
			return Locator:getPoint()
		else
			return nil
		end
	end,
	displayname = function(Locator)
		displaystr = Locator:getDesc() and Locator:getDesc().displayName or "unknown"
		return displaystr
	end,
	typename = function(Locator)
		local displaystr = "unknown"
		if Locator:getDesc() ~= nil then
			displaystr = Locator:getDesc().typeName
		end
		return displaystr
	end,
	attributes = function(Locator)
		local attr = {}
		if Locator:getDesc().attributes then
			attr = Locator:getDesc().attributes
		end
		return attr
	end,
	description = function(Locator)
	local descr = {}
		if Locator:getDesc() then
			descr = Locator:getDesc()
		end
	return descr
	end,
	missioncallsign = function(Locator)
		local callsignStr = "unknown"
		local UnitCommunicator = nil
		if Locator ~= nil then
			UnitCommunicator = Locator:getCommunicator()
		end
		if UnitCommunicator then
			local useprotocol = base.speech.defaultProtocol
			if base.vaicom.settings.forcecallsigns then
				local callsignStr1 
				local callsignStr2
				if base.vaicom.settings.forcedcallsigns == 'RUS' then  
					base.common.hasNumericCallsign = function(pUnit)
						return true
					end
					callsignStr1 = base.speech.protocols[useprotocol]:makeCallsignString(UnitCommunicator) or "unknown"
					base.common.hasNumericCallsign = function(pUnit)
						return false
					end
					callsignStr2 = base.speech.protocols[useprotocol]:makeCallsignString(UnitCommunicator) or "unknown"
					callsignStr = callsignStr1.." ("..callsignStr2..")"	
				else
					base.common.hasNumericCallsign = function(pUnit)
						return base.vaicom.settings.forcedcallsigns == 'RUS'
					end
					callsignStr = base.speech.protocols[useprotocol]:makeCallsignString(UnitCommunicator) or "unknown"
				end
			else
				base.common.hasNumericCallsign = function(pUnit)
					local country = pUnit:getCountry()
					local forcesName = pUnit:getForcesName()
					return 	country == base.country.RUSSIA or
							country == base.country.UKRAINE or
							country == base.country.BELARUS or
							country == base.country.INSURGENTS or
							country == base.country.ABKHAZIA or
							country == base.country.SOUTH_OSETIA or
							country == base.country.CHINA or
							country == base.country.VIETNAM or 
							country == base.country.USSR or
							country == base.country.YUGOSLAVIA or
							country == base.country.GDR
							--or (country == nations.USA and forcesName == 'NAVY')	-- TODO: Make correct Numeric Callsign for US NAVY
				end
				callsignStr = base.speech.protocols[useprotocol]:makeCallsignString(UnitCommunicator) or "unknown"	
			end
		end
		return callsignStr
	end,
	objectcallsign = function(Locator)
		local callsignStr = nil
		local UnitCallsign = nil
		if Locator ~= nil then
			UnitCallsign = Locator:getCallsign()
		end
		if UnitCallsign then
			callsignStr = base.tostring(UnitCallsign)		
		else 
			callsignStr = "unknown"
		end
		return callsignStr
	end,
	id = function(Locator)
		local ID = nil	
		if Locator ~= nil then
			ID = Locator.id_	
		end	
		return ID	
	end,
	modulation = function(Locator)
		local UnitCommunicator = nil
		local Modulation = nil
		local Modulationstr = "XX"
		if Locator ~= nil then
			Modulation  = Locator:getCommunicator():getModulation()
		end
		if Modulation == base.Communicator.MODULATION_AM then Modulationstr = "AM" end
		if Modulation == base.Communicator.MODULATION_FM then Modulationstr = "FM" end
		return Modulationstr
	end,
	frequency = function(Locator)
		local UnitCommunicator
		local Frequency = "0"
		if Locator ~= nil then
			UnitCommunicator = Locator:getCommunicator()
		end
		if UnitCommunicator then
			Frequency = UnitCommunicator:getFrequency() or "0"		
		else 
			Frequency = "0"
		end
		return Frequency
	end,
	altfreq = function(Locator)
		local UnitCommunicator = nil
		local FreqTbl = {}
		local counter = 0
		if Locator ~= nil then
			UnitCommunicator = Locator:getCommunicator()
		end
		if UnitCommunicator then
			counter = UnitCommunicator:countTransivers()
		end
		for i = 0, counter-1 do
			FreqTbl[i] = UnitCommunicator:getFrequency(i) or nil 	
		end
		return FreqTbl
	end,
	freqmods = function(Locator)
		local UnitCommunicator = nil
		local FreqTbl = {}
		local counter = 0
		if Locator ~= nil then
			UnitCommunicator = Locator:getCommunicator()
		end
		if UnitCommunicator then
			FreqTbl = UnitCommunicator:getFrequenciesModulations()
		end
		return FreqTbl
	end,
	human = function(Locator)
		return Locator.getPlayerName and Locator:getPlayerName() and true or false		
	end,
	playerid = function(Locator)
		return Locator.getPlayerName and Locator:getPlayerName() or "" 	
	end,
	commstatus = function(Locator)
		local State = nil
		local UnitCommunicator =nil
		local Statestring = "unknown"
		if Locator ~= nil then
			UnitCommunicator = Locator:getCommunicator()
		end
		if UnitCommunicator then
			State = getRecepientState(UnitCommunicator)
		else
			State = RecepientState.VOID 
		end
		if State == RecepientState.VOID 				then Statestring = "n/a" 			end
		if State == RecepientState.TUNED 				then Statestring = "TUNED" 			end
		if State == RecepientState.CAN_BE_TUNED 		then Statestring = "can be tuned" 	end
		if State == RecepientState.CANNOT_BE_TUNED 		then Statestring = "not tuned" 		end	
		return Statestring
	end,
	coalition = function(Locator)
		local returnstr ="unknown"
		local Coalition = nil
		if Locator ~= nil then
		Coalition = Locator:getCoalition()
		end
		if Coalition == base.coalition.side.NEUTRAL then returnstr = "NEUTRAL" end
		if Coalition == base.coalition.side.BLUE then returnstr = "BLUE" end
		if Coalition == base.coalition.side.RED then returnstr = "RED" end 
		return returnstr
	end,
	hasradio = function(Locator)
		local result = false
		if Locator:getCommunicator() then
			if Locator:getCommunicator():hasTransiver() then
			result = true
			end
		end
		return result
	end,
	isplayerunit = function(Locator)
	local playerunitID = data.pUnit.id_
	local locatorID = Locator.id_
	return locatorID == playerunitID
	end,
	refuelable = function(Locator)
		return Locator:getDesc().attributes.Refuelable
	end,
}
base.vaicom.helper = {	
	sortby ={
			index = function (l, r)
				return false
			end,
			distance = function (l, r)				
				local lcomp  = base.vaicom.properties.range(l)
				local rcomp  = base.vaicom.properties.range(r)
				return lcomp < rcomp
			end,
			},
	tablelength = function(inputlist)
		local count = 0
		if inputlist ~= nil and base.type(inputlist) == 'table'  then
				for _ in base.pairs(inputlist) do count = count + 1 end	
		end
		return count
	end,
	mergetables = function(A,B)
		local mergetable = {}		 
		if A ~= {} and base.type(A) == 'table' and #A then
			for n,k in base.pairs(A) do
				base.table.insert(mergetable,k)
			end
		end
		if B ~= {} and base.type(B) == 'table' and #B then
			for n,k in base.pairs(B) do
				base.table.insert(mergetable,k)
			end
		end
		return mergetable
	end,
	messagekey = function(id)
		for a,b in base.pairs(base.Message) do
		  if b == id then
			return a
		  end
		end
	end,
	
}
base.vaicom.filter = {
	hasradio = function(Units)
		local Collection = {}
		if base.vaicom.helper.tablelength(Units) > 0 then
			for i, unit in base.pairs(Units) do
				local communicator = unit:getCommunicator()
				if communicator ~= nil and communicator:hasTransiver() then
					base.table.insert(Collection, unit)
				end	
			end
		end					
		return Collection
	end,
	isAirfield = function(Units)
		local Collection = {}
		if base.vaicom.helper.tablelength(Units) > 0 then
			for i, unit in base.pairs(Units) do
				if unit:getDesc().category == 0 then
					base.table.insert(Collection, unit)
				end	
			end	
		end
		return Collection
	end,	
	isFarp = function(Units)
		local Collection = {}
		if base.vaicom.helper.tablelength(Units) > 0 then
			for i, unit in base.pairs(Units) do
				if unit:getDesc().category == 1 then
					base.table.insert(Collection, unit)
				end	
			end	
		end
		return Collection
	end,			
	isShip = function(Units)
		local Collection = {}
		if base.vaicom.helper.tablelength(Units) > 0 then
			for i, unit in base.pairs(Units) do
				if unit:getDesc().attributes.Ships or unit:getDesc().category and unit:getDesc().category == 2 then
					base.table.insert(Collection, unit)
				end	
			end	
		end
		return Collection
	end,
	isHuman = function(Units)
		local Collection = {}
		if base.vaicom.helper.tablelength(Units) > 0 then
			for i, unit in base.pairs(Units) do
				if unit.getPlayerName and unit:getPlayerName() then
					base.table.insert(Collection, unit)
				end	
			end	
		end
		return Collection
	end,
	}
base.vaicom.objects = {
	localRadios = function() 
		local Collection = {}
		if data.communicators ~= {} and base.vaicom.helper.tablelength(data.communicators) > 0 then
		Collection = data.communicators
		else
		Collection = {}
		end
		return Collection
	end,
	localPlayers = function()
		local Collection = {}
		base.table.insert(Collection, data.pUnit)
		return Collection
	end,
	localWingmen = function()
		local Collection = {}
		for i =1,4 do
			local wingman = data.pUnit and data.pUnit:getGroup():getUnit(i)
			if wingman then 
			base.table.insert(Collection, wingman)
			end
		end
		return Collection
	end,	
	localJTACs = function(getside)
		local Collection = {}	
			Collection = rosterSource(base.coalition.getServiceProviders(getside, base.coalition.service.FAC))
		return Collection
	end,	
	localATCs = function(getside)
		local Collection = {}
			Collection = rosterSource(base.coalition.getServiceProviders(getside, base.coalition.service.ATC))
		return Collection	
	end,
	localAWACSs = function(getside)
		local Collection = {}
			Collection = rosterSource(base.coalition.getServiceProviders(getside, base.coalition.service.AWACS))
		return Collection
	end,	
	localTankers = function(getside)
		local Collection = {}
			Collection = rosterSource(base.coalition.getServiceProviders(getside, base.coalition.service.TANKER))
		return Collection
	end,	
	localCrew = function(getside)
		local Collection = {}
		return Collection
	end,
	localAux = function(getside)
		local Collection = {}
		return Collection
	end,	
	localCargo = function(getside)
		local Collection = {}
		return Collection
	end,
	localMoose = function(getside) -- Add Moose
		local Collection = {}
		return Collection
	end,
	localAllies = function(getside)
		local Collection = {}
			Collection = rosterSource(base.coalition.getPlayers and base.coalition.getPlayers(getside))
		return Collection
	end,	
}
base.vaicom.list = {
	localRadios = function()
		local Listing = {}
		Listing = base.vaicom.helper.mergetables(Listing, base.vaicom.objects.localRadios())
		return Listing
	end,		
	localPlayers = function()
		local Listing = {}
		Listing = base.vaicom.helper.mergetables(Listing, base.vaicom.objects.localPlayers())
		return Listing
	end,
	localWingmen = function(selectstr)											
		local Listing = {}
			Listing = base.vaicom.helper.mergetables(Listing, base.vaicom.objects.localWingmen())
		if not selectstr or selectstr == "radio" then
			Listing = base.vaicom.filter.hasradio(Listing)
		end
		return Listing
	end,
	localJTACs = function(selectstr)
		local Listing = {}
		local coalition = data.pUnit and data.pUnit:getCoalition()
		if coalition then
			Listing = base.vaicom.helper.mergetables(Listing, base.vaicom.objects.localJTACs(coalition))
		end
		if not selectstr or selectstr =="radio" then
			Listing = base.vaicom.filter.hasradio(Listing)
		end
		return Listing
	end,	
	localATCs = function(selectstr)											
		local Listing = {}
		local coalition = data.pUnit and data.pUnit:getCoalition()			
		if coalition then
			Listing = base.vaicom.helper.mergetables(Listing, base.vaicom.objects.localATCs(base.coalition.side.NEUTRAL))
			Listing = base.vaicom.helper.mergetables(Listing, base.vaicom.objects.localATCs(coalition))
		end
		if not selectstr or selectstr == "radio" then
			Listing = base.vaicom.filter.hasradio(Listing)
		end
		return Listing
	end,
	localAWACSs = function(selectstr)
		local Listing = {}
		local coalition = data.pUnit and data.pUnit:getCoalition()
		if coalition then
			Listing = base.vaicom.helper.mergetables(Listing, base.vaicom.objects.localAWACSs(coalition))
		end
		if not selectstr or selectstr == "radio" then
			Listing = base.vaicom.filter.hasradio(Listing)
		end
		return Listing
	end,	
	localTankers = function(selectstr)
		local Listing = {}
		local coalition = data.pUnit and data.pUnit:getCoalition()
		if coalition then
			Listing = base.vaicom.helper.mergetables(Listing, base.vaicom.objects.localTankers(coalition))
		end
		if not selectstr or selectstr == "radio" then
			Listing = base.vaicom.filter.hasradio(Listing)
		end
		return Listing
	end,
	localCrew = function(selectstr)
		local Listing = {}
		return Listing
	end,	
	localAux = function(selectstr)
		local Listing = {}
		return Listing
	end,	
	localCargo = function(selectstr)
		local Listing = {}
		local coalition = data.pUnit and data.pUnit:getCoalition()
		if coalition then
			Listing = base.vaicom.helper.mergetables(Listing, base.vaicom.objects.localCargo(coalition))
		end
		return Listing
	end,
	localMoose = function(selectstr) -- Add Moose
		local Listing = {}
		return Listing
	end,
	localAllies = function(selectstr)
		local Listing = {}
		local coalition = data.pUnit and data.pUnit:getCoalition()
		if coalition then
			Listing = base.vaicom.helper.mergetables(Listing, base.vaicom.objects.localAllies(coalition))
		else collectedRoster = false end
		return Listing
	end,
}
base.vaicom.get = { 
	serverdata  ={	
		dcsversion = function()
			local fullversionstring = base.tostring(base._ED_VERSION)
			local versionnumber = base.string.sub(fullversionstring,5,9) or "X.X"
			return versionnumber
		end,				
				}, 		
	missiondata ={	
		listby ={					
				Radio 	= function(sortfunction)
					local Stack = base.vaicom.list.localRadios()
					if Stack ~=nil and #Stack > 1 then base.table.sort(Stack, sortfunction) end 								
					return Stack
				end,					
				Player 	= function(sortfunction)
					local Stack = base.vaicom.list.localPlayers()
					if Stack ~=nil and #Stack > 1 then base.table.sort(Stack, sortfunction) end 			
					return Stack
				end,
				Flight 	= function(sortfunction, radio)
					local Stack = base.vaicom.list.localWingmen(radio)				
					if Stack ~=nil and #Stack > 1 then base.table.sort(Stack, sortfunction) end 								
					return Stack
				end,		
				JTAC 	= function(sortfunction, radio)
					local Stack = base.vaicom.list.localJTACs(radio)		
					if Stack ~=nil and #Stack > 1 then base.table.sort(Stack, sortfunction) end 	
					return Stack
				end,									
				ATC 	= function(sortfunction, radio)
					local Stack = base.vaicom.list.localATCs(radio)		
					if Stack ~=nil and #Stack > 1 then base.table.sort(Stack, sortfunction) end 
					return Stack
				end,									
				AWACS 	= function(sortfunction, radio)
					local Stack = base.vaicom.list.localAWACSs(radio)		
					if Stack ~=nil and #Stack > 1 then base.table.sort(Stack, sortfunction) end 
					return Stack
				end,
				Tanker 	= function(sortfunction, radio)
					local Stack = base.vaicom.list.localTankers(radio)		
					if Stack ~=nil and #Stack > 1 then base.table.sort(Stack, sortfunction) end 
					return Stack							
				end,
				Crew 	= function(sortfunction, radio)
					local Stack = base.vaicom.list.localCrew(radio)
					return Stack							
				end,
				Aux 	= function(sortfunction, radio)
					local Stack = base.vaicom.list.localAux(radio)
					return Stack	
				end,
				Cargo 	= function(sortfunction, radio)
					local Stack = base.vaicom.list.localCargo(radio)
					return Stack	
				end,
				Moose 	= function(sortfunction, radio) -- Add Moose
					local Stack = base.vaicom.list.localMoose(radio)
					return Stack	
				end,
				Allies  = function(sortfunction, radio)
					local Stack = base.vaicom.list.localAllies(radio)
					return Stack	
				end,
				},
				markers = function()
					local count = 0
					local Stack = base.world.getMarkPanels()
					if #Stack > 0 then
						for i= 1,#Stack do
							count = count + 1
						end
					end
					return count
				end,				
			  },
}
base.vaicom.set = {
	VoIP 		= function(setmode)
		setVoIP(setmode)
	end,
	easycomms 	= function(setmode)
		setEasyComm(setmode)
	end,		
	pause 		= function(setmode)
		base.DCS.setPause(setmode)
	end,
	debugmode 	= function(setmode)
		if setmode ~= base.vaicom.state.debugmode then
			base.vaicom.state.debugmode = setmode
			dcsoptions.setOption("plugins.VAICOM.VAICOMDebugModeEnabled", setmode)
		end
	end,	
}
base.vaicom.state = {
		debugmode 				= false,
		dcsversion 				= base.vaicom.get.serverdata.dcsversion(),
		root 					= base.tostring(base.lfs.writedir()),
		currentdir 				= base.tostring(base.lfs.currentdir()),
		easycomms				= data.radioAutoTune or base.DCS.getMissionOptions().difficulty.easyCommunication or true,
		riostate				= {},
		options					= {},
		currentspeech			= {},
		pause 					= false, 
		theatre					= "",
		multiplayer				= false,
		vrmode					= false,
		menuhold				= false,
		dcsid					= false,
		dcsmodulecat			= false,
		airborne				= false, 
		timer					= 0,
		playerunit				= data.pUnit,
		payload					= {},
		bpos					= {},
		cpos					= {},
		playercoalition			= base.coalition.side.NEUTRAL,			
		rawcommand 				= base.vaicom.flags.raw,
		menuaux					= {}, 
		menucargo				= {},
		menumoose				= {}, -- Add Moose
		activemessage			= {},
		availableradios			= {},
		messagesent				= false,
		availablerecipients 	=   {
									Player 			= {}, 
									Flight 			= {}, 
									JTAC			= {}, 
									ATC				= {},
									AWACS			= {}, 
									Tanker			= {},
									Crew			= {},
									Aux				= {},
									Moose		    = {}, -- Add moose
									Cargo			= {},
									Allies			= {},									
									},								
		availabilitycounter = 		{		
									Player 			= 0, 
									Flight 			= 0, 
									JTAC			= 0, 
									ATC				= 0, 
									AWACS			= 0, 
									Tanker			= 0,
									Crew			= 0,
									Aux				= 0,
									Moose			= 0, -- Add Moose
									Cargo			= 0,
									Allies			= 0,									
									},
		selectedrecipients = 		{												
									[base.vaicom.categories.recipient.Player] 	= nil,
									[base.vaicom.categories.recipient.Flight] 	= nil,
									[base.vaicom.categories.recipient.JTAC] 	= nil,
									[base.vaicom.categories.recipient.ATC] 		= nil,									
									[base.vaicom.categories.recipient.AWACS] 	= nil,
									[base.vaicom.categories.recipient.Tanker] 	= nil,
									[base.vaicom.categories.recipient.Crew] 	= nil,
									[base.vaicom.categories.recipient.Aux] 		= nil,
									[base.vaicom.categories.recipient.Moose] 	= nil, -- Add Moose
									[base.vaicom.categories.recipient.Cargo] 	= nil,
									[base.vaicom.categories.recipient.Allies] 	= nil,										
									},																	
		update =					{		
			all = function()
				collectedSeatRevision = nil
				collectedRoster = data.initialized and data.pUnit ~= nil
				local _, seatRevision = observePlayerSeat('collection_begin')
				local gameTime, start = captureGameTime()
				collectedFrame = beginStateFrame(gameTime)
				base.vaicom.state.timer								= data.initialized and gameTime and gameTime.elapsed_s
				base.vaicom.state.tod								= data.initialized and start
				base.vaicom.state.playerunit 						= data.initialized and data.pUnit
				base.vaicom.state.payload 							= data.initialized and base.Export.LoGetPayloadInfo()
				base.vaicom.state.bpos								= data.initialized and base.Export.LoGetSelfData() and base.Export.LoGetSelfData().Position or nil
				base.vaicom.state.cpos.type							= data.initialized and base.view.getCamType()
				base.vaicom.state.cpos.loc							= data.initialized and base.view.getCamPoint()
				base.vaicom.state.playercoalition 					= data.pUnit and base.DCS.getPlayerCoalition() or base.coalition.side.NEUTRAL	
				base.vaicom.state.riostate.canopy					= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.Export.LoGetMechInfo().canopy and (base.Export.LoGetMechInfo().canopy.value >0)) or false
				base.vaicom.state.riostate.rdr						= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.GetDevice(0).get_argument_value and (base.GetDevice(0):get_argument_value(2012) >0)) or false
				base.vaicom.state.riostate.pdstt					= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.GetDevice(0).get_argument_value and (base.GetDevice(0):get_argument_value(11503) >0)) or false
				base.vaicom.state.riostate.pstt						= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.GetDevice(0).get_argument_value and (base.GetDevice(0):get_argument_value(11504) >0)) or false
				base.vaicom.state.riostate.amt						= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.GetDevice(0).get_argument_value and (base.GetDevice(0):get_argument_value(2022) == 0)) or false
				base.vaicom.state.riostate.tcn						= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.GetDevice(0).get_argument_value and (base.GetDevice(0):get_argument_value(374))) or 0
				base.vaicom.state.riostate.ics						= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.GetDevice(0).get_argument_value and (base.GetDevice(0):get_argument_value(2044) > -1)) or false
				base.vaicom.state.riostate.sngl						= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.GetDevice(0).get_argument_value and (base.GetDevice(0):get_argument_value(60) >0)) or false
				base.vaicom.state.riostate.jmr						= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.GetDevice(0).get_argument_value and (base.GetDevice(0):get_argument_value(151) ==1)) or false
				base.vaicom.state.riostate.AM182					= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.GetDevice(0).get_argument_value and (base.GetDevice(0):get_argument_value(359) ==1)) or false
				base.vaicom.state.riostate.ejsn						= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.GetDevice(0).get_argument_value and (base.GetDevice(0):get_argument_value(2049) ==1)) or false
				base.vaicom.state.riostate.markers					= base.vaicom.state.activemessage.AIRIO and (data.initialized and base.vaicom.get.missiondata.markers()) or 0
				base.vaicom.state.availablerecipients.Player 		= data.initialized and base.vaicom.get.missiondata.listby.Player(base.vaicom.helper.sortby.index)
				base.vaicom.state.availablerecipients.Flight 		= data.initialized and base.vaicom.get.missiondata.listby.Flight(base.vaicom.helper.sortby.index,	"radio")					
				base.vaicom.state.availablerecipients.JTAC			= data.initialized and base.vaicom.get.missiondata.listby.JTAC(base.vaicom.helper.sortby.distance,	"radio")
				base.vaicom.state.availablerecipients.ATC			= data.initialized and base.vaicom.get.missiondata.listby.ATC(base.vaicom.helper.sortby.distance, 	"radio")
				base.vaicom.state.availablerecipients.AWACS			= data.initialized and base.vaicom.get.missiondata.listby.AWACS(base.vaicom.helper.sortby.distance, "radio")
				base.vaicom.state.availablerecipients.Tanker		= data.initialized and base.vaicom.get.missiondata.listby.Tanker(base.vaicom.helper.sortby.distance,"radio") 
				base.vaicom.state.availablerecipients.Crew			= data.initialized and base.vaicom.get.missiondata.listby.Crew(base.vaicom.helper.sortby.distance, 	"radio") 
				base.vaicom.state.availablerecipients.Aux			= data.initialized and base.vaicom.get.missiondata.listby.Aux(base.vaicom.helper.sortby.distance, 	"radio")
				base.vaicom.state.availablerecipients.Moose			= data.initialized and base.vaicom.get.missiondata.listby.Moose(base.vaicom.helper.sortby.distance, "radio") -- Add moose
				base.vaicom.state.availablerecipients.Cargo			= data.initialized and base.vaicom.get.missiondata.listby.Cargo(base.vaicom.helper.sortby.distance, "radio")
				base.vaicom.state.availablerecipients.Allies		= data.initialized and base.vaicom.get.missiondata.listby.Allies(base.vaicom.helper.sortby.distance, "radio")				
				for recipientclass,_ in base.pairs(base.vaicom.state.availablerecipients) do
					base.vaicom.state.availabilitycounter[recipientclass] = base.vaicom.helper.tablelength(base.vaicom.state.availablerecipients[recipientclass])
				end
				base.vaicom.state.menuaux							= data.initialized and data.menuOther
				base.vaicom.state.menumoose							= data.initialized and data.menuOther -- Add Moose is this required?
				base.vaicom.state.menucargo							= data.initialized and data.menuEmbarkToTransport
				base.vaicom.state.dcsversion						= data.initialized and base.vaicom.get.serverdata.dcsversion()
				base.vaicom.state.easycomms							= data.initialized and data.radioAutoTune
				base.vaicom.state.options							= {}
				base.vaicom.state.options.plugins					= data.initialized and dcsoptions.getOption("plugins") or {}
				base.vaicom.state.options.sound						= data.initialized and dcsoptions.getOption("sound") or {}
				base.vaicom.state.pause								= data.initialized and base.DCS.getPause() or false
				base.vaicom.state.theatre							= data.initialized and base.env.mission.theatre or ""
				base.vaicom.state.sortie							= data.initialized and base.env.mission.start_time or ""
				base.vaicom.state.task								= data.initialized and base.DebriefingMissionData.getPlayerUnitInfo().task or ""
				base.vaicom.state.country							= data.initialized and base.DebriefingMissionData.getPlayerUnitInfo().country or ""
				base.vaicom.state.multiplayer						= data.initialized and base.DCS.isMultiplayer() or false
				base.vaicom.state.vrmode 							= data.initialized and base.DCS.HMD_isActive() or false
				base.vaicom.state.dcsid 							= data.initialized and base.DCS.getPlayerUnitType()
				base.vaicom.state.dcsmodulecat						= data.initialized and data.pUnit and data.pUnit:getDesc().attributes and data.pUnit:getDesc().attributes.Helicopters and 'Helicopters' or 'Planes'
				base.vaicom.state.airborne							= data.initialized and data.pUnit and data.pUnit:inAir()		
				local _, finalSeatRevision = observePlayerSeat('collection_end')
				if seatRevision == finalSeatRevision then collectedSeatRevision = seatRevision end
			end,
									},								
			sendupdateall = function()
				local _, seatRevision = observePlayerSeat('state_begin')
				if collectedSeatRevision ~= seatRevision then
					producerTrace('state_collection_discarded', radioGeneration and radioGeneration.id)
					return
				end
				local chunk = {}	
				chunk[1] 		= {
									dcsversion			= base.vaicom.state.dcsversion,
									root				= base.vaicom.state.root,
									currentdir			= base.vaicom.state.currentdir,
									multiplayer			= base.vaicom.state.multiplayer,
									vrmode				= base.vaicom.state.vrmode,						
									easycomms			= base.vaicom.state.easycomms,
									pausebasestate		= base.vaicom.state.pause,	
									theatre				= base.vaicom.state.theatre,
									sortie				= base.vaicom.state.sortie,
									task				= base.vaicom.state.task,
									country 			= base.vaicom.state.country,
									options				= base.vaicom.state.options,	
								  }				
				chunk[2] 		= {	
									timer				= base.vaicom.state.timer,	
									tod					= base.vaicom.state.tod,
									id					= base.vaicom.state.dcsid,
									playerusername  	= base.Export.LoGetPilotName(),
									playercallsign 		= data.pUnit and data.pUnit:getCallsign() or "",
									playercoalition 	= base.vaicom.state.playercoalition,
									playerunitid		= data.pUnit and data.pUnit.id_ or 0,
									playerunitcat		= base.vaicom.state.dcsmodulecat,
									airborne			= base.vaicom.state.airborne,								
									intercom			= data.intercomId,
									fsmstate 			= base.tostring(base.fsm.state),
									selectedradio		= getSelectedRadio(base.vaicom.state.dcsid), 
									radios				= {},
								  }
				chunk[3] 		= {		
									missiontitle		= base.DCS.getMissionName(),
									missionbriefing		= base.DCS.getPlayerBriefing().descText,
									missiondetails		= base.DCS.getPlayerBriefing().mission_goal,	
								  }
				chunk[4] 		= {
									availablerecipients =   {						
																Player 		= {},
																Flight 		= {},
																JTAC 		= {},
																AWACS		= {},
																Tanker		= {},
																Crew		= {},
																Aux			= {},		
																Cargo		= {},
																Moose		= {}, -- Add Moose
															}		
								  }
				chunk[5] 		= {								
									availablerecipients =   {						
																ATC			= {},
															}																									
								  }		
				chunk[6] 		= {								
									availablerecipients =   {						
																ATC			= {},
															}																									
								  }
				chunk[7] 		= {	
									availablerecipients =   {						
																Allies		= {},
															}				
								  }							  
				chunk[8] 		= {	
									availablerecipients =   {						
																Allies		= {},
															}				
								  }								  
				chunk[9] 		= {
									menuaux		= (base.vaicom.state.activemessage.importmenus and base.vaicom.state.menuaux) 	or nil,
									menumoose	= (base.vaicom.state.activemessage.importmenus and base.vaicom.state.menumoose) or nil, -- Add Moose
									menucargo	= (base.vaicom.state.activemessage.importmenus and base.vaicom.state.menucargo) or nil,		
								  }						
				chunk[10] 		= {
									riostate = base.vaicom.state.riostate or nil,
									bpos	 = base.vaicom.state.bpos or nil,
									cpos	 = base.vaicom.state.cpos or nil,
								  }
				chunk[11] 		= {
									payload	 = base.vaicom.state.payload or nil,
								  }
				chunk[12] 		= {
								  }
				local selectedRadio = getSelectedRadio(base.vaicom.state.dcsid)
				for n,k in base.pairs(data.communicators) do
					local Viper_VHF = (base.vaicom.state.dcsid == "F-16C_50" and n == 38) 
					local ICS = (n == data.intercomId)
					local ICS_linked = (base.GetDevice(data.intercomId) and base.GetDevice(data.intercomId):is_communicator_available(n))
					local ICS_set = (Viper_VHF or ICS_linked) 
					local radio =  	{
									deviceid = n,
									displayName = k.displayName,
									AM = k.AM,
									FM = k.FM,
									isavailable = ICS_set,
									isselected = k.displayName == selectedRadio,
									intercom = ICS,
									on =  ICS or ((ICS_set and (( base.GetDevice(n) and base.GetDevice(n).is_on and base.GetDevice(n):is_on() ))) or false),
									frequency = ( ICS_set and (( (not ICS) and base.GetDevice(n) and base.GetDevice(n).get_frequency and base.GetDevice(n):get_frequency() ) or 0)) or 0,
									modulation = ( ICS_set and (( (not ICS) and base.GetDevice(n) and base.GetDevice(n).get_modulation and (((base.GetDevice(n):get_modulation() == 1) and "FM") or "AM") ) or "XX")) or "XX", 
									}						
					base.table.insert(chunk[2].radios, radio)
				end					
				-- Count before chunk limits. Only the associated frame carries this evidence.
				local rosterCount = 0
				for recipientclass,_ in base.pairs(base.vaicom.state.availablerecipients) do
					for n,k in base.pairs(base.vaicom.state.availablerecipients[recipientclass]) do
						rosterCount = rosterCount + 1
						local dcsunit = {
										index = n,
										id_ = base.vaicom.properties.id(k),
										callsign = base.tostring(base.vaicom.properties.missioncallsign(k)),
										range = base.vaicom.properties.range(k),
										pos = base.vaicom.properties.pos(k),
										fullname = base.tostring(base.vaicom.properties.displayname(k)),
										coalition = base.tostring(base.vaicom.properties.coalition(k)),
										altfreq = base.vaicom.properties.altfreq(k),
										freq = base.tostring(base.vaicom.properties.frequency(k)),
										mod = base.tostring(base.vaicom.properties.modulation(k)),
										ishuman = base.vaicom.properties.human(k),
										playerid = base.vaicom.properties.playerid(k),
										}	
						local tbl 
						if recipientclass == "ATC" then
							tbl = ((n < 25) and 5) or ((n < 50) and 6)
						else
							if recipientclass == "Allies" then
								tbl = ((n < 25) and 7) or ((n < 50) and 8)
							else
								tbl = 4
							end
						end
						if tbl then
							base.table.insert(chunk[tbl].availablerecipients[recipientclass], dcsunit)
						end		
								
					end
				end
				local _, finalSeatRevision = observePlayerSeat('state_end')
				if seatRevision ~= finalSeatRevision then
					producerTrace('state_collection_discarded', radioGeneration and radioGeneration.id)
					return
				end
				for i= 1,11 do
					local sndtbl = chunk[i]
					sndtbl.cid 				= i									
					sndtbl.client 			= "VAICOMPRO"
					sndtbl.mode 			= "normal"
					sndtbl.type 			= "missiondata.update"
					if i == 8 and collectedRoster and data.initialized then sndtbl.roster_count = rosterCount end
					sendStateChunk(collectedFrame, i, sndtbl)
					sndtbl.roster_count = nil
					sendLegacyState(i, JSON:encode(sndtbl))
				end	
			end,								
}
base.vaicom.devicecontrol = {
	queue = {},
	busy = false,
}
base.vaicom.init = {
	start = function(self)	 
		base.vaicom.init.stop()
		lifecycleLog('Starting panel callback and sockets')
		lifecycle.active = true
		lifecycle.nextRetry = nil
		lifecycle.callback = vaicom_loop
		Gui.SetupApplicationUpdateCallback()
		Gui.EnableHighSpeedUpdate(true)
		Gui.AddUpdateCallback(vaicom_loop)
end,
	stop = function(self)
		if lifecycle.active then lifecycleLog('Stopping panel callback and sockets') end
		lifecycle.active = false
		if lifecycle.callback then
			Gui.RemoveUpdateCallback(lifecycle.callback)
			lifecycle.callback = nil
		end
		closeSockets()
		cancelPendingCommands()
		lifecycle.lastModelTime = nil
		lifecycle.lastUnit = nil
		lifecycle.lastSeatRevision = nil
	end,
}

-- DCS owns native panel teardown; release our resources before it clears data.
local originalRelease = release
if originalRelease == lifecycle.releaseWrapper then originalRelease = lifecycle.originalRelease end
lifecycle.originalRelease = originalRelease
function release(...)
	producerTrace('release', radioGeneration and radioGeneration.id)
	base.vaicom.init.stop()
	if originalRelease then return originalRelease(...) end
end
lifecycle.releaseWrapper = release

-- Native setUnit is independent of initialize. Observe and revoke immediately;
-- observing this entry does not prove notification ordering or seat coverage.
local originalSetUnit = setUnit
if originalSetUnit == lifecycle.setUnitWrapper then originalSetUnit = lifecycle.originalSetUnit end
lifecycle.originalSetUnit = originalSetUnit
if originalSetUnit then
	function setUnit(...)
		closeCockpitSockets()
		cancelPendingCommands()
		return originalSetUnit(...)
	end
	lifecycle.setUnitWrapper = setUnit
end
