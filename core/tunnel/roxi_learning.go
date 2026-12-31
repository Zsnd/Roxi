package tunnel

import (
	"slices"
	"strings"
	"time"

	"golang.org/x/net/idna"
)

const (
	learningHistory    = 30 * time.Minute
	maxLearningTargets = 128
	maxPreferences     = 64
)

type roxiAttempt struct {
	at   time.Time
	pair RoxiPair
}
type roxiLearner struct {
	key                              roxiKey
	slot, issue, trialStart          uint64
	mode, family, connection, lastID string
	remaining                        int
	passive, rechecking              bool
	first, last, invalid, cooldown   time.Time
	pairs                            []roxiAttempt
	comparison                       roxiComparison
}

// A proposal does not grant a dial. The matcher must recheck generation,
// slot, rules and the current pin before committing it.
type roxiLab struct {
	generation              uint64
	entries                 []*roxiLearner
	memory, checkpoint      []RoxiSeed
	promotions              []RoxiSeed
	backoffs                []roxiBackoff
	blockedUntil, nextProbe time.Time
	pending                 *roxiJob
	sequence                uint64
	reply                   RoxiStepOutput
}

func (lab *roxiLab) find(k roxiKey) int {
	for i, m := range lab.memory {
		if m.Host == k.host && m.Process == k.process {
			return i
		}
	}
	return -1
}
func (lab *roxiLab) forget(k roxiKey) {
	if i := lab.find(k); i >= 0 {
		lab.memory = slices.Delete(lab.memory, i, i+1)
	}
}

// Discovery already supplies canonical ASCII keys. The former URL host
// parser also rejected malformed IDN labels and hexadecimal IPv4 endings.
func validLearningHost(host string) bool {
	host, _, _ = strings.Cut(host, ":")
	last := host[strings.LastIndexByte(host, '.')+1:]
	if strings.HasPrefix(last, "0x") && strings.Trim(last[2:], "0123456789abcdef") == "" {
		return false
	}
	if strings.Contains(host, "xn--") {
		for _, label := range strings.Split(host, ".") {
			if strings.HasPrefix(label, "xn--") {
				if ascii, err := idna.Lookup.ToASCII(label); err != nil || ascii != label {
					return false
				}
			}
		}
	}
	return true
}
func (lab *roxiLab) save(seed RoxiSeed, now time.Time) {
	if len(seed.Process) > 1024 || !seed.valid(now) || !validLearningHost(seed.Host) {
		return
	}
	seed.ExpiresMs = 0 // Upgrade only a still-valid legacy lease.
	lab.forget(roxiKey{seed.Host, seed.Process})
	lab.memory = slices.Insert(lab.memory, 0, seed)
	if len(lab.memory) > maxPreferences {
		lab.memory = lab.memory[:maxPreferences]
	}
}

type roxiCause uint8

const (
	inconclusive roxiCause = iota
	addressChanged
	dnsFailure
	dialFailure
	proxyFaster
)

func roxiFailure(reason string) roxiCause {
	switch reason {
	case "address":
		return addressChanged
	case "dns":
		return dnsFailure
	default:
		return dialFailure
	}
}

type roxiBackoff struct {
	key     roxiKey
	cause   roxiCause
	strikes int
	until   time.Time
}

