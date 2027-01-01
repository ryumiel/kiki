package voice

import (
	"log"
	"maps"
	"net"
	"reflect"
	"slices"
	"strconv"
)

type sharedActivities struct {
	client                     *clientActivity
	localModels                map[*clientActivityModelLease]*activityInstructions
	unavailableClient          string
	selection                  activitySelection
	broadcastSelectionRevision uint64
	stateRevision              uint64
	view                       object
	stopWatching               chan struct{}
}

type activityEnrollmentRevoked struct{ enrollment <-chan struct{} }

func (p *voiceAttachment) activityAccess() bool {
	return p.attachment != nil && p.hello && slices.Contains(p.activityFeatures, activityFeature) && !pairingRevoked(p.conn)
}

func (s *voiceService) negotiateActivities(p *voiceAttachment, c command) {
	features, _ := c.data["optional_features"].([]any)
	if p.capabilityNegotiated && s.config.mode == "general" && slices.Contains(features, clientActivityFeature) {
		p.activityFeatures = append(p.activityFeatures, clientActivityFeature)
		if s.supportsClientActivityOwner() && slices.Contains(features, clientActivityOwnerFeature) {
			p.activityFeatures = append(p.activityFeatures, clientActivityOwnerFeature)
			if slices.Contains(features, clientActivityOutputFeature) {
				p.activityFeatures = append(p.activityFeatures, clientActivityOutputFeature)
				if s.config.activityAudio != nil && slices.Contains(features, clientActivityModelAudioFeature) {
					p.activityFeatures = append(p.activityFeatures, clientActivityModelAudioFeature)
				}
			}
		}
	}
	if p.activityObserver {
		p.activityFeatures = append(p.activityFeatures, clientActivityObserverFeature)
	}
	if slices.Contains(features, activityFeature) {
		p.activityFeatures = append(p.activityFeatures, activityFeature)
	}
	if slices.Contains(features, coreRelayFeature) &&
		(!s.config.clientPolicy || slices.Contains(features, coreRelayRecordsFeature) &&
			slices.Contains(features, coreRelayNoticeFeature) && slices.Contains(features, coreActivityFeature) &&
			slices.Contains(p.activityFeatures, clientActivityFeature)) {
		s.admitCoreRelay(p)
		if p.coreRelay != nil && slices.Contains(p.activityFeatures, clientActivityFeature) && slices.Contains(features, coreActivityFeature) {
			p.activityFeatures = append(p.activityFeatures, coreActivityFeature)
			if slices.Contains(features, worldFeature) {
				p.activityFeatures = append(p.activityFeatures, worldFeature)
			}
			if slices.Contains(features, coreRelayNoticeFeature) {
				p.activityFeatures = append(p.activityFeatures, coreRelayNoticeFeature)
				if slices.Contains(features, coreRelayRecordsFeature) {
					p.activityFeatures = append(p.activityFeatures, coreRelayRecordsFeature)
					p.coreRelay.ownsFlightRecords = true
					if slices.Contains(features, worldFeature) && slices.Contains(features, missionTimerFeature) {
						p.activityFeatures = append(p.activityFeatures, missionTimerFeature)
						p.coreRelay.rioTimers = true
					}
				}
			}
		}
	}
}

func (s *voiceService) handleActivityCommand(p *voiceAttachment, c command) error {
	if c.kind == clientActivityRequest {
		return s.handleClientActivity(p, c.data)
	}
	if c.kind == activityRequest {
		if !p.activityAccess() {
			return errWire
		}
		return s.handleActivityRequest(p, c.data)
	}
	if !p.relayAccess() {
		if p.hello && slices.Contains(p.activityFeatures, coreRelayFeature) && !pairingRevoked(p.conn) {
			s.detachCoreRelay(p)
			if _, attached := s.peers[p]; !attached {
				return net.ErrClosed
			}
			return p.replyCoreRelayUnavailable(c)
		}
		return errWire
	}
	return s.handleCoreRelay(p, c)
}

func (s *voiceService) handleActivityRequest(p *voiceAttachment, m object) error {
	result := "stale"
	op := m["op"]
	if m["conversation_id"] == s.shared.ID() && (op == "list" || relayWireID(m["activity_revision"]) == s.activities.selection.Revision) {
		result = "ok"
		if op != "list" {
			result = s.applyActivity(p, m)
		}
	}
	if _, attached := s.peers[p]; !attached {
		return errWire
	}
	err := p.send(object{"type": "activity_reply", "request_id": m["request_id"], "conversation_id": s.shared.ID(),
		"activity_revision": strconv.FormatUint(s.activities.selection.Revision, 10), "state_revision": strconv.FormatUint(s.activities.stateRevision, 10), "result": result})
	if err == nil && op == "list" && result == "ok" {
		return p.send(s.activitySnapshotFor(p))
	}
	return err
}

