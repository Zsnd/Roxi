package tunnel

import (
	"time"

	"github.com/metacubex/mihomo/tunnel/statistic"
)

// All mutations are under rx. No synthetic transfer or timer-driven traffic.
// The next natural connection is the only one that can consume a comparison.
type roxiRecheck struct {
	previousEnd   int64
	previousRate  uint64
	previousBody  bool
	slow, proxy   uint64
	body, pending bool
	until, retry  time.Time
}

func (r *roxiRecheck) arm(now time.Time, bps uint64, body bool) {
	if now.Before(r.retry) {
		return
	}
	*r = roxiRecheck{slow: bps, body: body, pending: true, until: now.Add(2 * time.Minute)}
}

func (r *roxiRecheck) use(now time.Time) time.Time {
	if !r.pending || !now.Before(r.until) {
		return time.Time{}
	}
	r.pending = false
	// Taking an opportunity starts the cooldown. A download that keeps
	// making slow progress can renew an unused opportunity without I/O.
	r.retry = now.Add(10 * time.Minute)
	r.until = r.retry
	return r.until
}

// A real download can be hours long. Two consecutive low-rate windows
// can request a comparison, but never count as two completed samples.
func (f *roxiFlow) ReportRoxiProgress(rate uint64) {
	if !f.direct || f.trial || f.entry.slot == 0 {
		return
	}
	rx.Lock()
	defer rx.Unlock()
	if f.currentDirectGrant() {
		r := &f.entry.check
		if rate > statistic.RoxiSlowRate {
			*r = roxiRecheck{retry: r.retry}
		} else if rate > 0 && f.entry.open == 1 {
			// Multiple concurrent streams can share one bottleneck. A
			// single stream's share is not a baseline for the entire exit.
			r.arm(time.Now(), rate, false)
		}
	}
}

// Compare two real 4 MiB windows without waiting for a long-lived HY2
// connection to close. The callback never initiates any network traffic.
func (f *roxiFlow) ReportRoxiProxyRate(rate uint64) {
	if f.comparison.IsZero() {
		return
	}
	rx.Lock()
	defer rx.Unlock()
	r := &f.entry.check
	if f.currentDirectGrant() && r.until == f.comparison && time.Now().Before(r.until) && !r.body {
		r.proxy = rate
	}
}

func (f *roxiFlow) currentDirectGrant() bool {
	e := f.entry
	return rx.entries[f.key] == e && e.mode == "direct" && e.until.IsZero() && f.id == e.id && f.pin == e.pin && f.grant.Err() == nil
}

// Separate steady throughput from the time between 64 KiB and 512 KiB.
// Never compare a short response or an application pause with a large file.
func transferRate(s statistic.RoxiDelivery, bodyOnly bool) (uint64, bool) {
	if s.Stalled || s.EndMs <= s.StartMs {
		return 0, false
	}
	if !bodyOnly && s.BPS > 0 && s.Bytes >= 4<<20 {
		return s.BPS, false
	}
	if s.Bytes >= 512<<10 && s.T64Ms > 0 && s.T512Ms > s.T64Ms {
		return (448 << 10) * 1000 / (s.T512Ms - s.T64Ms), true
	}
	return 0, false
}

// Called once per completed stream. Confirmed decisions and trial
// evidence stay separate. Return true for the dedicated HY2 comparison.
func (f *roxiFlow) finishRecheck(s statistic.RoxiDelivery, now time.Time) bool {
	isCheck := !f.comparison.IsZero()
	if f.entry.slot == 0 || !f.currentDirectGrant() {
		return isCheck
	}
	r := &f.entry.check
	rate, body := transferRate(s, isCheck && r.body)
	if isCheck {
		if r.until == f.comparison && now.Before(r.until) && r.body == body && rate > 0 {
			r.proxy = rate
		}
		return true
	}
	if !f.direct || f.trial || rate == 0 {
		return false
	}
	if rate > statistic.RoxiSlowRate {
		// A recovery before the proxy result cancels the old comparison.
		*r = roxiRecheck{retry: r.retry}
		return false
	}
	if !now.Before(r.retry) && s.EndMs > r.previousEnd {
		if r.previousRate != 0 && s.StartMs >= r.previousEnd && s.StartMs-r.previousEnd <= 600000 && body == r.previousBody {
			if r.previousRate > rate {
				rate = r.previousRate
			}
			r.arm(now, rate, body)
		} else {
			r.previousEnd, r.previousRate, r.previousBody = s.EndMs, rate, body
		}
	}
	return false
}
