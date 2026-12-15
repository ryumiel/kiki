package voice

import (
	"context"
	"crypto/sha256"
	"encoding/json"
	"slices"
	"strings"
	"sync/atomic"
	"time"
	"unicode/utf8"
)

const (
	privateTaskFeature         = "session-private-model/1"
	privateTaskRequest         = "session_private_task_request"
	privateTaskReply           = "session_private_task_reply"
	privateTaskMaxInstructions = 8000
	privateTaskMaxInput        = 16000
	privateTaskMaxText         = 16000
	privateTaskMaxDeadlineMS   = 60000
	privateTaskRetention       = 64
)

type privateTaskModel func(context.Context, string, string) (string, error)

// Optional fixture hooks observe actor decisions without transferring ownership
// of mutable task records to another goroutine.
type privateTaskHooks struct {
	deadline  func(context.Context, time.Duration) (context.Context, context.CancelFunc)
	claimDone func(privateTaskKey, bool)
	released  func(privateTaskKey, string)
}

type privateTaskInput struct {
	Instructions string
	Input        string
	DeadlineMS   int
}

// The service owns highWater. The writer claims a queued reply by reading
// retired immediately before starting the write on the same attachment.
type privateTaskScope struct {
	highWater int
	retired   atomic.Bool
}

type privateTaskKey struct {
	owner        *voiceAttachment
	conversation string
	sequence     int
}

type privateTaskRecord struct {
	key      privateTaskKey
	digest   [sha256.Size]byte
	status   string
	dispatch string
	text     string
}

type privateTaskJob struct {
	privateTaskRecord
	ctx    context.Context
	cancel context.CancelFunc
}

type privateTaskClaim struct {
	job   *privateTaskJob
	input privateTaskInput
}

type privateTaskFinished struct {
	job  *privateTaskJob
	text string
	err  error
}

type privateTaskRevoked struct{ owner *voiceAttachment }

func privateTaskText(value any, limit int) bool {
	text, ok := value.(string)
	return ok && text != "" && len(text) <= limit && utf8.ValidString(text) && !strings.ContainsRune(text, 0)
}

func validPrivateTaskRequest(line []byte, m object) bool {
	const envelope = "type request_id conversation_id sequence op"
	if !operation(m["conversation_id"]) || !integer(m["request_id"], 1, maxID) ||
		!integer(m["sequence"], 1, maxID) {
		return false
	}
	switch m["op"] {
	case "submit":
		var raw map[string]json.RawMessage
		return json.Unmarshal(line, &raw) == nil &&
			validScalarJSONString(raw["instructions"]) && validScalarJSONString(raw["input"]) &&
			fields(m, envelope+" instructions input deadline_ms", "") &&
			privateTaskText(m["instructions"], privateTaskMaxInstructions) &&
			privateTaskText(m["input"], privateTaskMaxInput) &&
			integer(m["deadline_ms"], 1, privateTaskMaxDeadlineMS)
	case "status", "cancel":
		return fields(m, envelope, "")
	default:
		return false
	}
}

func (s *voiceService) negotiatePrivateTasks(p *voiceAttachment, c command) {
	features, _ := c.data["optional_features"].([]any)
	if s.config.privateTaskModel == nil || !p.capabilityEnrollment.active() ||
		!slices.Contains(features, any(privateTaskFeature)) {
		return
	}
	p.activityFeatures = append(p.activityFeatures, privateTaskFeature)
	p.privateTasks = &privateTaskScope{}
	s.launch(func() {
		select {
		case <-p.capabilityEnrollment.revoked:
			s.post(s.ctx, privateTaskRevoked{p})
		case <-p.connectionDone:
		case <-s.ctx.Done():
		}
	})
}

func (s *voiceService) privateTaskOwnerActive(key privateTaskKey) bool {
	_, attached := s.peers[key.owner]
	return attached && s.ctx.Err() == nil && key.conversation == s.shared.ID() &&
		key.owner.capabilityEnrollment.active() && !pairingRevoked(key.owner.conn)
}

func (s *voiceService) handlePrivateTask(p *voiceAttachment, m object) error {
	if !p.shared || !p.hello || !p.capabilityEnrollment.active() {
		return errWire
	}
	key := privateTaskKey{p, m["conversation_id"].(string), int(m["sequence"].(float64))}
	reply := object{"type": privateTaskReply, "request_id": m["request_id"],
		"conversation_id": key.conversation, "sequence": key.sequence, "status": "stale"}
	delivery := deliveryItem{message: reply, privateTask: p.privateTasks}
	if !s.privateTaskOwnerActive(key) {
		return p.enqueue(delivery)
	}
	if p.privateTasks == nil {
		reply["status"] = "unsupported"
		return p.enqueue(delivery)
	}

	s.expirePrivateTask()
	op := m["op"]
	var input privateTaskInput
	var digest [sha256.Size]byte
	if op == "submit" {
		input = privateTaskInput{m["instructions"].(string), m["input"].(string), int(m["deadline_ms"].(float64))}
		raw, _ := json.Marshal(input)
		digest = sha256.Sum256(raw)
	}
	if job := s.privateTask; job != nil && job.key == key && job.status == "pending" && op == "cancel" {
		s.terminatePrivateTask(job, "cancelled", "")
	}
	if record := s.findPrivateTask(key); record != nil {
		if op == "submit" && record.digest != digest {
			reply["status"] = "conflict"
		} else {
			reply["status"], reply["dispatch"] = record.status, record.dispatch
			if record.status == "completed" {
				reply["text"] = record.text
			}
		}
		return p.enqueue(delivery)
	}
	switch {
	case key.sequence <= p.privateTasks.highWater:
		reply["status"] = "expired"
	case op != "submit":
		reply["status"] = "unknown"
	case s.privateTask != nil:
		reply["status"] = "busy"
	default:
		deadline := context.WithTimeout
		if hooks := s.config.privateTaskHooks; hooks != nil && hooks.deadline != nil {
			deadline = hooks.deadline
		}
		ctx, cancel := deadline(s.ctx, time.Duration(input.DeadlineMS)*time.Millisecond)
		job := &privateTaskJob{
			privateTaskRecord: privateTaskRecord{key: key, digest: digest, status: "pending", dispatch: "unclaimed"},
			ctx:               ctx, cancel: cancel,
		}
		p.privateTasks.highWater = key.sequence
		s.privateTask = job
		reply["status"], reply["dispatch"] = job.status, job.dispatch
		s.launch(func() {
			if before := s.config.beforePrivateTaskClaim; before != nil {
				before(ctx)
			}
			if !s.post(ctx, privateTaskClaim{job, input}) {
				if hooks := s.config.privateTaskHooks; hooks != nil && hooks.claimDone != nil {
					hooks.claimDone(key, false)
				}
			}
		})
		return p.enqueue(delivery)
	}
	return p.enqueue(delivery)
}

