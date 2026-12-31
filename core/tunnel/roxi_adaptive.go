package tunnel

import (
	"context"
	"net"
	"net/netip"
	"sort"
	"strconv"
	"strings"
	"sync"
	"sync/atomic"
	"time"

	"github.com/metacubex/mihomo/common/buf"
	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/tunnel/statistic"
	"github.com/metacubex/sing/common"
	"github.com/metacubex/sing/common/network"
)

// The client owns consent. Only the final MATCH,HY2 branch of a live
// rule-mode session may create a slot for the shared decision engine.
type RoxiChoice struct {
	Slot    uint64 `json:"slot,omitempty"`
	Host    string `json:"host"`
	Process string `json:"process"`
	Mode    string `json:"mode"`
	Family  string `json:"family"`
	TrialID uint64 `json:"trialId"`
	TTLSecs uint32 `json:"ttlSecs"`
}

type roxiKey struct{ host, process string }

type roxiEntry struct {
	check     roxiRecheck
	health    [4]roxiBaseline
	reason    string
	setup     time.Duration
	slot      uint64
	nodeIP    netip.Addr
	lastSeen  time.Time
	order     uint64
	open      int
	recent    *statistic.TrackerInfo
	pending   *statistic.TrackerInfo
	ctx       context.Context
	cancel    context.CancelFunc
	created   time.Time
	dialCtx   context.Context
	stopDial  context.CancelFunc
	pin       netip.Addr
	pinFamily string
	activeID  string
	failed    bool
	issued    string
	mode      string
	family    string
	id        uint64
	until     time.Time
	remaining int
	failures  int
	inFlight  bool
}

type roxiSample struct {
	statistic.RoxiDelivery
	TrialID uint64 `json:"trialId"`
	Host    string `json:"host"`
	Process string `json:"process"`
	Family  string `json:"family"`
}

type roxiState struct {
	SlowMs       uint64 `json:"slowMs,omitempty"`
	CheckMs      uint64 `json:"checkMs,omitempty"`
	Reason       string `json:"reason,omitempty"`
	SlowBPS      uint64 `json:"slowBps,omitempty"`
	CheckBPS     uint64 `json:"checkBps,omitempty"`
	Slot         uint64 `json:"slot"`
	ConnectionID string `json:"connectionId"`
	Host         string `json:"host"`
	Process      string `json:"process"`
	Mode         string `json:"mode"`
	Remaining    int    `json:"remaining"`
	Failed       bool   `json:"failed"`
	Pin          string `json:"pin"`
	Family       string `json:"family"`
	TrialID      uint64 `json:"trialId"`
	ActiveData   bool   `json:"activeData,omitempty"`
}

type roxiSnapshot struct {
	Generation uint64           `json:"generation"`
	Revoked    []RoxiWithdrawal `json:"revoked,omitempty"`
	Samples    []roxiSample     `json:"samples"`
	States     []roxiState      `json:"states"`
}

// Lock order: configMux, then rx. No I/O while holding either lock.
var rx struct {
	sync.Mutex
	active     atomic.Bool
	automatic  bool
	nextSlot   uint64
	order      uint64
	generation uint64
	sealed     bool
	changed    time.Time
	entries    map[roxiKey]*roxiEntry
	seeds      map[roxiKey]roxiPreference
	nextSeed   uint64
	revoked    []RoxiWithdrawal
	samples    []roxiSample
	learning   *roxiLab
}

func resetRoxi() {
	statistic.DefaultManager.AdvanceRoxiPolicy()
	rx.Lock()
	defer rx.Unlock()
	rx.active.Store(false)
	rx.learning = nil
	rx.automatic = false
	for _, e := range rx.entries {
		e.cancel()
	}
	rx.changed = time.Now()
	rx.sealed = true
	rx.entries = nil
	rx.seeds = nil
	rx.revoked = nil
	rx.samples = nil
}

// Both global-proxy and rule mode use a final MATCH,HY2 in generated configs.
// Only rule mode installs the two mandatory CN providers.
func roxiEnabled() bool {
	if mode != Rule || len(rules) == 0 || ruleProviders["cn-domain"] == nil || ruleProviders["cn-ip"] == nil {
		return false
	}
	last := rules[len(rules)-1]
	h, d := proxies["HY2"], proxies["DIRECT"]
	return last.RuleType() == C.MATCH && last.Adapter() == "HY2" && h != nil && h.Type() == C.Hysteria2 && d != nil && d.Type() == C.Direct
}

func roxiHost(raw string) string {
	if ip, err := netip.ParseAddr(raw); err == nil {
		return ip.Unmap().String()
	}
	return strings.ToLower(strings.TrimSuffix(raw, "."))
}

func validRoxiKey(k roxiKey) bool {
	_, _, valid := splitRoxiTarget(k.host)
	return valid && k.process != "" && k.process != "未知" && len(k.process) <= 32768 && strings.IndexByte(k.process, 0) < 0
}

