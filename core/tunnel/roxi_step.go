package tunnel

import (
	"errors"
	"slices"
	"sync"
	"time"
)

// Both platforms supply only consent, the previous probe result and the
// persisted seeds. No client-supplied traffic sample can authorize a route.
type RoxiStepInput struct {
	Generation  uint64     `json:"generation"`
	Sequence    uint64     `json:"sequence"`
	Begin       bool       `json:"begin"`
	Remembered  []RoxiSeed `json:"remembered"`
	Result      *RoxiPair  `json:"result"`
	Failed      bool       `json:"failed"`
	Views       bool       `json:"views"`
	ChangesOnly bool       `json:"changesOnly"`
}

type roxiProposal struct {
	Generation uint64       `json:"generation"`
	Automatic  bool         `json:"automatic"`
	Choices    []RoxiChoice `json:"choices"`
	Remembered []RoxiSeed   `json:"remembered"`
}

type roxiJob struct {
	Generation   uint64 `json:"generation"`
	ConnectionID string `json:"connectionId"`
	Host         string `json:"host"`
	key          roxiKey
	slot, issue  uint64
}

type roxiView struct {
	Target     RoxiWithdrawal `json:"target"`
	Mode       string         `json:"mode"`
	Remaining  int            `json:"remaining"`
	Tested     int            `json:"tested"`
	DirectOK   int            `json:"directOk"`
	ProxyOK    int            `json:"proxyOk"`
	DirectMs   uint64         `json:"directMs"`
	ProxyMs    uint64         `json:"proxyMs"`
	Hint       string         `json:"hint"`
	Comparison roxiComparison `json:"comparison"`
	Advice     string         `json:"advice"`
	Cooling    bool           `json:"cooling"`
	Rechecking bool           `json:"rechecking"`
}

type RoxiStepOutput struct {
	Generation uint64        `json:"generation"`
	Views      *[]roxiView   `json:"views,omitempty"`
	Memory     *[]RoxiSeed   `json:"memory,omitempty"`
	Publish    *roxiProposal `json:"publish,omitempty"`
	Probe      *roxiJob      `json:"probe,omitempty"`
}

func (e *roxiLearner) view(now time.Time) roxiView {
	var pairs []RoxiPair
	var direct, proxy []uint64
	for _, p := range e.pairs {
		if now.Sub(p.at) >= learningHistory {
			continue
		}
		pairs = append(pairs, p.pair)
		if p.pair.Direct.Status == "ok" {
			direct = append(direct, uint64(p.pair.Direct.ElapsedMs))
		}
		if p.pair.HY2.Status == "ok" {
			proxy = append(proxy, uint64(p.pair.HY2.ElapsedMs))
		}
	}
	cooling := now.Before(e.cooldown)
	advice := "hold"
	if e.mode != "trial" && (!cooling && e.ready(now) || cooling && e.comparison.Advice == "proxy") {
		advice = e.comparison.Advice
	}
	return roxiView{Target: RoxiWithdrawal{e.key.host, e.key.process}, Mode: e.mode, Remaining: e.remaining,
		Tested: len(pairs), DirectOK: len(direct), ProxyOK: len(proxy), DirectMs: roxiMedian(direct), ProxyMs: roxiMedian(proxy),
		Hint: roxiHint(pairs), Comparison: e.comparison, Advice: advice, Cooling: cooling, Rechecking: e.rechecking}
}

func (lab *roxiLab) schedule(now time.Time) *roxiJob {
	if lab.pending != nil || now.Before(lab.nextProbe) || now.Before(lab.blockedUntil) {
		return nil
	}
	var best *roxiLearner
	var oldest time.Time
	for _, e := range lab.entries {
		if e.mode != "observe" || e.passive || len(e.pairs) >= 5 || e.connection == "" || e.connection == e.lastID ||
			now.Before(e.cooldown) || !e.last.IsZero() && now.Sub(e.last) < 30*time.Second {
			continue
		}
		at := e.last
		if at.IsZero() {
			at = e.first
		}
		// Age both queues together. Prefer first probes on exact ties, then
		// keep the stable snapshot order (host and process).
		if best == nil || at.Before(oldest) || at.Equal(oldest) && e.last.IsZero() && !best.last.IsZero() {
			best, oldest = e, at
		}
	}
	if best == nil {
		return nil
	}
	best.last, best.lastID = now, best.connection
	lab.nextProbe = now.Add(time.Second)
	lab.pending = &roxiJob{Generation: lab.generation, ConnectionID: best.connection, Host: best.key.host, key: best.key, slot: best.slot, issue: best.issue}
	return lab.pending
}

