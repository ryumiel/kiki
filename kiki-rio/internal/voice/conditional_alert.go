package voice

import "github.com/ryumiel/kiki/kiki-rio/internal/coremodule"

var conditionalAlertTools = coremodule.ConditionalAlertTools

func isRioLocalTool(name string) bool {
	return isRealTimerTool(name) || coremodule.IsPilotTool(name)
}

func (t *dcsTurn) offersConditionAlerts() bool {
	if t == nil || t.commonOnly {
		return false
	}
	if t.catalog != nil {
		return t.catalog.mission
	}
	return t.core.AllowsQualifiedTools()
}
