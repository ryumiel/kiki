package voice

import (
	"math"
	"time"
	"unicode/utf8"
)

var realTimerTools = []object{
	dcsTool("start_real_timer", "Set a real elapsed-time timer when the user explicitly asks. This continues independently of DCS mission time.", object{
		"duration_seconds": object{"type": "integer", "minimum": 1, "maximum": 9223372036},
		"reminder":         object{"type": "string", "maxLength": 256},
	}, "duration_seconds"),
	dcsTool("cancel_real_timer", "Cancel a previously started real-time timer by its timer ID.", object{
		"timer_id": object{"type": "string", "minLength": 1, "maxLength": 128},
	}, "timer_id"),
}

// Registered calls are removed from provider history. Carry only the ID
// from the preceding successful General start into the next committed input.
type timerReference struct {
	id               string
	speaker          *deliveryEpoch
	author           *baseAuthor
	activityRevision uint64
}

func (op *voiceOperation) bindPreviousTimer(in *inputLease, turn *dcsTurn) {
	ref := op.previousTimer
	op.previousTimer = timerReference{}
	if turn == nil || turn.base == nil || !turn.base.general || ref.author != turn.base.author ||
		ref.speaker != in.epoch || ref.activityRevision != in.activityRevision ||
		op.realTimers[ref.id] == nil || !in.origin.capabilityEnrollment.active() {
		return
	}
	for _, primitive := range turn.base.primitives {
		if primitive == "elapsed_timer_cancel" {
			turn.previousTimerID = ref.id
			return
		}
	}
}

func isRealTimerTool(name string) bool {
	return name == "start_real_timer" || name == "cancel_real_timer"
}

// handleRealTimer runs on the service owner goroutine. The callback only
// enqueues a completion; cancellation remains authoritative until consumption.
func (s *voiceService) handleRealTimer(op *voiceOperation, name string, args object) object {
	if op == nil || s.operation != op || op.ctx.Err() != nil {
		return object{"result": "unavailable"}
	}
	switch name {
	case "start_real_timer":
		seconds, ok := args["duration_seconds"].(float64)
		reminder, hasReminder := args["reminder"]
		if !ok || math.Trunc(seconds) != seconds || seconds < 1 || seconds > 9223372036 ||
			!fields(args, "duration_seconds", "reminder") {
			return object{"result": "invalid"}
		}
		label, isString := reminder.(string)
		if hasReminder && (!isString || utf8.RuneCountInString(label) > 256) {
			return object{"result": "invalid"}
		}
		id := newConversationID()
		if op.realTimers == nil {
			op.realTimers = make(map[string]*time.Timer)
		}
		op.realTimers[id] = time.AfterFunc(time.Duration(seconds)*time.Second, func() {
			s.post(op.ctx, timerExpired{operation: op, timerID: id, kind: "real", reminder: label})
		})
		return object{"result": "ok", "timer_id": id, "duration_seconds": seconds}
	case "cancel_real_timer":
		id, ok := args["timer_id"].(string)
		if !ok || id == "" || len(id) > 128 || !fields(args, "timer_id", "") {
			return object{"result": "invalid"}
		}
		timer, found := op.realTimers[id]
		if !found {
			return object{"result": "not_found"}
		}
		delete(op.realTimers, id)
		timer.Stop()
		return object{"result": "ok", "timer_id": id}
	}
	return object{"result": "invalid"}
}
