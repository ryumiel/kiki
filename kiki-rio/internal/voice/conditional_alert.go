package voice

func (t *dcsTurn) offersConditionAlerts() bool {
	if t == nil || t.commonOnly {
		return false
	}
	if t.catalog != nil {
		return t.catalog.contextAvailable
	}
	return t.core.AllowsQualifiedTools()
}