// The original HTTPS key stays unchanged. Other ports are explicit so a
// choice for one service can never apply to another on the same IP.
func roxiEndpoint(host string, port uint16) string {
	if port == 443 {
		return host
	}
	return net.JoinHostPort(host, strconv.Itoa(int(port)))
}

func splitRoxiTarget(key string) (string, uint16, bool) {
	host, port := key, uint16(443)
	if h, p, err := net.SplitHostPort(key); err == nil {
		n, err := strconv.ParseUint(p, 10, 16)
		if err != nil || n == 0 {
			return "", 0, false
		}
		host, port = h, uint16(n)
	}
	if key != roxiEndpoint(host, port) {
		return "", 0, false
	}
	if ip, err := netip.ParseAddr(host); err == nil {
		return host, port, host == ip.Unmap().String() && RoxiPublic(ip)
	}
	return host, port, (port == 80 || port == 443) && validRoxiDomain(host)
}

func validRoxiDomain(h string) bool {
	if !strings.Contains(h, ".") {
		return false
	}
	for _, suffix := range []string{"localhost", "lan", "local", "arpa", "localdomain", "internal", "home", "onion", "invalid", "test", "example"} {
		if h == suffix || strings.HasSuffix(h, "."+suffix) {
			return false
		}
	}
	return validRoxiLabelSequence(h)
}

func validRoxiLabelSequence(h string) bool {
	if len(h) > 253 || strings.Trim(h[strings.LastIndexByte(h, '.')+1:], "0123456789") == "" {
		return false
	}
	for _, label := range strings.Split(h, ".") {
		if len(label) == 0 || len(label) > 63 || label[0] == '-' || label[len(label)-1] == '-' {
			return false
		}
		for i := 0; i < len(label); i++ {
			b := label[i]
			if !(b >= 'a' && b <= 'z' || b >= '0' && b <= '9' || b == '-') {
				return false
			}
		}
	}
	return true
}

func (e *roxiEntry) expire(now time.Time) {
	if e.mode == "direct" && e.until.IsZero() {
		return
	}
	if e.mode != "observe" && (!now.Before(e.until) || !now.Round(0).Before(e.until.Round(0))) {
		e.mode = "observe"
		e.remaining = 0
		e.stopDial()
	}
}

func (e *roxiEntry) set(c RoxiChoice, now time.Time) {
	// Retain the issuance even when the budget expired or was retired on
	// failures. Syncing another host must never replenish it.
	if e.issued == c.Mode && e.id == c.TrialID {
		e.expire(now)
		return
	}
	if e.stopDial != nil {
		e.stopDial()
	}
	e.dialCtx, e.stopDial = context.WithCancel(e.ctx)
	e.pending = nil
	e.check = roxiRecheck{}
	e.health = [4]roxiBaseline{}
	e.reason = ""
	e.failed = false
	e.issued, e.mode, e.id, e.family = c.Mode, c.Mode, c.TrialID, c.Family
	e.remaining, e.failures = 0, 0
	d := time.Duration(c.TTLSecs) * time.Second
	if c.Mode == "trial" {
		if d == 0 || d > 10*time.Minute {
			d = 10 * time.Minute
		}
		e.remaining = 3
	} else if c.Mode == "direct" {
		if d == 0 {
			// Only a pinned automatic slot may opt out of time-based expiry.
			// Each dial still has to verify the current address and rules.
			if e.slot != 0 && e.pin.IsValid() && e.pinFamily == c.Family {
				e.until = time.Time{}
				return
			}
			d = 24 * time.Hour
		} else if d > 7*24*time.Hour {
			d = 7 * 24 * time.Hour
		}
	}
	e.until = now.Add(d)
}

func ApplyRoxiChoices(gen uint64, choices []RoxiChoice) bool {
	return applyRoxiChoices(gen, choices, false, nil)
}

// An automatic epoch starts empty. The matcher owns membership, and the
// controller can update only a slot that was actually observed in this epoch.
func ApplyRoxiAutomatic(gen uint64, choices []RoxiChoice) bool {
	return applyRoxiChoices(gen, choices, true, nil)
}