func (lab *roxiLab) finish(pair RoxiPair, now time.Time) {
	job := lab.pending
	if job == nil || job.Generation != lab.generation || pair.Generation != job.Generation {
		return
	}
	lab.pending = nil
	for _, e := range lab.entries {
		if e.slot != job.slot || e.key != job.key || e.issue != job.issue || e.mode != "observe" || e.lastID != job.ConnectionID {
			continue
		}
		d, p := pair.Direct.Status, pair.HY2.Status
		switch {
		case d == "passive" && p == "passive":
			e.passive, e.invalid = true, time.Time{}
		case d == "changed" || p == "changed":
			e.pairs, e.invalid, e.comparison = nil, time.Time{}, roxiComparison{}
		case d == "unknown" || p == "unknown" || d != "ok" && p != "ok":
			e.invalid, e.pairs = now, nil
			failed := make(map[string]bool)
			for _, other := range lab.entries {
				if !other.invalid.IsZero() && now.Sub(other.invalid) < time.Minute {
					failed[other.key.host] = true
				}
			}
			if len(failed) >= 3 {
				lab.blockedUntil = now.Add(2 * time.Minute)
				for _, other := range lab.entries {
					other.pairs = nil
				}
			}
		default:
			e.invalid = time.Time{}
			e.pairs = append(e.pairs, roxiAttempt{now, pair})
			if len(e.pairs) > 5 {
				e.pairs = e.pairs[1:]
			}
		}
		return
	}
}

func (lab *roxiLab) output(in RoxiStepInput, now time.Time, publish, memory bool) RoxiStepOutput {
	out := RoxiStepOutput{Generation: lab.generation}
	if in.Views {
		views := make([]roxiView, 0, len(lab.entries))
		for _, e := range lab.entries {
			views = append(views, e.view(now))
		}
		out.Views = &views
	}
	if memory || !in.ChangesOnly {
		rows := append([]RoxiSeed{}, lab.memory...)
		lab.checkpoint = rows
		out.Memory = &rows
	}
	if publish {
		p := &roxiProposal{Generation: lab.generation, Automatic: true, Choices: []RoxiChoice{}, Remembered: []RoxiSeed{}}
		if in.Begin {
			p.Remembered = *out.Memory
		}
		for _, e := range lab.entries {
			if e.issue == 0 {
				continue
			}
			c := RoxiChoice{Host: e.key.host, Process: e.key.process, Slot: e.slot, Mode: e.mode, Family: e.family, TrialID: e.issue}
			if e.mode == "trial" {
				c.TTLSecs = 600
			}
			p.Choices = append(p.Choices, c)
		}
		out.Publish = p
	}
	return out
}

func (lab *roxiLab) step(in RoxiStepInput, report roxiSnapshot, now time.Time) RoxiStepOutput {
	if in.Begin {
		for i := len(in.Remembered) - 1; i >= 0; i-- {
			lab.save(in.Remembered[i], now)
		}
		return lab.output(in, now, true, true)
	}
	if in.Failed {
		lab.pending = nil
	} else if in.Result != nil {
		lab.finish(*in.Result, now)
	}
	// The controller has checked these against the matcher's installed
	// preferences. A rejected candidate must not displace a confirmed row.
	for _, row := range lab.promotions {
		lab.save(row, now)
	}
	lab.promotions = lab.promotions[:0]
	changed := lab.observe(report, now)
	out := lab.output(in, now, changed, in.ChangesOnly && !slices.Equal(lab.checkpoint, lab.memory))
	out.Probe = lab.schedule(now)
	return out
}