func (s *voiceService) applyActivity(p *voiceAttachment, request object) string {
	id, _ := request["activity"].(string)
	if !isCapabilityID(id) || !s.allowsActivity(id) {
		return "unavailable"
	}
	selection := &s.activities.selection
	before := *selection
	if request["op"] == "end" {
		if a := s.activities.client; a != nil && a.definition.driven && a.definition.id == id && a.incarnation != "" {
			s.retireClientActivityOwner(a.definition.publication.peer, false)
			return "ok"
		}
		// Legacy End acts on visible selections only. An owner releases
		// an unstarted client selection with its own publication and revision.
		if s.activities.client != nil || !selection.End(id) {
			return "not_selected"
		}
	} else {
		if selection.ID != "" {
			return "already_selected"
		}
		if id == ReservedTrainingActivity {
			if s.config.mode != "general" || !s.supportsClientActivityOwner() || s.config.trainingSession == nil || s.memory == nil {
				return "unavailable"
			}
			lesson, err := s.startOwnedConversation(s.ctx)
			if err != nil {
				return "unavailable"
			}
			if !selection.Start(id, activityCoreBinding{}) || !s.bindOwnedConversation(lesson) {
				*selection = before
				s.closeLesson(lesson, errInstructionRead)
				s.lessonMaterials = nil
				return "unavailable"
			}
		} else {
			binding, result := s.resolveActivityCore(p, request)
			if result != activityStarted {
				return activityStartStatus(result)
			}
			var selected *voiceAttachment
			for peer := range s.peers {
				if relay := peer.coreRelay; relay != nil && relay.binding == binding && peer.corePublicationReady() {
					selected = peer
					break
				}
			}
			if selected == nil {
				return "unavailable"
			}
			relay := selected.coreRelay

			set, err := loadInstructions(s.memory, s.ctx, id, relay.definition.refs)
			if err != nil {
				log.Printf("cannot start %s: %v", id, err)
				return "unavailable"
			}
			if !selected.corePublicationReady() || !set.valid() {
				set.retire()
				return "unavailable"
			}
			if !selection.Start(id, binding) {
				set.retire()
				return "already_selected"
			}
			s.replaceInstructions(set)
		}
	}
	s.activities.unavailableClient = ""
	s.activitySelectionChanged()
	if before.HasCore() {
		for peer := range s.peers {
			if relay := peer.coreRelay; relay != nil && relay.binding == before.Core {
				s.retireCoreRelayReadSpeech(relay, relay.state.current.id)
				relay.retireCalls()
			}
		}
	}
	s.broadcastActivity()
	return "ok"
}

func (s *voiceService) allowsActivity(id string) bool {
	return s.config.requiredActivity == "" || s.config.requiredActivity == id
}

func (s *voiceService) resolveActivityCore(p *voiceAttachment, m object) (activityCoreBinding, activityStartResult) {
	candidates := s.activityCandidates()
	candidates = slices.DeleteFunc(candidates, func(c activityCoreCandidate) bool { return c.activity != m["activity"] })
	target, _ := m["target_name"].(string)
	if ref, byRef := m["target_core_ref"].(string); byRef {
		for i := range candidates {
			candidates[i].name, candidates[i].host = candidates[i].binding.logicalID, ""
		}
		target = ref
	}
	return chooseActivityCore(target, p.capabilityEnrollment.device, candidates)
}

func (s *voiceService) retireActivityVoice() {
	op := s.operation
	if op == nil {
		return
	}
	if p := s.current; p != nil {
		p.rememberActivityCapture()
		if err := s.revoke(p, true); err != nil {
			s.detach(p)
		} else {
			p.rememberEndedPlayback()
			p.resetMedia()
		}
	}
	s.end()
	if op.provider == nil {
		s.setupStatus(op, s.current, "not_ready", "operation_ended")
	} else if p := s.current; p != nil && p.status("operation_ended") != nil {
		s.detach(p)
	}
	s.publishSharedState()
}

func activityStartStatus(r activityStartResult) string {
	switch r {
	case activityStarted:
		return "ok"
	case activityAlreadySelected:
		return "already_selected"
	case activityCoreAmbiguous:
		return "ambiguous"
	default:
		return "unavailable"
	}
}