func applyRoxiChoices(gen uint64, choices []RoxiChoice, automatic bool, seeds map[roxiKey]roxiPreference) bool {
	if gen == 0 || len(choices) > 256 {
		return false
	}
	configMux.RLock()
	defer configMux.RUnlock()
	if (automatic || len(choices) > 0) && !roxiEnabled() {
		return false
	}
	next := make(map[roxiKey]*roxiEntry, len(choices))
	for i := range choices {
		c := &choices[i]
		c.Host = roxiHost(c.Host)
		if c.Family == "" {
			c.Family = "unknown"
		}
		k := roxiKey{c.Host, c.Process}
		if _, dup := next[k]; dup || !validRoxiKey(k) {
			return false
		}
		if c.Mode != "observe" && c.Mode != "trial" && c.Mode != "direct" {
			return false
		}
		if c.Family != "unknown" && c.Family != "v4" && c.Family != "v6" {
			return false
		}
		target, port, _ := splitRoxiTarget(k.host)
		if !automatic && (port != 443 || !validRoxiDomain(target)) {
			return false
		}
		if host, _, err := net.SplitHostPort(proxies["HY2"].Addr()); err == nil && target == roxiHost(host) {
			return false
		}
		next[k] = nil
	}
	rx.Lock()
	defer rx.Unlock()
	if gen < rx.generation || (gen == rx.generation && rx.sealed && (automatic || len(next) > 0)) {
		return false
	}
	newEpoch := gen != rx.generation
	if seeds != nil && (!newEpoch || !automatic) {
		return false
	}
	if (newEpoch && automatic && len(choices) != 0) || (!newEpoch && automatic != rx.automatic) {
		return false
	}
	if !newEpoch {
		for _, c := range choices {
			e := rx.entries[roxiKey{c.Host, c.Process}]
			if e == nil || (automatic && c.Slot != e.slot) {
				continue
			}
			// Revocation may retain the last issue ID. Reopening a grant
			// requires a new ID, so a delayed callback cannot undo a stop.
			if c.TrialID < e.id || (c.Mode != "observe" && e.id == c.TrialID && (e.issued != c.Mode || e.family != c.Family)) {
				return false
			}
		}
	}
	now := time.Now()
	if automatic && !newEpoch {
		for _, c := range choices {
			key := roxiKey{c.Host, c.Process}
			e := rx.entries[key]
			if e == nil || e.slot != c.Slot {
				// A slow-route withdrawal may arrive just after observation
				// eviction. It must not affect a newer grant for the same key.
				if s, ok := rx.seeds[key]; ok && e == nil && c.Mode == "observe" && c.Slot != 0 && s.slot == c.Slot && c.TrialID >= s.trialID {
					withdrawRoxi(key)
				}
				continue
			}
			// A stale controller report may race DNS invalidation or an
			// unsuccessful trial. Never reactivate it with an absent pin.
			if c.Mode != "observe" && (!e.pin.IsValid() || e.pinFamily != c.Family || c.Mode == "direct" && e.failed) {
				continue
			}
			changed := e.id != c.TrialID || e.issued != c.Mode
			e.set(c, now)
			if changed {
				if e.mode == "direct" && e.until.IsZero() {
					rememberRoxi(key, e)
				} else if _, ok := rx.seeds[key]; ok {
					withdrawRoxi(key)
				}
			}
		}
		return true
	}
	for _, c := range choices {
		k := roxiKey{c.Host, c.Process}
		e := rx.entries[k]
		if newEpoch || e == nil {
			ctx, cancel := context.WithCancel(context.Background())
			e = &roxiEntry{ctx: ctx, cancel: cancel, created: now}
		}
		e.set(c, now)
		next[k] = e
	}
	for k, e := range rx.entries {
		if e != next[k] {
			e.cancel()
		}
	}
	if newEpoch || len(next) == 0 {
		rx.samples = nil
	} else {
		retained := rx.samples[:0]
		for _, s := range rx.samples {
			if next[roxiKey{s.Host, s.Process}] != nil {
				retained = append(retained, s)
			}
		}
		rx.samples = retained
	}
	if newEpoch {
		if !automatic || rx.learning == nil || rx.learning.generation != gen {
			rx.learning = nil
		}
		// A network monitor can win the race to seal an epoch. Preserve its
		// receipt across retries, never into the next automatic session.
		if automatic || !rx.automatic || gen != rx.generation+1 || len(next) > 0 {
			rx.revoked = nil
		}
		rx.nextSeed = 64
		rx.sealed = false
		rx.seeds = seeds
	}
	rx.generation, rx.entries = gen, next
	rx.automatic = automatic
	rx.active.Store(automatic || len(next) > 0)
	return true
}