func (lab *roxiLab) deadline(k roxiKey, now time.Time) time.Time {
	for _, b := range lab.backoffs {
		if b.key == k && now.Before(b.until) {
			return b.until
		}
	}
	return time.Time{}
}
func (lab *roxiLab) backoff(k roxiKey, cause roxiCause, now time.Time) time.Time {
	strikes := 0
	for i, b := range lab.backoffs {
		if b.key != k {
			continue
		}
		if now.Before(b.until) {
			return b.until
		}
		if b.cause == cause && now.Sub(b.until) < learningHistory {
			strikes = b.strikes
			if strikes < 6 {
				strikes++
			}
		}
		lab.backoffs = slices.Delete(lab.backoffs, i, i+1)
		break
	}
	if len(lab.backoffs) >= 4*maxLearningTargets {
		first := 0
		for i, b := range lab.backoffs {
			if b.until.Before(lab.backoffs[first].until) {
				first = i
			}
		}
		lab.backoffs = slices.Delete(lab.backoffs, first, first+1)
	}
	base, limit := 30*time.Second, 5*time.Minute
	switch cause {
	case dnsFailure:
		base = time.Minute
	case dialFailure:
		base, limit = 5*time.Minute, 4*time.Hour
	case proxyFaster:
		base, limit = time.Hour, 4*time.Hour
	}
	delay := base << strikes
	if delay > limit {
		delay = limit
	}
	until := now.Add(delay)
	lab.backoffs = append(lab.backoffs, roxiBackoff{k, cause, strikes, until})
	return until
}

func (e *roxiLearner) ready(now time.Time) bool {
	if e.passive {
		return true
	}
	if len(e.pairs) == 0 {
		return false
	}
	last := e.pairs[len(e.pairs)-1]
	return now.Sub(last.at) < learningHistory && last.pair.Direct.Status == "ok" && last.pair.HY2.Status == "ok"
}
func (e *roxiLearner) retire(lab *roxiLab, now time.Time, cause roxiCause) {
	e.mode, e.remaining, e.trialStart = "observe", 0, 0
	e.passive, e.rechecking = false, false
	e.pairs = nil
	e.cooldown = lab.backoff(e.key, cause, now)
}
func (e *roxiLearner) activate(mode string) {
	e.mode, e.family, e.remaining = mode, e.comparison.Family, 0
	e.issue++
	if mode == "trial" {
		e.trialStart, e.remaining = e.issue, 3
		e.comparison.DirectN, e.comparison.Direct, e.comparison.Advice = 0, 0, "hold"
	}
}

func (s roxiState) proxyWon() bool {
	if s.SlowMs > 0 && s.SlowBPS == 0 && s.CheckBPS == 0 {
		return s.CheckMs > 0 && s.CheckMs <= s.SlowMs/2 && s.SlowMs-s.CheckMs >= 100
	}
	return s.SlowMs == 0 && s.CheckMs == 0 && s.SlowBPS > 0 && s.SlowBPS <= s.CheckBPS/2 && s.CheckBPS-s.SlowBPS >= 128*1024
}

func (e *roxiLearner) advance(lab *roxiLab, s roxiState, now time.Time) bool {
	e.rechecking = s.Mode == "direct" && (s.SlowBPS > 0 && s.CheckBPS == 0 || s.SlowMs > 0 && s.CheckMs == 0)
	e.remaining = s.Remaining
	ready := !now.Before(lab.blockedUntil) && e.ready(now)
	c := e.comparison
	changed := c.ProxyN > 0 && e.family != c.Family
	switch e.mode {
	case "observe":
		if s.Mode != "observe" || !ready || now.Before(e.cooldown) || c.ProxyN > 0 && s.Family != "" && s.Family != c.Family {
			return false
		}
		fast := false
		if !e.passive && len(e.pairs) > 0 {
			last := e.pairs[len(e.pairs)-1].pair
			fast = roxiFasterMS(uint64(last.Direct.ElapsedMs), uint64(last.HY2.ElapsedMs))
		}
		if c.ProxyN == 0 && (s.Pin == "" || !s.ActiveData && !fast) {
			return false
		}
		e.activate("trial")
		if s.Family != "" {
			e.family = s.Family
		}
		return true
	case "trial":
		if !s.Failed && ready && !changed && c.Advice == "direct" {
			e.activate("direct")
			lab.backoffs = slices.DeleteFunc(lab.backoffs, func(b roxiBackoff) bool { return b.key == e.key })
			return true
		}
	}
	var cause roxiCause
	switch {
	case s.Failed:
		cause = roxiFailure(s.Reason)
	case changed:
		cause = addressChanged
	case c.Advice == "proxy" || e.mode == "direct" && s.proxyWon():
		cause = proxyFaster
	case e.mode == "trial" && (!ready || s.Mode == "observe"), e.mode == "direct" && s.Mode != "direct":
		cause = inconclusive
	default:
		return false
	}
	e.retire(lab, now, cause)
	return true
}

