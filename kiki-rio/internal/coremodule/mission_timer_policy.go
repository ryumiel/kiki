package coremodule

import (
	"encoding/json"
	"strings"
)

const StartMissionTimer = "start_mission_timer"
const CancelMissionTimer = "cancel_mission_timer"

// MissionTimers correlates timer receipts and early completions within the
// operation and mission selected by the caller.
type MissionTimers[Call comparable] struct {
	Reminders        map[string]string
	EarlyCompletions map[string]bool
	PendingStarts    map[Call]bool
}

func (t *MissionTimers[Call]) Start(call Call) {
	if t.PendingStarts == nil {
		t.PendingStarts = make(map[Call]bool)
	}
	t.PendingStarts[call] = true
}

func (t *MissionTimers[Call]) Finish(call Call) {
	delete(t.PendingStarts, call)
	if len(t.PendingStarts) == 0 {
		clear(t.EarlyCompletions)
	}
}

func (t *MissionTimers[Call]) Reset() {
	clear(t.Reminders)
	clear(t.EarlyCompletions)
	clear(t.PendingStarts)
}

func (t *MissionTimers[Call]) Expire(id string) (string, bool) {
	reminder, registered := t.Reminders[id]
	if !registered {
		// Completion can arrive before the tool receipt carries the timer ID.
		if len(t.PendingStarts) != 0 && len(t.EarlyCompletions) < 128 {
			if t.EarlyCompletions == nil {
				t.EarlyCompletions = make(map[string]bool)
			}
			t.EarlyCompletions[id] = true
		}
		return "", false
	}
	delete(t.Reminders, id)
	return reminder, true
}

// AcceptResult returns an ID only when its early completion can now be delivered.
func (t *MissionTimers[Call]) AcceptResult(tool, args string, result object) string {
	if result["outcome"] != "executed" {
		return ""
	}
	payload := result
	if nested, ok := result["data"].(object); ok {
		payload = nested
	}
	id, ok := payload["timer_id"].(string)
	if !ok || id == "" {
		return ""
	}
	switch tool {
	case StartMissionTimer:
		if t.Reminders == nil {
			t.Reminders = make(map[string]string)
		}
		var arguments struct {
			Reminder string `json:"reminder"`
		}
		_ = json.Unmarshal([]byte(args), &arguments)
		t.Reminders[id] = arguments.Reminder
		if t.EarlyCompletions[id] {
			delete(t.EarlyCompletions, id)
			return id
		}
	case CancelMissionTimer:
		delete(t.Reminders, id)
		delete(t.EarlyCompletions, id)
	}
	return ""
}

func MissionTimerAnnouncement(reminder string) string {
	message := "Your mission timer is complete."
	if reminder = strings.TrimSpace(reminder); reminder != "" {
		message += " " + reminder
	}
	return message
}
