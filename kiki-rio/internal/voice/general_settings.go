package voice

import (
	"slices"

	"github.com/ryumiel/kiki/kiki-rio/internal/general"
)

const (
	generalFeature = "general-settings/1"
	generalGet     = "general_settings_get"
	generalPut     = "general_settings_put"
)

// Only protected installation connections expose this host-bound operation.
type generalStore interface {
	GeneralSettings(*general.Snapshot) (general.Snapshot, string)
}

func (p *voiceAttachment) negotiateGeneral(features []any) {
	if _, ok := p.conn.(generalStore); ok && slices.Contains(features, any(generalFeature)) && !pairingRevoked(p.conn) {
		p.activityFeatures = append(p.activityFeatures, generalFeature)
	}
}

func decodeGeneralUpdate(m object) (*general.Snapshot, bool) {
	if !fields(m, "type request_id expected_revision settings", "") {
		return nil, false
	}
	fieldsMap, ok := m["settings"].(object)
	if !ok || !fields(fieldsMap, "user_profile ai_persona response_detail", "") {
		return nil, false
	}
	profile, profileOK := fieldsMap["user_profile"].(string)
	persona, personaOK := fieldsMap["ai_persona"].(string)
	detail, _ := fieldsMap["response_detail"].(string)
	revision, _ := m["expected_revision"].(string)
	next := general.Snapshot{Revision: revision, Settings: general.Settings{Profile: profile, Persona: persona, Detail: detail}}
	return &next, profileOK && personaOK && next.Valid()
}

func (p *voiceAttachment) handleGeneral(c command) error {
	if !p.shared || !p.hello {
		return errWire
	}
	reply := object{"type": "general_settings_reply", "request_id": c.data["request_id"], "result": "forbidden"}
	store, ok := p.conn.(generalStore)
	if !ok || !slices.Contains(p.activityFeatures, generalFeature) || pairingRevoked(p.conn) {
		return p.send(reply)
	}
	var next *general.Snapshot
	valid := fields(c.data, "type request_id", "")
	if c.kind == generalPut {
		next, valid = decodeGeneralUpdate(c.data)
	}
	if !valid {
		reply["result"] = "invalid"
		return p.send(reply)
	}
	current, result := store.GeneralSettings(next)
	reply["result"] = result
	if result == "ok" {
		reply["revision"] = current.Revision
		reply["settings"] = current.Settings
	}
	return p.send(reply)
}