func RoxiSnapshot() roxiSnapshot {
	rx.Lock()
	defer rx.Unlock()
	s := roxiSnapshot{Generation: rx.generation, States: make([]roxiState, 0, len(rx.entries))}
	s.Revoked = append([]RoxiWithdrawal(nil), rx.revoked...)
	now := time.Now()
	for k, e := range rx.entries {
		e.expire(now)
		if rx.automatic && e.idle() && now.Sub(e.lastSeen) >= 30*time.Minute {
			dropRoxi(k)
			continue
		}
		state := roxiState{Reason: e.reason, Slot: e.slot, Host: k.host, Process: k.process, Mode: e.mode, Remaining: e.remaining, Failed: e.failed, TrialID: e.id}
		if e.mode == "direct" && now.Before(e.check.until) {
			if e.check.candidate != 0 {
				e.check.settleIdle(now)
			}
			if e.check.page {
				state.SlowMs, state.CheckMs = e.check.slow, e.check.proxy
			} else {
				state.SlowBPS, state.CheckBPS = e.check.slow, e.check.proxy
			}
		}
		if e.pin.IsValid() {
			state.Pin, state.Family = e.pin.String(), e.pinFamily
			// Large downloads can keep a tracker open for hours. Real bytes
			// can open a bounded trial, never count as a completed sample.
			if e.mode == "observe" && e.activeID != "" {
				if current := statistic.DefaultManager.Get(e.activeID); current != nil {
					state.ActiveData = current.Info().DownloadTotal.Load() >= 4<<10
				} else {
					e.activeID = ""
				}
			}
		}
		if e.recent != nil {
			if e.fresh(now) {
				state.ConnectionID = e.recent.UUID.String()
			} else {
				e.recent = nil
			}
		}
		s.States = append(s.States, state)
	}
	s.Samples = append([]roxiSample{}, rx.samples...)
	sort.Slice(s.States, func(i, j int) bool {
		a, b := s.States[i], s.States[j]
		if a.Host == b.Host {
			return a.Process < b.Process
		}
		return a.Host < b.Host
	})
	return s
}

var rxSpecial = []netip.Prefix{
	netip.MustParsePrefix("0.0.0.0/8"), netip.MustParsePrefix("100.64.0.0/10"),
	netip.MustParsePrefix("198.18.0.0/15"), netip.MustParsePrefix("240.0.0.0/4"),
	netip.MustParsePrefix("192.0.2.0/24"), netip.MustParsePrefix("198.51.100.0/24"),
	netip.MustParsePrefix("203.0.113.0/24"), netip.MustParsePrefix("2001:db8::/32"),
	netip.MustParsePrefix("192.0.0.0/24"), netip.MustParsePrefix("192.88.99.0/24"),
	netip.MustParsePrefix("2001::/23"), netip.MustParsePrefix("2002::/16"),
	netip.MustParsePrefix("3fff::/20"),
}

func RoxiPublic(ip netip.Addr) bool {
	ip = ip.Unmap()
	if !ip.IsGlobalUnicast() || ip.IsPrivate() || ip.Zone() != "" || resolver.IsFakeIP(ip) {
		return false
	}
	if ip.Is6() && ip.As16()[0]&0xe0 != 0x20 {
		return false
	}
	for _, p := range rxSpecial {
		if p.Contains(ip) {
			return false
		}
	}
	return true
}

// Only recheck IP-based rules after an authorized lookup. Do not resolve
// domains in the regular match loop, nor increment live rule hit counters.
func RoxiAllowsIP(ip netip.Addr) bool {
	ip = ip.Unmap()
	if !RoxiPublic(ip) {
		return false
	}
	configMux.RLock()
	defer configMux.RUnlock()
	if !roxiEnabled() {
		return false
	}
	m := &C.Metadata{DstIP: ip, NetWork: C.TCP, DstPort: 443}
	for _, r := range rules {
		if r.RuleType() != C.IPCIDR && !(r.RuleType() == C.RuleSet && r.Payload() == "cn-ip") {
			continue
		}
		if w, ok := r.(C.RuleWrapper); ok {
			r = w.Unwrap()
		}
		if match, _ := r.Match(m, C.RuleMatchHelper{}); match {
			return false
		}
	}
	return true
}

// RoxiDestination derives the endpoint from the actual application socket.
// Only a named HTTPS service may receive a pair of independent TLS handshakes.
func RoxiDestination(m *C.Metadata) (key, host string, passive, ok bool) {
	if m == nil || m.NetWork != C.TCP || m.DstPort == 0 || m.Type == C.INNER || m.SpecialProxy != "" || m.SpecialRules != "" ||
		!strings.EqualFold(m.Host, m.RuleHost()) || m.DstIP.IsValid() && !RoxiPublic(m.DstIP) {
		return "", "", false, false
	}
	if m.Host == "" {
		if !m.DstIP.IsValid() {
			return "", "", false, false
		}
		host = m.DstIP.Unmap().String()
		return roxiEndpoint(host, m.DstPort), host, true, true
	}
	host = roxiHost(m.Host)
	if (m.DstPort != 80 && m.DstPort != 443) || !validRoxiDomain(host) {
		return "", "", false, false
	}
	return roxiEndpoint(host, m.DstPort), host, m.DstPort == 80, true
}

func roxiTarget(m *C.Metadata) (roxiKey, string, bool) {
	key, _, _, ok := RoxiDestination(m)
	if !ok {
		return roxiKey{}, "", false
	}
	process := m.ProcessPath
	if process == "" {
		process = m.Process
	}
	family := "unknown"
	// A fake IP or a proxy's server IP does not identify the origin family.
	if m.DstIP.IsValid() {
		family = "v6"
		if m.DstIP.Unmap().Is4() {
			family = "v4"
		}
	}
	return roxiKey{key, process}, family, true
}