var (
	ErrRoxiStepInput = errors.New("invalid adaptive step")
	ErrRoxiStepEpoch = errors.New("inactive adaptive step")
	roxiStepMu       sync.Mutex
)

func validRoxiOutcome(o RoxiOutcome) bool {
	switch o.Status {
	case "ok", "timeout", "reset", "changed", "passive", "unknown":
		return true
	default:
		return false
	}
}

// Called under rx. A batch can succeed while a single stale pin is skipped.
func installedRoxiRows(rows []RoxiSeed) []RoxiSeed {
	return slices.DeleteFunc(rows, func(row RoxiSeed) bool {
		s, ok := rx.seeds[roxiKey{row.Host, row.Process}]
		return !ok || s.RoxiSeed != row
	})
}

// RoxiStep serializes only controllers. The matcher need not wait for
// comparison or JSON encoding. A revoke detaches the entire lab under rx;
// any stale proposal is rejected separately at publication.
func RoxiStep(in RoxiStepInput) (RoxiStepOutput, error) {
	var empty RoxiStepOutput
	if in.Generation == 0 || in.Begin && (in.Result != nil || in.Failed || in.Sequence != 0) ||
		!in.Begin && len(in.Remembered) > 0 || in.Result != nil && (in.Failed || !validRoxiOutcome(in.Result.Direct) || !validRoxiOutcome(in.Result.HY2)) {
		return empty, ErrRoxiStepInput
	}
	roxiStepMu.Lock()
	defer roxiStepMu.Unlock()
	rx.Lock()
	lab := rx.learning
	if in.Begin {
		// A lost begin reply can be retried up to (but never after)
		// the first publication. There are no observations to discard yet.
		if in.Generation <= rx.generation || lab != nil && lab.generation > in.Generation {
			rx.Unlock()
			return empty, ErrRoxiStepEpoch
		}
		lab = &roxiLab{generation: in.Generation}
		rx.learning = lab
		rx.Unlock()
		return lab.step(in, roxiSnapshot{}, time.Now()), nil
	}
	active := lab != nil && rx.automatic && !rx.sealed && lab.generation == in.Generation && rx.generation == in.Generation
	if !active || in.Result != nil && in.Result.Generation != in.Generation {
		rx.Unlock()
		return empty, ErrRoxiStepEpoch
	}
	// A controller call may succeed before its reply is lost. Replaying that
	// request must return the same publication and probe without a second step.
	if in.Sequence != 0 && in.Sequence == lab.sequence {
		// Reuse the original actions but never replay a withdrawn grant.
		// Copy before filtering: the first reply may still be encoding.
		rows := installedRoxiRows(append([]RoxiSeed{}, lab.checkpoint...))
		rx.Unlock()
		if len(rows) != len(lab.checkpoint) {
			lab.checkpoint, lab.reply.Memory = rows, &rows
		}
		return lab.reply, nil
	}
	if in.Sequence != 0 && in.Sequence != lab.sequence+1 || in.Sequence == 0 && lab.sequence != 0 {
		rx.Unlock()
		return empty, ErrRoxiStepEpoch
	}
	lab.promotions = installedRoxiRows(lab.promotions)
	rx.Unlock()
	report := RoxiSnapshot()
	if report.Generation != in.Generation {
		return empty, ErrRoxiStepEpoch
	}
	previous := lab.checkpoint
	out := lab.step(in, report, time.Now())
	if out.Memory != nil {
		// A concurrent withdrawal may have raced observation. Only filter
		// the response copy, leaving the lab to process the withdrawal.
		rx.Lock()
		if rx.learning != lab || rx.generation != in.Generation || rx.sealed {
			rx.Unlock()
			return empty, ErrRoxiStepEpoch
		}
		rows := installedRoxiRows(*out.Memory)
		rx.Unlock()
		*out.Memory, lab.checkpoint = rows, rows
		if in.ChangesOnly && slices.Equal(previous, rows) {
			out.Memory = nil
		}
	}
	if in.Sequence != 0 {
		lab.sequence, lab.reply = in.Sequence, out
	}
	return out, nil
}