func (s *voiceService) findPrivateTask(key privateTaskKey) *privateTaskRecord {
	if job := s.privateTask; job != nil && job.key == key && job.status == "pending" {
		return &job.privateTaskRecord
	}
	for i := range s.privateTaskHistory {
		if s.privateTaskHistory[i].key == key {
			return &s.privateTaskHistory[i]
		}
	}
	return nil
}

func (s *voiceService) claimPrivateTask(claim privateTaskClaim) {
	job := claim.job
	if hooks := s.config.privateTaskHooks; hooks != nil && hooks.claimDone != nil {
		defer func() { hooks.claimDone(job.key, job.dispatch == "claimed") }()
	}
	if s.privateTask != job || job.status != "pending" {
		return
	}
	if !s.privateTaskOwnerActive(job.key) {
		s.retirePrivateTasks(job.key.owner)
		return
	}
	if job.ctx.Err() != nil {
		s.expirePrivateTask()
		return
	}
	job.dispatch = "claimed"
	model := s.config.privateTaskModel
	s.launch(func() {
		text, err := model(job.ctx, claim.input.Instructions, claim.input.Input)
		s.post(s.ctx, privateTaskFinished{job, text, err})
	})
}

func (s *voiceService) finishPrivateTask(finished privateTaskFinished) {
	job := finished.job
	if s.privateTask != job {
		return
	}
	if job.status == "pending" {
		switch {
		case !s.privateTaskOwnerActive(job.key):
			s.retirePrivateTasks(job.key.owner)
		case job.ctx.Err() != nil:
			s.expirePrivateTask()
		case finished.err != nil || !validPrivateTaskResult(finished.text):
			s.terminatePrivateTask(job, "failed", "")
		default:
			s.terminatePrivateTask(job, "completed", finished.text)
		}
	}
	s.privateTask = nil
	if hooks := s.config.privateTaskHooks; hooks != nil && hooks.released != nil {
		hooks.released(job.key, job.status)
	}
}

func validPrivateTaskResult(text string) bool {
	if !privateTaskText(text, privateTaskMaxText) {
		return false
	}
	encoded, err := json.Marshal(text)
	// Allow the reply envelope, including the conversation and request IDs.
	return err == nil && len(encoded)+256 <= maxLine
}

func (s *voiceService) expirePrivateTask() {
	if job := s.privateTask; job != nil && job.status == "pending" && job.ctx.Err() != nil {
		s.terminatePrivateTask(job, "timeout", "")
	}
}

func (s *voiceService) terminatePrivateTask(job *privateTaskJob, status, text string) {
	job.cancel()
	job.status, job.text = status, text
	if s.privateTaskOwnerActive(job.key) {
		if len(s.privateTaskHistory) == privateTaskRetention {
			copy(s.privateTaskHistory, s.privateTaskHistory[1:])
			s.privateTaskHistory = s.privateTaskHistory[:privateTaskRetention-1]
		}
		s.privateTaskHistory = append(s.privateTaskHistory, job.privateTaskRecord)
	}
	// A claimed executor keeps the slot until it leaves, even after cancellation.
	if job.dispatch == "unclaimed" {
		s.privateTask = nil
	}
}

func (s *voiceService) retirePrivateTasks(owner *voiceAttachment) {
	if job := s.privateTask; job != nil && job.status == "pending" && (owner == nil || job.key.owner == owner) {
		job.cancel()
		job.status = "retired"
		if job.dispatch == "unclaimed" {
			s.privateTask = nil
		}
	}
	if owner == nil {
		for peer := range s.peers {
			if scope := peer.privateTasks; scope != nil {
				scope.retired.Store(true)
				peer.privateTasks = &privateTaskScope{}
			}
		}
		s.privateTaskHistory = nil
		return
	}
	if scope := owner.privateTasks; scope != nil {
		scope.retired.Store(true)
		owner.privateTasks = nil
	}
	s.privateTaskHistory = slices.DeleteFunc(s.privateTaskHistory, func(record privateTaskRecord) bool {
		return record.key.owner == owner
	})
}