// Discovery belongs to the final rule matcher. A slot recycled for the same
// name must never inherit its predecessor's evidence or pending probe.
func (lab *roxiLab) observe(report roxiSnapshot, now time.Time) bool {
	for _, r := range report.Revoked {
		k := roxiKey{r.Host, r.Process}
		if lab.find(k) < 0 {
			continue
		}
		failed := slices.ContainsFunc(report.States, func(s roxiState) bool { return s.Failed && s.Host == k.host && s.Process == k.process })
		if !failed {
			lab.backoff(k, addressChanged, now)
		}
		lab.forget(k)
	}
	previous := make(map[uint64]*roxiLearner, len(lab.entries))
	for _, e := range lab.entries {
		previous[e.slot] = e
	}
	for i := range lab.entries {
		lab.entries[i] = nil
	}
	lab.entries = lab.entries[:0]
	// Index once per report, preserving delivery order within each bucket.
	byTarget := make(map[roxiKey][]roxiSample)
	wall := now.UnixMilli()
	for _, s := range report.Samples {
		if s.EndMs > wall || uint64(wall)-uint64(s.EndMs) >= uint64(learningHistory.Milliseconds()) {
			continue
		}
		k := roxiKey{s.Host, s.Process}
		byTarget[k] = append(byTarget[k], s)
	}
	changed := false
	for i, s := range report.States {
		if i >= maxLearningTargets {
			break
		}
		if s.Slot == 0 {
			continue
		}
		k := roxiKey{s.Host, s.Process}
		e := previous[s.Slot]
		delete(previous, s.Slot)
		if e == nil || e.key != k {
			if !validRoxiKey(k) || !validLearningHost(k.host) {
				continue
			}
			e = &roxiLearner{key: k, slot: s.Slot, issue: s.TrialID, first: now, mode: "observe", family: "unknown", cooldown: lab.deadline(k, now)}
			if i := lab.find(k); i >= 0 {
				m := lab.memory[i]
				if s.Mode == "direct" && s.Pin == m.Pin && s.Family == m.Family {
					e.mode, e.family = "direct", m.Family
					if e.issue == 0 {
						e.issue = 1
					}
					e.trialStart = e.issue
				} else {
					lab.forget(k)
				}
			}
			if s.Failed || s.Mode == "direct" && e.mode != "direct" {
				e.retire(lab, now, roxiFailure(s.Reason))
				changed = changed || s.Mode == "direct"
			}
		}
		e.pairs = slices.DeleteFunc(e.pairs, func(p roxiAttempt) bool { return now.Sub(p.at) >= learningHistory })
		samples := byTarget[k]
		samples = slices.DeleteFunc(samples, func(sample roxiSample) bool {
			return sample.Exit != "HY2" && (e.trialStart == 0 || sample.TrialID < e.trialStart || sample.TrialID > e.issue)
		})
		e.comparison = roxiAssess(samples)
		old := e.mode
		if e.advance(lab, s, now) {
			changed = true
		}
		if old == "trial" && e.mode == "direct" {
			// Reserve no persistent slot until the matcher installs this pin.
			lab.promotions = append(lab.promotions, RoxiSeed{Host: k.host, Process: k.process, Pin: s.Pin, Family: e.family})
		} else if old == "direct" && e.mode != "direct" {
			lab.forget(k)
		}
		e.connection = s.ConnectionID
		lab.entries = append(lab.entries, e)
	}
	return changed
}
