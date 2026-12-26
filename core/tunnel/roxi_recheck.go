package tunnel

import (
	"time"

	"github.com/metacubex/mihomo/tunnel/statistic"
)

// All mutations are under rx. No synthetic transfer or timer-driven traffic.
// The next natural connection is the only one that can consume a comparison.
type roxiRecheck struct {
	previousEnd           int64
	previousRate          uint64
	previousBody          bool
	slow, proxy           uint64
	body, pending         bool
	until, retry          time.Time
	lease                 time.Time
	candidate, progress   uint64
	attempts              [3]time.Time
	page, small, relative bool
}

func (r *roxiRecheck) clear() {
	*r = roxiRecheck{retry: r.retry, attempts: r.attempts}
}

func (r *roxiRecheck) arm(now time.Time, bps uint64, body bool) {
	r.reserve(now, bps, body)
}

func (r *roxiRecheck) reserve(now time.Time, value uint64, body bool) bool {
	if now.Before(r.retry) || now.Before(r.attempts[0].Add(10*time.Minute)) {
		return false
	}
	r.clear()
	r.slow, r.body, r.pending, r.until = value, body, true, now.Add(2*time.Minute)
	return true
}

// A cancelled, too small or incompatible response is not evidence. Bound
// all retries including those interrupted by observation-table eviction.
const recheckIdle = 15 * time.Second

func (r *roxiRecheck) inconclusive(now time.Time) {
	if r.proxy != 0 || r.pending || !now.Before(r.until) {
		return
	}
	r.lease = time.Time{}
	r.candidate, r.progress = 0, 0
	r.retry = now.Add(recheckIdle)
	if next := r.attempts[0].Add(10 * time.Minute); r.retry.Before(next) {
		r.retry = next
	}
	r.pending = true
	r.until = now.Add(2 * time.Minute)
}

// A multiplexed connection may outlive a tiny response indefinitely. Do
// not wait for Close. A completed phase survives a keep-alive; otherwise
// the idle interval itself is the backoff. The next use gets a new token.
func (r *roxiRecheck) settleIdle(now time.Time) {
	if r.lease.IsZero() || now.Before(r.lease) || r.proxy != 0 || !now.Before(r.until) {
		return
	}
	if r.candidate != 0 {
		r.proxy = r.candidate
		r.lease = time.Time{}
		return
	}
	r.inconclusive(now.Add(-recheckIdle))
}

func (r *roxiRecheck) use(now time.Time) time.Time {
	r.settleIdle(now)
	if !r.pending || !now.Before(r.until) || now.Before(r.retry) || now.Before(r.attempts[0].Add(10*time.Minute)) {
		return time.Time{}
	}
	r.pending = false
	r.lease = now.Add(recheckIdle)
	r.candidate, r.progress = 0, 0
	// Hold a unique reservation while the proxy stream is live. A valid
	// comparison retains this cooldown. An early close can shorten it.
	r.attempts = [3]time.Time{r.attempts[1], r.attempts[2], now}
	r.retry = now.Add(10 * time.Minute)
	r.until = r.retry
	return r.until
}

func (r *roxiRecheck) value(s statistic.RoxiDelivery) uint64 {
	if r.page {
		if wait, small := pageWait(s); small == r.small {
			return wait
		}
	} else if rate, body := transferRate(s, r.body); body == r.body {
		return rate
	}
	return 0
}

// Called only on real reads, at stage boundaries and a throttled heartbeat.
func (f *roxiFlow) ReportRoxiCheck(s statistic.RoxiDelivery, now time.Time) {
	if f.comparison.IsZero() {
		return
	}
	rx.Lock()
	defer rx.Unlock()
	r := &f.entry.check
	if !f.currentDirectGrant() || r.until != f.comparison || !now.Before(r.until) {
		return
	}
	r.settleIdle(now)
	if r.lease.IsZero() || r.proxy != 0 {
		return
	}
	// Keep-alive frames and meter resets are not useful progress. They
	// must neither monopolize the slot nor discard a completed sample.
	if s.Bytes < r.progress {
		r.progress = 0
	}
	value := r.value(s)
	if s.Bytes-r.progress < 4<<10 && (value == 0 || value == r.candidate) {
		return
	}
	r.progress = s.Bytes
	r.lease = now.Add(recheckIdle)
	r.candidate = value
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
			if !r.relative {
				r.clear()
			}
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
	now := time.Now()
	if f.currentDirectGrant() && r.until == f.comparison && now.Before(r.until) && !r.body && !r.page {
		r.settleIdle(now)
		if r.lease.IsZero() {
			return
		}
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
	if isCheck {
		if r.until == f.comparison && now.Before(r.until) {
			r.settleIdle(now)
			if r.lease.IsZero() {
				return true
			}
			if v := r.value(s); v > 0 {
				r.proxy = v
			}
			r.inconclusive(now)
			f.keepRetry()
		}
		return true
	}
	if !f.direct || f.trial {
		return false
	}
	rate, body := transferRate(s, false)
	if rate == 0 {
		if wait, small := pageWait(s); wait > 0 {
			stage := roxiPage
			if small {
				stage = roxiSmall
			}
			f.observeHealth(stage, wait, s.StartMs, s.EndMs, now)
		}
		return false
	}
	if body || !f.liveWindows {
		stage := roxiDownload
		if body {
			stage = roxiBody
		}
		f.observeHealth(stage, rate, s.StartMs, s.EndMs, now)
	}
	if rate > statistic.RoxiSlowRate {
		// A recovery before the proxy result cancels the old comparison.
		if !r.relative {
			r.clear()
		}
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