func (e *roxiEntry) idle() bool {
	return e.open == 0 && e.mode == "observe" && !e.inFlight
}

func (e *roxiEntry) fresh(now time.Time) bool {
	return e.recent != nil && now.Sub(e.recent.Start) < time.Minute && now.Before(e.recent.Start.Round(0).Add(time.Minute))
}

func dropRoxi(k roxiKey) {
	rx.entries[k].cancel()
	delete(rx.entries, k)
	discardRoxiSamples(k)
}

func discardRoxiSamples(k roxiKey) {
	kept := rx.samples[:0]
	for _, s := range rx.samples {
		if s.Host != k.host || s.Process != k.process {
			kept = append(kept, s)
		}
	}
	for i := len(kept); i < len(rx.samples); i++ {
		rx.samples[i] = roxiSample{}
	}
	rx.samples = kept
}

// Called under configMux.RLock and rx.Lock, only on the final MATCH.
func discoverRoxi(k roxiKey, m *C.Metadata, base C.Proxy, now time.Time, family string) *roxiEntry {
	if !validRoxiKey(k) {
		return nil
	}
	node, _, err := net.SplitHostPort(base.Addr())
	if err != nil || roxiHost(node) == roxiHost(m.Host) {
		return nil
	}
	ip, _ := netip.ParseAddr(node)
	if ip.IsValid() && ip.Unmap() == m.DstIP.Unmap() {
		return nil
	}
	if len(rx.entries) >= 128 {
		var oldest *roxiEntry
		var victim roxiKey
		for other, e := range rx.entries {
			e.expire(now)
			// Long-lived choices must not permanently fill the observation
			// table. Leave in-progress transfers and trials undisturbed.
			available := e.idle() || e.open == 0 && !e.inFlight && e.mode == "direct" && e.until.IsZero()
			if available && (oldest == nil || e.order < oldest.order) {
				oldest, victim = e, other
			}
		}
		if oldest == nil {
			return nil
		}
		dropRoxi(victim)
	}
	ctx, cancel := context.WithCancel(context.Background())
	rx.nextSlot++
	e := &roxiEntry{ctx: ctx, cancel: cancel, created: now, slot: rx.nextSlot, lastSeen: now, nodeIP: ip.Unmap()}
	e.set(RoxiChoice{Mode: "observe", Family: "unknown"}, now)
	restoreRoxi(k, e, now, family)
	rx.entries[k] = e
	return e
}

// Capture only the matching fields of an actual HY2 tracker. A short stream
// may close before the next poll. Never keep connection handles or user data.
func (f *roxiFlow) remember(info *statistic.TrackerInfo) {
	if f.entry.slot == 0 || f.direct || info.Chain.Last() != "HY2" || info.Rule != "Match" || info.RulePayload != "" {
		return
	}
	m := info.Metadata
	key, _, ok := roxiTarget(m)
	if !ok || key != f.key {
		return
	}
	snapshot := &statistic.TrackerInfo{UUID: info.UUID, Start: info.Start, Chain: C.Chain{"HY2"}, Rule: "Match",
		Metadata: &C.Metadata{Type: m.Type, NetWork: m.NetWork, DstPort: m.DstPort, Host: m.Host, SniffHost: m.SniffHost, DstIP: m.DstIP, Process: m.Process, ProcessPath: m.ProcessPath}}
	rx.Lock()
	defer rx.Unlock()
	e := f.entry
	if rx.entries[key] == e && e.mode == "observe" && (e.recent == nil || !snapshot.Start.Before(e.recent.Start)) {
		e.recent = snapshot
	}
}

// A generation-scoped immutable reference bridges the gap between controller
// polls. The grant step below rechecks and consumes the reference atomically.
func RoxiProbeInfo(gen uint64, id string) (*statistic.TrackerInfo, bool) {
	rx.Lock()
	defer rx.Unlock()
	if gen != rx.generation {
		return nil, false
	}
	if !rx.automatic {
		if t := statistic.DefaultManager.Get(id); t != nil {
			return t.Info(), false
		}
		return nil, false
	}
	now := time.Now()
	for _, e := range rx.entries {
		if e.mode == "observe" && e.fresh(now) && e.recent.UUID.String() == id {
			return e.recent, true
		}
	}
	return nil, true
}

