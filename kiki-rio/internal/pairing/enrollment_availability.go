package pairing

// EnrollmentAvailability returns whether a new enrollment attempt can be
// reserved, and a channel that closes when the caller should read it again.
// Both come from the same Host snapshot. A nil channel marks a closed Host.
func (h *Host) EnrollmentAvailability() (bool, <-chan struct{}) {
	h.mu.Lock()
	defer h.mu.Unlock()
	if h.db == nil {
		return false, nil
	}
	if h.enrollmentChanged == nil {
		h.enrollmentChanged = make(chan struct{})
	}
	return h.shortEnrollmentOpen(), h.enrollmentChanged
}

// The caller owns h.mu.
func (h *Host) invalidateEnrollmentWatch() {
	if h.enrollmentChanged == nil {
		return
	}
	close(h.enrollmentChanged)
	h.enrollmentChanged = nil
	if h.db != nil {
		h.enrollmentChanged = make(chan struct{})
	}
}
