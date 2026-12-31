package tunnel

import (
	"encoding/json"
	"net/netip"
	"os"
	"reflect"
	"strconv"
	"testing"
	"time"

	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

// A snapshot can only contain keys produced by the rule matcher. The host
// arrives separately from the destination port, including for HTTPS.
func TestRoxiLearningDiscoveryKeys(t *testing.T) {
	for _, tc := range []struct {
		host string
		port uint16
		want string
	}{
		{"CDN.EXAMPLE.COM", 443, "cdn.example.com"},
		{"cdn.example.com.", 443, "cdn.example.com"},
		{"CDN.example.com.", 80, "cdn.example.com:80"},
		{"cdn.example.com:443", 443, ""},
		{"例子.com", 443, ""},
		{"xn--fsqu00a.com", 443, "xn--fsqu00a.com"},
	} {
		target, _, ok := roxiTarget(&C.Metadata{NetWork: C.TCP, Host: tc.host, DstPort: tc.port, Process: "app"})
		if ok != (tc.want != "") || target.host != tc.want || ok && (!validRoxiKey(target) || !validLearningHost(target.host)) {
			t.Errorf("unexpected discovery key for %q port %d: %q", tc.host, tc.port, target.host)
		}
	}
}

func learningState() roxiState {
	return roxiState{Host: "cdn.example.com", Process: "org.roxi.player", Mode: "observe", Slot: 11, Pin: "8.8.8.8", Family: "v4", ConnectionID: "a"}
}

// Same recorded reports, wall clock and deliberately conflicting handshake
// hints as crates/roxi-routing/src/tests.rs. Transfer evidence wins both ways.
func TestRoxiLearningLoopbackReplay(t *testing.T) {
	data, err := os.ReadFile("testdata/roxi_loopback.json")
	if err != nil {
		t.Fatal(err)
	}
	var reports []roxiSnapshot
	if err := json.Unmarshal(data, &reports); err != nil || len(reports) != 2 {
		t.Fatal("expected two loopback reports", err)
	}
	now := time.UnixMilli(3000)
	for i, report := range reports {
		l := roxiLab{generation: 1}
		report.States[0].Slot = 1
		baseline := report
		baseline.Samples = baseline.Samples[:3]
		if l.observe(baseline, now) {
			t.Fatal("no trial without probe evidence")
		}
		direct, proxy := RoxiOutcome{"ok", 60}, RoxiOutcome{"ok", 180}
		mode, advice := "observe", "proxy"
		if i == 1 {
			direct, proxy = proxy, direct
			mode, advice = "direct", "direct"
		}
		e := l.entries[0]
		for j := 0; j < 5; j++ {
			e.pairs = append(e.pairs, roxiAttempt{now, RoxiPair{1, direct, proxy}})
		}
		if !l.observe(baseline, now) || e.mode != "trial" || !l.observe(report, now) {
			t.Fatal("expected a trial followed by a decision")
		}
		v := e.view(now)
		if v.Comparison.Stage != "download" || v.Mode != mode || v.Advice != advice {
			t.Fatalf("report %d: %+v", i, v)
		}
	}
}

func TestRoxiLearningTrialAndRetirement(t *testing.T) {
	now := time.UnixMilli(16000)
	l := roxiLab{generation: 1}
	s := learningState()
	r := roxiSnapshot{Generation: 1, States: []roxiState{s}}
	in := RoxiStepInput{Generation: 1, ChangesOnly: true, Views: true}
	out := l.step(in, r, now)
	if out.Probe == nil || out.Probe.ConnectionID != "a" || out.Publish != nil || out.Memory != nil {
		t.Fatal("discovery alone is not evidence")
	}
	in.Result = &RoxiPair{1, RoxiOutcome{"ok", 60}, RoxiOutcome{"ok", 200}}
	out = l.step(in, r, now.Add(time.Second))
	if out.Publish == nil || len(out.Publish.Choices) != 1 {
		t.Fatal("fast pair with a pin should open a trial")
	}
	c := out.Publish.Choices[0]
	if c.TrialID != 1 || c.Mode != "trial" || c.TTLSecs != 600 || c.Slot != 11 || c.Family != "v4" || (*out.Views)[0].Remaining != 3 {
		t.Fatal("unexpected trial", c)
	}
	in.Result = nil
	r.States[0].Mode = "trial"
	r.States[0].TrialID = 1
	r.Samples = assessSeries(8_000_000, 800_000)
	for i := range r.Samples {
		r.Samples[i].Host = s.Host
		r.Samples[i].Process = s.Process
	}
	// Earlier batches, other apps, future records and old traffic do not vote.
	for _, index := range []int{3, 4, 5} {
		bad := r.Samples[index]
		bad.TrialID = 1
		bad.Process = "other"
		r.Samples = append(r.Samples, bad)
		bad.Process = s.Process
		bad.EndMs = now.Add(time.Hour).UnixMilli()
		r.Samples = append(r.Samples, bad)
		bad.EndMs = now.Add(-learningHistory).UnixMilli()
		bad.StartMs = bad.EndMs - 1000
		r.Samples = append(r.Samples, bad)
	}
	out = l.step(in, r, now.Add(2*time.Second))
	if out.Publish != nil || (*out.Views)[0].Comparison.DirectN != 0 {
		t.Fatal("unrelated evidence authorized a route")
	}
	for i := 3; i < 6; i++ {
		r.Samples[i].TrialID = 1
	}
	out = l.step(in, r, now.Add(3*time.Second))
	if out.Publish == nil || out.Publish.Choices[0].Mode != "direct" || out.Publish.Choices[0].TrialID != 2 || out.Publish.Choices[0].TTLSecs != 0 || out.Memory != nil {
		t.Fatal("direct performance win must propose before persisting")
	}
	r.States[0].Mode = "direct"
	r.States[0].TrialID = 2
	r.States[0].SlowMs = 360
	out = l.step(in, r, now.Add(4*time.Second))
	if out.Publish != nil || out.Memory == nil || len(*out.Memory) != 1 || !(*out.Views)[0].Rechecking {
		t.Fatal("confirmed promotion missing during recheck")
	}
	saved := *out.Memory
	r.States[0].CheckMs = 180
	out = l.step(in, r, now.Add(5*time.Second))
	if out.Publish == nil || out.Publish.Choices[0].Mode != "observe" || out.Memory == nil || len(*out.Memory) != 0 || !(*out.Views)[0].Cooling || saved[0].Pin != s.Pin {
		t.Fatal("missing explicit empty checkpoint on proxy win")
	}
	if l.entries[0].cooldown != now.Add(5*time.Second+time.Hour) {
		t.Fatal("proxy win cooldown")
	}
}

func TestRoxiLearningMemory(t *testing.T) {
	now := time.UnixMilli(9000000)
	s := learningState()
	m := RoxiSeed{Host: s.Host, Process: s.Process, Family: s.Family, Pin: s.Pin}
	old := m
	old.ExpiresMs = now.Add(24 * time.Hour).UnixMilli()
	expired := m
	expired.Process = "expired"
	expired.ExpiresMs = now.UnixMilli()
	private := m
	private.Process = "private"
	private.Pin = "127.0.0.1"
	l := roxiLab{generation: 1}
	begin := RoxiStepInput{Generation: 1, Begin: true, Remembered: []RoxiSeed{old, expired, private}}
	out := l.step(begin, roxiSnapshot{}, now)
	if out.Publish == nil || len(out.Publish.Choices) != 0 || !reflect.DeepEqual(out.Publish.Remembered, []RoxiSeed{m}) || out.Probe != nil {
		t.Fatal("invalid lease migration")
	}
	s.Mode = "direct"
	r := roxiSnapshot{Generation: 1, States: []roxiState{s}}
	in := RoxiStepInput{Generation: 1, Views: true, ChangesOnly: true}
	out = l.step(in, r, now)
	if (*out.Views)[0].Mode != "direct" || out.Memory != nil || out.Probe != nil {
		t.Fatal("restore with matching pin")
	}
	r.Revoked = []RoxiWithdrawal{{Host: s.Host, Process: s.Process}}
	r.States = nil
	out = l.step(in, r, now)
	if out.Memory == nil || len(*out.Memory) != 0 {
		t.Fatal("missing withdrawal after eviction")
	}
	s.Mode = "observe"
	s.Slot++
	r.States = []roxiState{s}
	out = l.step(in, r, now.Add(29*time.Second))
	if out.Probe != nil || out.Memory != nil || !(*out.Views)[0].Cooling {
		t.Fatal("cooldown lost on eviction")
	}
	out = l.step(in, r, now.Add(30*time.Second))
	if out.Probe == nil || (*out.Views)[0].Cooling {
		t.Fatal("replayed withdrawal extended cooldown")
	}
}

func TestRoxiLearningPersistOnlyInstalledPins(t *testing.T) {
	for _, stale := range []bool{false, true} {
		for _, compact := range []bool{false, true} {
			m, _, gen := flowSetup(t, "observe")
			gen++
			m.DstIP = netip.MustParseAddr("8.8.8.8")
			if _, err := RoxiStep(RoxiStepInput{Generation: gen, Begin: true}); err != nil || !ApplyRoxiAutomatic(gen, nil) {
				t.Fatal("start", err)
			}
			f := flowMatch(t, m, "HY2")
			f.remember(&statistic.TrackerInfo{Start: time.Now(), Metadata: m.Clone(), Rule: "Match", Chain: C.Chain{"HY2"}})
			f.release()
			next := func(seq uint64, pair *RoxiPair) RoxiStepOutput {
				t.Helper()
				step, err := RoxiStep(RoxiStepInput{Generation: gen, Sequence: seq, Result: pair, ChangesOnly: compact})
				if err != nil {
					t.Fatal(seq, err)
				}
				return step
			}
			job := next(1, nil).Probe
			if job == nil {
				t.Fatal("no probe")
			}
			info, _ := RoxiProbeInfo(gen, job.ConnectionID)
			grant, ok := RoxiGrant(gen, info)
			if !ok || !BindRoxiProbe(gen, info, grant, m.DstIP) {
				t.Fatal("pin")
			}
			trial := next(2, &RoxiPair{gen, RoxiOutcome{"ok", 40}, RoxiOutcome{"ok", 200}})
			if trial.Publish == nil || !ApplyRoxiAutomatic(gen, trial.Publish.Choices) {
				t.Fatal("trial")
			}
			samples := assessSeries(8_000_000, 800_000)
			start := time.Now().UnixMilli() - 16000
			for i := range samples {
				s := &samples[i]
				s.StartMs += start
				s.EndMs += start
				s.Host, s.Process, s.TrialID = m.Host, m.ProcessPath, trial.Publish.Choices[0].TrialID
			}
			rx.Lock()
			rx.samples = samples
			rx.Unlock()
			direct := next(3, nil)
			if direct.Publish == nil || direct.Publish.Choices[0].Mode != "direct" || direct.Memory != nil && len(*direct.Memory) != 0 {
				t.Fatal("proposal must not be a durable permission")
			}
			if stale {
				m.DstIP = netip.MustParseAddr("8.8.4.4")
				flowMatch(t, m, "HY2").release()
			}
			if !ApplyRoxiAutomatic(gen, direct.Publish.Choices) {
				t.Fatal("batch rejected")
			}
			rows := next(4, nil).Memory
			if stale && rows != nil && len(*rows) != 0 || !stale && (rows == nil || len(*rows) != 1 || (*rows)[0].Pin != "8.8.8.8") {
				t.Fatalf("invalid persisted grant (stale=%t, compact=%t)", stale, compact)
			}
		}
	}
}

func TestRoxiLearningPendingGrantAndReplay(t *testing.T) {
	_, _, gen := flowSetup(t, "observe")
	gen++
	rows := make([]RoxiSeed, maxPreferences)
	for i := range rows {
		rows[i] = RoxiSeed{Host: "cdn.example.com", Process: "app" + strconv.Itoa(i), Family: "v4", Pin: "8.8.8.8"}
	}
	if _, err := RoxiStep(RoxiStepInput{Generation: gen, Begin: true, Remembered: rows}); err != nil || !ApplyRoxiRemembered(gen, rows) {
		t.Fatal("initialize", err)
	}
	rx.Lock()
	rx.learning.promotions = []RoxiSeed{{Host: "new.example.com", Process: "app", Family: "v4", Pin: "8.8.4.4"}}
	rx.Unlock()
	req := RoxiStepInput{Generation: gen, Sequence: 1}
	first, err := RoxiStep(req)
	if err != nil || first.Memory == nil || !reflect.DeepEqual(*first.Memory, rows) {
		t.Fatal("unconfirmed preference displaced a previously saved pin", err)
	}
	rx.Lock()
	withdrawRoxi(roxiKey{rows[0].Host, rows[0].Process})
	rx.Unlock()
	retry, err := RoxiStep(req)
	if err != nil || retry.Memory == nil || !reflect.DeepEqual(*retry.Memory, rows[1:]) || !reflect.DeepEqual(*first.Memory, rows) {
		t.Fatal("replay restored a withdrawn pin or mutated the previous reply", err)
	}
}

func TestRoxiLearningEpoch(t *testing.T) {
	_, _, gen := flowSetup(t, "observe")
	gen++
	begin := RoxiStepInput{Generation: gen, Begin: true, Views: true}
	initial, err := RoxiStep(begin)
	if err != nil || initial.Publish == nil || initial.Views == nil || initial.Memory == nil {
		t.Fatal("initialize", err)
	}
	if again, err := RoxiStep(begin); err != nil || !reflect.DeepEqual(initial, again) {
		t.Fatal("lost initialization reply", err)
	}
	req := RoxiStepInput{Generation: gen, Sequence: 1, Views: true}
	if _, err := RoxiStep(req); err != ErrRoxiStepEpoch {
		t.Fatal("unpublished generation")
	}
	if !ApplyRoxiAutomatic(gen, nil) {
		t.Fatal("activate")
	}
	if _, err := RoxiStep(begin); err != ErrRoxiStepEpoch {
		t.Fatal("replayed initialization reset active history")
	}
	out, err := RoxiStep(req)
	if err != nil || out.Views == nil {
		t.Fatal("step", err)
	}
	if again, err := RoxiStep(req); err != nil || again.Views != out.Views {
		t.Fatal("step was executed twice")
	}
	req.Sequence = 3
	if _, err := RoxiStep(req); err != ErrRoxiStepEpoch {
		t.Fatal("skipped sequence")
	}
	req.Sequence = 2
	req.Result = &RoxiPair{gen - 1, RoxiOutcome{"ok", 60}, RoxiOutcome{"ok", 200}}
	if _, err := RoxiStep(req); err != ErrRoxiStepEpoch {
		t.Fatal("stale result")
	}
	req.Result = nil
	if _, err := RoxiStep(req); err != nil {
		t.Fatal("retry", err)
	}
	if !ApplyRoxiChoices(gen+1, nil) {
		t.Fatal("revoke")
	}
	if _, err := RoxiStep(req); err != ErrRoxiStepEpoch || ApplyRoxiAutomatic(gen, nil) {
		t.Fatal("stale reply or publication after revoke")
	}
}

func TestRoxiLearningSchedulingAndFailure(t *testing.T) {
	now := time.UnixMilli(24000)
	l := roxiLab{generation: 1}
	r := roxiSnapshot{Generation: 1}
	for i, host := range []string{"a.example.com", "b.example.com", "c.example.com", "d.example.com"} {
		s := learningState()
		s.Host, s.Slot = host, uint64(i+1)
		r.States = append(r.States, s)
	}
	in := RoxiStepInput{Generation: 1}
	out := l.step(in, r, now)
	for i := 0; i < 3; i++ {
		if out.Probe == nil || out.Probe.Host != r.States[i].Host {
			t.Fatal("scheduling order", i)
		}
		in.Result = &RoxiPair{1, RoxiOutcome{"timeout", 0}, RoxiOutcome{"reset", 0}}
		now = now.Add(time.Second)
		out = l.step(in, r, now)
	}
	if out.Probe != nil || l.blockedUntil != now.Add(2*time.Minute) {
		t.Fatal("three distinct failed targets should pause probes")
	}
	in.Result = nil
	out = l.step(in, r, l.blockedUntil)
	if out.Probe == nil || out.Probe.Host != "d.example.com" {
		t.Fatal("probe did not resume")
	}
	r.States[3].Slot = 99
	in.Result = &RoxiPair{1, RoxiOutcome{"ok", 30}, RoxiOutcome{"ok", 200}}
	out = l.step(in, r, l.blockedUntil.Add(time.Second))
	if out.Publish != nil || out.Probe == nil || out.Probe.slot != 99 {
		t.Fatal("probe inherited across slots")
	}
	in.Result = &RoxiPair{1, RoxiOutcome{"passive", 0}, RoxiOutcome{"passive", 0}}
	out = l.step(in, r, l.blockedUntil.Add(2*time.Second))
	if out.Publish != nil || out.Probe != nil {
		t.Fatal("passive route without evidence")
	}
	r.States[3].ActiveData = true
	in.Result = nil
	out = l.step(in, r, l.blockedUntil.Add(3*time.Second))
	if out.Publish == nil || out.Publish.Choices[0].Mode != "trial" {
		t.Fatal("passive route with active data")
	}
}

func TestRoxiLearningTargetsAndBackoff(t *testing.T) {
	for _, host := range []string{"bad.0x", "bad.0x10:80", "xn--a.example.com", "xn--abc.com"} {
		if validLearningHost(host) {
			t.Error("invalid IDN or numeric ending", host)
		}
	}
	for _, host := range []string{"redirector.xn--ngstr-lra8j.com", "a.example.com", "8.8.8.8", "[2606:4700:4700::1111]:80"} {
		if !validLearningHost(host) {
			t.Error("valid key", host)
		}
	}
	for _, tc := range []struct {
		cause       roxiCause
		base, limit time.Duration
	}{
		{inconclusive, 30, 300}, {addressChanged, 30, 300}, {dnsFailure, 60, 300}, {dialFailure, 300, 14400}, {proxyFaster, 3600, 14400},
	} {
		var l roxiLab
		k := roxiKey{"a.example.com", "app"}
		now := time.UnixMilli(9000000)
		for i := 0; i < 9; i++ {
			delay := tc.base << i
			if delay > tc.limit {
				delay = tc.limit
			}
			end := l.backoff(k, tc.cause, now)
			if end != now.Add(delay*time.Second) || l.backoff(k, tc.cause, now.Add(time.Second)) != end {
				t.Fatal(tc, i)
			}
			now = end
		}
		now = now.Add(learningHistory)
		if l.backoff(k, tc.cause, now) != now.Add(tc.base*time.Second) {
			t.Fatal("expired strike history")
		}
	}
}
