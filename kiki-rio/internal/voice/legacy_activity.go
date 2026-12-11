package voice

// activity-selection/1 retains its two wire identifiers. Client activities
// declare how they run through client-activity/1.
const (
	legacyCoreActivity     = "dcs"
	LegacyTrainingActivity = "flight_training"
)

func isLegacyActivity(id string) bool {
	return id == legacyCoreActivity || id == LegacyTrainingActivity
}

func legacyCoreActivityID(id string) bool {
	return id == legacyCoreActivity
}
