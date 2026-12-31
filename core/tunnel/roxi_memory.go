package tunnel

import (
	"net/netip"
	"time"
)

// A seed is inert until the app and endpoint actually hit the final MATCH.
// Storing it does not create an observation, dial a remote host or grant a probe.
type RoxiSeed struct {
	Host      string `json:"host"`
	Process   string `json:"process"`
	Family    string `json:"family"`
	Pin       string `json:"pin"`
	ExpiresMs int64  `json:"expiresMs"`
}

type roxiPreference struct {
	RoxiSeed
	retry         time.Time
	attempts      [3]time.Time
	order         uint64
	slot, trialID uint64
}

func (s RoxiSeed) valid(now time.Time) bool {
	pin, err := netip.ParseAddr(s.Pin)
	if err != nil || !validRoxiKey(roxiKey{s.Host, s.Process}) || !RoxiPublic(pin) || pin.Unmap().String() != s.Pin || !s.validAt(now) {
		return false
	}
	family := "v6"
	if pin.Is4() {
		family = "v4"
	}
	host, _, _ := splitRoxiTarget(s.Host)
	if addr, err := netip.ParseAddr(host); err == nil {
		return addr == pin && s.Family == family
	}
	return s.Family == "unknown" || s.Family == family
}

func ApplyRoxiRemembered(gen uint64, rows []RoxiSeed) bool {
	if len(rows) > 64 {
		return false
	}
	now := time.Now()
	seeds := make(map[roxiKey]roxiPreference, len(rows))
	for i, s := range rows {
		key := roxiKey{s.Host, s.Process}
		if !s.valid(now) {
			continue
		}
		seeds[key] = roxiPreference{RoxiSeed: s, order: uint64(len(rows) - i)}
	}
	return applyRoxiChoices(gen, nil, true, seeds)
}

func (s RoxiSeed) validAt(now time.Time) bool {
	// Zero means a verified long-term preference. An explicit older lease
	// must not be revived or extended by a read or a controller replay.
	return s.ExpiresMs == 0 || (s.ExpiresMs > now.UnixMilli() && s.ExpiresMs <= now.Add(7*24*time.Hour).UnixMilli())
}

// Called during discovery under configMux and rx. The actual dial still
// resolves the host, rejects node IPs and protected ranges, and requires the
// same pin. Never renew a lease by reading it or replaying a publication.
func restoreRoxi(k roxiKey, e *roxiEntry, now time.Time, family string) {
	s, ok := rx.seeds[k]
	if !ok {
		return
	}
	pin, err := netip.ParseAddr(s.Pin)
	if err != nil || family != s.Family || !s.validAt(now) || e.nodeIP == pin {
		withdrawRoxi(k)
		return
	}
	e.pin, e.pinFamily = pin, family
	e.set(RoxiChoice{Mode: "direct", Family: family, TrialID: 1}, now)
	e.check.retry, e.check.attempts = s.retry, s.attempts
	s.slot, s.trialID = e.slot, e.id
	rx.seeds[k] = s
	if s.ExpiresMs != 0 {
		e.until = time.UnixMilli(s.ExpiresMs)
	}
}

// Preferences outlive the 128 observation slots. Only real final matches
// create slots. An ordinary eviction never grants or revokes a route.
type RoxiWithdrawal struct {
	Host    string `json:"host"`
	Process string `json:"process"`
}

func rememberRoxi(k roxiKey, e *roxiEntry) {
	if rx.seeds == nil {
		rx.seeds = make(map[roxiKey]roxiPreference)
	}
	rx.nextSeed++
	rx.seeds[k] = roxiPreference{
		RoxiSeed: RoxiSeed{Host: k.host, Process: k.process, Pin: e.pin.String(), Family: e.pinFamily},
		order:    rx.nextSeed, slot: e.slot, trialID: e.id,
	}
	if len(rx.seeds) > 64 {
		oldest := k
		for key, s := range rx.seeds {
			if s.order < rx.seeds[oldest].order {
				oldest = key
			}
		}
		delete(rx.seeds, oldest)
	}
	for i, r := range rx.revoked {
		if r.Host == k.host && r.Process == k.process {
			rx.revoked = append(rx.revoked[:i], rx.revoked[i+1:]...)
			break
		}
	}
}

// Keep withdrawals even when the corresponding slot was evicted or the
// monitor already closed this generation. Only learned routes can add rows.
func withdrawRoxi(k roxiKey) {
	if _, ok := rx.seeds[k]; !ok {
		return
	}
	delete(rx.seeds, k)
	if len(rx.revoked) >= 128 {
		rx.revoked = rx.revoked[1:]
	}
	rx.revoked = append(rx.revoked, RoxiWithdrawal{k.host, k.process})
}
