package memory

import "context"

// FeedbackBinding identifies the admitted text and its exact Primary.
// The host ledger stores this opaque value outside the checkout journal.
func (j *Job) FeedbackBinding() string {
	return j.textDigest + Digest(j.repository, j.source.Branch)
}

func (j *Job) BindFeedback(digest string) { j.textDigest = digest }
func (j *Job) NoCandidate() bool          { return j.noCandidate }
func (j *Job) BeginFeedback()             { j.noCandidate = true }

// FeedbackReceipt confirms a durable result against the current registered
// destination. It never dispatches a new transfer on a retry.
func (m *Job) FeedbackReceipt(ctx context.Context, binding string) (string, bool) {
	if m == nil || len(binding) != 128 || binding[64:] != Digest(m.repository, m.source.Branch) {
		return "", false
	}
	db, err := m.source.lockRecovery()
	if err != nil {
		return "", false
	}
	defer db.Close()
	c, err := readCandidate(db, m.id)
	if err != nil {
		return "", false
	}
	if c.Job == "" || c.TextDigest != binding[:64] || c.Repository != m.repository || c.Branch != m.source.Branch || !c.Published || !m.live(ctx) {
		return "", false
	}
	tip, err := m.source.localTip(ctx)
	if err != nil || tip == "" {
		return "", false
	}
	if _, err = m.source.git(ctx, 128, "merge-base", "--is-ancestor", c.Commit, tip); err != nil {
		return "", false
	}
	if now, err := m.source.localTip(ctx); err != nil || now != tip || !m.live(ctx) {
		return "", false
	}
	return c.SyncStatus, true
}