func RoxiGrant(gen uint64, info *statistic.TrackerInfo) (context.Context, bool) {
	if info == nil || info.Rule != "Match" || info.RulePayload != "" || info.Chain.Last() != "HY2" {
		return nil, false
	}
	key, _, ok := roxiTarget(info.Metadata)
	if !ok {
		return nil, false
	}
	configMux.RLock()
	defer configMux.RUnlock()
	if !roxiEnabled() {
		return nil, false
	}
	// A long-lived tracker may carry a decision made before a provider
	// refresh. Check the current rule set without re-resolving the name.
	m := info.Metadata.Clone()
	for _, r := range rules[:len(rules)-1] {
		if w, ok := r.(C.RuleWrapper); ok {
			r = w.Unwrap()
		}
		if hit, _ := r.Match(m, C.RuleMatchHelper{}); hit {
			return nil, false
		}
	}
	rx.Lock()
	defer rx.Unlock()
	e := rx.entries[key]
	if gen != rx.generation || e == nil || info.Start.Before(rx.changed) || info.Start.Before(e.created) {
		return nil, false
	}
	if rx.automatic {
		if e.mode != "observe" || e.recent != info || !e.fresh(time.Now()) {
			return nil, false
		}
		e.recent, e.pending = nil, info
	}
	return e.ctx, true
}

// BindRoxiProbe reports whether a successful pair continues the current
// streak. Callers publishing probe results also need to distinguish rotation.
func BindRoxiProbe(gen uint64, info *statistic.TrackerInfo, grant context.Context, ip netip.Addr) bool {
	valid, changed := BindRoxiProbeResult(gen, info, grant, ip)
	return valid && !changed
}

// BindRoxiProbeResult binds the destination validated by the authorized
// tracker and DNS, plus both TLS handshakes for HTTPS domain targets.
// Only a valid change retires old samples. The family describes the original
// tracker, which may be unknown for a domain CONNECT.
func BindRoxiProbeResult(gen uint64, info *statistic.TrackerInfo, grant context.Context, ip netip.Addr) (valid, changed bool) {
	ip = ip.Unmap()
	if info == nil || !RoxiAllowsIP(ip) {
		return false, false
	}
	k, family, ok := roxiTarget(info.Metadata)
	if !ok || (info.Metadata.DstIP.IsValid() && info.Metadata.DstIP.Unmap() != ip) {
		return false, false
	}
	rx.Lock()
	defer rx.Unlock()
	e := rx.entries[k]
	if gen != rx.generation || e == nil || e.ctx != grant || grant.Err() != nil || info.Start.Before(e.created) {
		return false, false
	}
	if rx.automatic {
		if e.pending != info || e.mode != "observe" {
			return false, false
		}
		e.pending = nil
	}
	changed = e.pin.IsValid() && (ip != e.pin || family != e.pinFamily)
	e.pin, e.pinFamily = ip, family
	e.activeID = info.UUID.String()
	if changed {
		e.setup = 0
		e.stopDial()
		e.mode, e.remaining = "observe", 0
		discardRoxiSamples(k)
	}
	return true, changed
}

type roxiFlow struct {
	C.Rule
	accepted      time.Time
	budget        time.Duration
	liveWindows   bool
	overlap       bool
	comparison    time.Time
	original      C.Proxy
	key           roxiKey
	entry         *roxiEntry
	direct, trial bool
	id            uint64
	family        string
	pin           netip.Addr
	grant         context.Context
}

// Start the user-facing timer when the application stream reached the core.
// Throughput windows keep their own post-setup clock.
func (f *roxiFlow) RoxiStarted() time.Time { return f.accepted }

func (f *roxiFlow) Payload() string {
	if f.direct {
		return "roxi-adaptive"
	}
	return f.Rule.Payload()
}
func (f *roxiFlow) Adapter() string {
	if f.direct {
		return "DIRECT"
	}
	return f.Rule.Adapter()
}

// A changed destination invalidates the old evidence on its first sighting.
// Preserve the issue ID so a queued publication cannot restore the old route.
func (e *roxiEntry) invalidatePin(k roxiKey) {
	withdrawRoxi(k)
	e.stopDial()
	e.pending, e.recent = nil, nil
	e.pin, e.pinFamily = netip.Addr{}, ""
	e.activeID = ""
	e.reason = "address"
	e.setup = 0
	e.mode, e.remaining, e.failed = "observe", 0, true
	discardRoxiSamples(k)
}

