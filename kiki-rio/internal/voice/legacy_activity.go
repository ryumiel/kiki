package voice

// These policies project selections onto activity-selection/1. New client
// activities use client-activity/1 registration and need no legacy projection.
const (
	legacyCoreActivity     = "dcs"
	LegacyTrainingActivity = "flight_training"
)

type legacyActivityPolicy struct {
	core   bool
	driven bool
}

var legacyActivityPolicies = map[string]legacyActivityPolicy{
	legacyCoreActivity:     {core: true},
	LegacyTrainingActivity: {driven: true},
}

func legacyActivity(value any) (legacyActivityPolicy, bool) {
	id, _ := value.(string)
	policy, ok := legacyActivityPolicies[id]
	return policy, ok
}

func legacyCoreActivityID(id string) bool {
	policy, ok := legacyActivity(id)
	return ok && policy.core
}

func legacyAllowsClientActivity(m object) bool {
	policy, reserved := legacyActivity(m["activity_id"])
	return !reserved || !policy.core && (!policy.driven || m["op"] != "register" || m["driven"] == true)
}

func (c serviceConfig) legacyHostedActivity() bool {
	return c.hostedTraining != nil || c.mode == "training" && c.requiredActivity == ""
}
