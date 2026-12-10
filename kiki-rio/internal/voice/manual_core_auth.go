package voice

import (
	"crypto/rand"
	"encoding/hex"
	"net"
	"time"

	"github.com/ryumiel/kiki/kiki-rio/internal/coremodule"
)

const manualCoreAuthDomain = coremodule.ManualAuthDomain
const manualCoreChallengeLifetime = 30 * time.Second

// Manual authority is available only on a direct local TCP connection to a
// manually configured loopback Core. Shared and supervised routes use their
// existing independently authenticated transports.
func manualCoreEligible(route coreRoute, conn net.Conn, shared bool) bool {
	if route == nil || shared || route.manualProof() == nil {
		return false
	}
	if _, protected := conn.(protectedAttachment); protected {
		return false
	}
	local, localOK := conn.LocalAddr().(*net.TCPAddr)
	remote, remoteOK := conn.RemoteAddr().(*net.TCPAddr)
	return localOK && remoteOK && local.IP.IsLoopback() && remote.IP.IsLoopback()
}

func (s *voiceService) handleManualCoreAuth(p *voiceAttachment, c command) error {
	if p.manualAuthority == nil || p.manualAuthority.Err() != nil || s.config.dcs == nil {
		return p.reply(c, "not_ready", "manual_auth_unavailable")
	}
	if s.operation != nil {
		return p.reply(c, "busy", "operation_active")
	}
	if p.manualAuthenticated {
		return p.reply(c, "invalid", "manual_auth_already_verified")
	}
	if c.kind == "manual_core_auth_begin" {
		if _, err := rand.Read(p.manualChallenge[:]); err != nil {
			return err
		}
		p.manualChallengeIssued = true
		p.manualChallengeDeadline = time.Now().Add(manualCoreChallengeLifetime)
		return p.send(object{"type": "manual_core_auth_challenge", "request_id": c.data["request_id"],
			"nonce": hex.EncodeToString(p.manualChallenge[:])})
	}
	validChallenge := p.manualChallengeIssued && time.Now().Before(p.manualChallengeDeadline)
	p.manualChallengeIssued = false
	verify := s.config.dcs.manualProof()
	valid := validChallenge && verify != nil && verify(p.manualChallenge[:], c.data["proof"].(string))
	clear(p.manualChallenge[:])
	if !valid {
		return p.reply(c, "invalid", "manual_auth_failed")
	}
	p.manualAuthenticated = true
	p.dcsActions = true
	return p.reply(c, "ok", "manual_auth_verified")
}