func (s *voiceService) activitySelectionChanged() {
	if s.activities.selection.ID != ReservedTrainingActivity {
		s.endOwnedConversation()
	}
	s.requestScopeChanged()
	if s.guidance != nil && s.guidance.activity != s.activities.selection.ID {
		s.replaceInstructions(nil)
	}
	s.maintenance.endActivity()
	s.expireMemoryActivity()
	if s.operation != nil {
		s.operation.reconcileApplication(nil, false)
	}
	a := &s.activities

	if a.stopWatching != nil {
		close(a.stopWatching)
		a.stopWatching = nil
	}
	if enrollment := a.selection.Core.enrollment; enrollment != nil {
		stop := make(chan struct{})
		a.stopWatching = stop
		s.launch(func() {
			select {
			case <-enrollment:
				s.post(s.ctx, activityEnrollmentRevoked{enrollment})
			case <-stop:
			case <-s.ctx.Done():
			}
		})
	}
}

func (s *voiceService) revokeActivityEnrollment(enrollment <-chan struct{}) {
	if s.activities.selection.Revoke(enrollment) {
		s.activitySelectionChanged()
		s.broadcastActivity()
	}
}

func (s *voiceService) resetActivities() {
	s.endOwnedConversation()
	s.maintenance.endActivity()
	s.expireMemoryActivity()
	if a := s.activities.client; a != nil && a.cancel != nil {
		a.mu.Lock()
		a.cancel()
		a.mu.Unlock()
	}
	s.activities.selection.End(s.activities.selection.ID)
	for peer := range s.peers {
		peer.clientActivity = nil
		if relay := peer.coreRelay; relay != nil {
			relay.retireCalls()
		}
	}
	if stop := s.activities.stopWatching; stop != nil {
		close(stop)
	}
	s.activities = sharedActivities{}
}

func (s *voiceService) activityCandidates() []activityCoreCandidate {
	var candidates []activityCoreCandidate
	for p := range s.peers {
		if relay := p.coreRelay; p.corePublicationReady() {
			candidates = append(candidates, activityCoreCandidate{activity: relay.definition.id, binding: relay.binding, device: p.capabilityEnrollment.device,
				name: relay.grant.name, host: relay.grant.host, ready: true, missionReady: relay.available})
		}
	}
	return candidates
}

func activityAvailability(available activityCoreAvailability) string {
	if !available.ready {
		return "offline"
	}
	if available.missionReady {
		return "available"
	}
	return "unavailable"
}

func (s *voiceService) activitySnapshot() object {
	if s.activities.view == nil {
		s.activities.view = s.activityView()
	}
	view := maps.Clone(s.activities.view)
	view["type"], view["conversation_id"] = "activity_state", s.shared.ID()
	view["activity_revision"] = strconv.FormatUint(s.activities.selection.Revision, 10)
	view["state_revision"] = strconv.FormatUint(s.activities.stateRevision, 10)
	return view
}

func (s *voiceService) activitySnapshotFor(p *voiceAttachment) object {
	frame := s.activitySnapshot()
	if !slices.Contains(p.activityFeatures, clientActivityOwnerFeature) {
		delete(frame, "unavailable_client_activity")
	}
	return frame
}

func (s *voiceService) activityView() object {
	selection := s.activities.selection
	candidates := s.activityCandidates()
	slices.SortFunc(candidates, func(a, b activityCoreCandidate) int {
		if a.binding.logicalID < b.binding.logicalID {
			return -1
		}
		if a.binding.logicalID > b.binding.logicalID {
			return 1
		}
		return 0
	})
	cores := make([]object, 0, len(candidates))
	for _, candidate := range candidates {
		cores = append(cores, object{"activity": candidate.activity, "core_ref": candidate.binding.logicalID, "name": candidate.name,
			"availability": activityAvailability(activityCoreAvailability{ready: true, missionReady: candidate.missionReady})})
	}
	var selected any
	if selection.ID != "" {
		if selection.HasCore() {
			selected = object{"activity": selection.ID, "core_ref": selection.Core.logicalID,
				"availability": activityAvailability(coreAvailability(selection, candidates))}
		} else if selection.ID == ReservedTrainingActivity && s.activities.client == nil {
			selected = object{"activity": selection.ID}
		}
	}
	view := object{"selection": selected, "cores": cores}
	if selection.ID == "" && s.activities.unavailableClient != "" {
		view["unavailable_client_activity"] = s.activities.unavailableClient
	}
	return view
}

func (s *voiceService) broadcastActivity() {
	view := s.activityView()
	if s.activities.broadcastSelectionRevision == s.activities.selection.Revision && reflect.DeepEqual(view, s.activities.view) {
		return
	}
	s.activities.view = view
	s.activities.broadcastSelectionRevision = s.activities.selection.Revision
	s.activities.stateRevision = max(s.activities.stateRevision+1, s.activities.selection.Revision)
	var failed []*voiceAttachment
	for p := range s.peers {
		if p.activityAccess() && p.send(s.activitySnapshotFor(p)) != nil {
			failed = append(failed, p)
		}
	}
	for _, p := range failed {
		s.detach(p)
	}
}