// Called with configMux.RLock held, only after every earlier rule missed.
func selectRoxi(m *C.Metadata, r C.Rule, base C.Proxy) (C.Proxy, *roxiFlow) {
	if !rx.active.Load() || !roxiEnabled() {
		return nil, nil
	}
	k, family, ok := roxiTarget(m)
	if !ok {
		return nil, nil
	}
	rx.Lock()
	defer rx.Unlock()
	e := rx.entries[k]
	now := time.Now()
	if rx.automatic && e == nil {
		e = discoverRoxi(k, m, base, now, family)
	}
	if e == nil || (e.nodeIP.IsValid() && e.nodeIP == m.DstIP.Unmap()) {
		return nil, nil
	}
	if rx.automatic {
		e.open++
		e.lastSeen = now
		if e.pin.IsValid() && (family != e.pinFamily || m.DstIP.IsValid() && m.DstIP.Unmap() != e.pin) {
			e.invalidatePin(k)
		}
	}
	e.expire(now)
	f := &roxiFlow{overlap: e.open > 1, Rule: r, original: base, key: k, entry: e, family: family, id: e.id, pin: e.pin, grant: e.dialCtx}
	if family == e.family && e.pin.IsValid() && e.pinFamily == family && (!m.DstIP.IsValid() || m.DstIP.Unmap() == e.pin) {
		if e.mode == "trial" && !e.inFlight && e.remaining > 0 {
			e.remaining--
			e.inFlight = true
			f.direct, f.trial = true, true
		} else if e.mode == "direct" {
			f.comparison = e.check.use(now)
			f.direct = f.comparison.IsZero()
			if !f.direct {
				f.keepRetry()
			}
		}
	}
	if f.direct {
		if e.slot != 0 {
			f.budget = roxiSetupBudget(f.trial, e.failures, e.setup)
		}
		return proxies["DIRECT"], f
	}
	return base, f
}

// An unavailable lookup cannot authorize this dial. Unlike a positive
// address change, it is not proof that the saved pin has gone stale.
func (f *roxiFlow) dialTarget(ctx context.Context, m *C.Metadata) (target *C.Metadata, transient bool) {
	host, port, valid := splitRoxiTarget(f.key.host)
	if !valid || m.DstPort != port || f.grant.Err() != nil || !f.pin.IsValid() || (m.DstIP.IsValid() && m.DstIP.Unmap() != f.pin) {
		return nil, false
	}
	lookup, cancel := context.WithTimeout(ctx, 2*time.Second)
	defer cancel()
	stop := context.AfterFunc(f.grant, cancel)
	defer stop()
	node, _, err := net.SplitHostPort(f.original.Addr())
	if err != nil {
		return nil, false
	}
	nodes, err := resolver.LookupIPWithResolver(lookup, node, resolver.ProxyServerHostResolver)
	if err != nil || len(nodes) == 0 || lookup.Err() != nil {
		return nil, true
	}
	var addrs []netip.Addr
	if ip, err := netip.ParseAddr(host); err == nil {
		if ip != m.DstIP.Unmap() {
			return nil, false
		}
		addrs = []netip.Addr{ip}
	} else {
		addrs, err = resolver.LookupIPWithResolver(lookup, host, resolver.DirectHostResolver)
		if err != nil || len(addrs) == 0 || lookup.Err() != nil {
			return nil, true
		}
	}
	found := false
	for _, a := range addrs {
		a = a.Unmap()
		if !RoxiAllowsIP(a) {
			return nil, false
		}
		for _, n := range nodes {
			if a == n.Unmap() {
				return nil, false
			}
		}
		found = found || a == f.pin
	}
	if !found {
		return nil, false
	}
	rx.Lock()
	defer rx.Unlock()
	e := rx.entries[f.key]
	if e != f.entry || e.id != f.id || e.pin != f.pin {
		return nil, false
	}
	e.expire(time.Now())
	if e.mode == "observe" || (e.mode == "trial") != f.trial {
		return nil, false
	}
	target = m.Clone()
	target.Host = ""
	target.DstIP = f.pin
	return target, false
}

// Open one TCP stream without writing user data. A failed or withdrawn
// attempt can safely fall back to the normal HY2 dial path.
func (f *roxiFlow) dialOnce(ctx context.Context, p C.Proxy, m *C.Metadata) C.Conn {
	started := time.Now()
	attempt := ctx
	if f.budget > 0 {
		var cancel context.CancelFunc
		attempt, cancel = context.WithTimeout(ctx, f.budget)
		defer cancel()
	}
	target, transient := f.dialTarget(attempt, m)
	if target == nil {
		// A remembered destination must be confirmed before every use.
		// A cancellation is not a network failure.
		if f.grant.Err() == nil && ctx.Err() == nil {
			if transient || f.entry.slot == 0 {
				f.recordOutcome(false, "dns")
			} else {
				rx.Lock()
				if e := rx.entries[f.key]; e == f.entry && e.id == f.id && e.pin == f.pin && f.grant.Err() == nil {
					e.invalidatePin(f.key)
				}
				rx.Unlock()
			}
		}
		return nil
	}
	dial, cancel := context.WithTimeout(attempt, 4*time.Second)
	defer cancel()
	stop := context.AfterFunc(f.grant, cancel)
	defer stop()
	if f.grant.Err() != nil {
		return nil
	}
	conn, err := p.DialContext(dial, target)
	if f.grant.Err() == nil {
		if err == nil && conn != nil && dial.Err() == nil {
			if f.budget > 0 {
				f.noteSetup(time.Since(started))
			}
			return &roxiReply{Conn: conn, flow: f}
		}
		if ctx.Err() == nil {
			f.recordResult(false)
		}
	}
	if conn != nil {
		_ = conn.Close()
	}
	return nil
}

// The relay unwraps both sides for zero-copy forwarding. Observe only the
// initial exchange, then allow it to unwrap this layer. No request bytes are
// stored or replayed. A failed exchange affects future connections only.
type roxiReply struct {
	C.Conn
	flow    *roxiFlow
	started atomic.Bool
	done    atomic.Bool
}

func (c *roxiReply) Upstream() any                   { return c.Conn }
func (c *roxiReply) ReaderPossiblyReplaceable() bool { return true }
func (c *roxiReply) WriterPossiblyReplaceable() bool { return true }
func (c *roxiReply) ReaderReplaceable() bool         { return c.done.Load() }
func (c *roxiReply) WriterReplaceable() bool         { return c.started.Load() }

func (c *roxiReply) result(success bool) {
	if c.started.Load() && c.done.CompareAndSwap(false, true) {
		c.flow.recordResult(success)
	}
}

func (c *roxiReply) Write(p []byte) (int, error) {
	if len(p) > 0 {
		c.started.Store(true)
	}
	n, err := c.Conn.Write(p)
	if err != nil {
		c.result(false)
	}
	return n, err
}

func (c *roxiReply) WriteBuffer(b *buf.Buffer) error {
	if b.Len() > 0 {
		c.started.Store(true)
	}
	err := c.Conn.WriteBuffer(b)
	if err != nil {
		c.result(false)
	}
	return err
}

func (c *roxiReply) Read(p []byte) (int, error) {
	n, err := c.Conn.Read(p)
	if n > 0 || err != nil {
		c.result(n > 0)
	}
	return n, err
}

func (c *roxiReply) ReadBuffer(b *buf.Buffer) error {
	err := c.Conn.ReadBuffer(b)
	if b.Len() > 0 || err != nil {
		c.result(b.Len() > 0)
	}
	return err
}

// Relay signals a client-side EOF via CloseWrite or Close. Mark that
// cancellation neutral before it causes a read error on the outbound.
func (c *roxiReply) CloseWrite() error {
	c.done.Store(true)
	if half, ok := common.Cast[network.WriteCloser](c.Conn); ok {
		return half.CloseWrite()
	}
	return c.Conn.Close()
}

func (c *roxiReply) Close() error {
	c.done.Store(true)
	return c.Conn.Close()
}

func (f *roxiFlow) recordResult(success bool) {
	f.recordOutcome(success, "dial")
}

func (f *roxiFlow) recordOutcome(success bool, reason string) {
	if !f.direct {
		return
	}
	rx.Lock()
	defer rx.Unlock()
	e := f.entry
	if rx.entries[f.key] != e || f.grant.Err() != nil || e.id != f.id || (e.mode == "trial") != f.trial {
		return
	}
	if success {
		e.failures = 0
		return
	}
	e.failures++
	if e.failures >= 2 {
		e.reason = reason
		withdrawRoxi(f.key)
		e.failed = true
		e.stopDial()
		e.mode = "observe"
		e.remaining = 0
	}
}

func (f *roxiFlow) release() {
	if !f.trial && f.entry.slot == 0 {
		return
	}
	rx.Lock()
	defer rx.Unlock()
	e := f.entry
	if e.slot != 0 {
		if !f.comparison.IsZero() && f.currentDirectGrant() && f.entry.check.until == f.comparison {
			f.entry.check.inconclusive(time.Now())
			f.keepRetry()
		}
		e.open--
		e.lastSeen = time.Now()
		// Multiple short flows often finish in the same Windows clock tick.
		rx.order++
		e.order = rx.order
	}
	if !f.trial {
		return
	}
	e.inFlight = false
	if e.mode == "trial" && e.remaining == 0 {
		e.mode = "observe"
	}
}

func (f *roxiFlow) ReportRoxi(s statistic.RoxiDelivery) {
	// A short request can trigger a TLS comparison via its tracker, but
	// must not evict download evidence from the bounded sample window.
	if f.comparison.IsZero() && f.entry.slot != 0 && s.T4Ms == 0 && s.T64Ms == 0 && s.T512Ms == 0 && s.BPS == 0 && !s.Stalled {
		return
	}
	rx.Lock()
	defer rx.Unlock()
	if rx.entries[f.key] != f.entry || (s.Exit == "DIRECT") != f.direct || (f.pin.IsValid() && f.pin != f.entry.pin) {
		return
	}
	if f.finishRecheck(s, time.Now()) {
		return
	}
	const limit = 256
	if len(rx.samples) == limit {
		copy(rx.samples, rx.samples[1:])
		rx.samples = rx.samples[:limit-1]
	}
	rx.samples = append(rx.samples, roxiSample{s, f.id, f.key.host, f.key.process, f.family})
}
