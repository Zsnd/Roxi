package statistic

import (
	"sort"
	"sync"
	"time"
)

// RoxiDelivery contains timing and size counters, never application bytes.
// Only explicitly observed streams have a sink. An idle keep-alive after the
// last byte must not make an otherwise healthy transfer appear slow.
type RoxiDelivery struct {
	ID      string `json:"id"`
	Exit    string `json:"exit"`
	StartMs int64  `json:"startMs"`
	EndMs   int64  `json:"endMs"`
	T4Ms    uint64 `json:"t4Ms"`
	T64Ms   uint64 `json:"t64Ms"`
	T512Ms  uint64 `json:"t512Ms"`
	BPS     uint64 `json:"bps"`
	Bytes   uint64 `json:"bytes"`
	Stalled bool   `json:"stalled"`
}

type deliverySink interface{ ReportRoxi(RoxiDelivery) }

const RoxiSlowRate = 256 << 10 // bytes per second

type progressSink interface{ ReportRoxiProgress(uint64) }
type proxyRateSink interface{ ReportRoxiProxyRate(uint64) }
type directRateSink interface{ ReportRoxiDirectRate(uint64) }
type checkSink interface{ ReportRoxiCheck(RoxiDelivery, time.Time) }

type deliveryMeter struct {
	mu                       sync.Mutex
	progressStart            time.Time
	progressBytes, lastSlow  uint64
	progressReported         bool
	setup                    time.Duration
	resumed                  bool
	sink                     deliverySink
	result                   RoxiDelivery
	start, last, windowStart time.Time
	windowBytes              uint64
	lastCheck                time.Time
	rates                    []uint64
	pos                      int
}

func newDelivery(sink deliverySink, id, exit string, start time.Time, alreadyRead int64) *deliveryMeter {
	var setup time.Duration
	if clock, ok := sink.(interface{ RoxiStarted() time.Time }); ok {
		if accepted := clock.RoxiStarted(); !accepted.IsZero() && accepted.Before(start) {
			setup = start.Sub(accepted)
		}
	}
	return &deliveryMeter{
		setup: setup, sink: sink, start: start, last: start,
		result: RoxiDelivery{ID: id, Exit: exit, StartMs: start.UnixMilli(), EndMs: start.UnixMilli(), Bytes: uint64(alreadyRead), Stalled: alreadyRead != 0},
	}
}

func (d *deliveryMeter) read(n int64, now time.Time) {
	if n <= 0 {
		return
	}
	d.mu.Lock()
	defer d.mu.Unlock()
	if d.sink == nil {
		return
	}
	s := &d.result
	if s.Exit == "HY2" {
		// Update a live comparison at most once per second except when
		// crossing a measurement boundary. The sink never sees data bytes.
		defer d.checkProgress(now, s.T4Ms, s.T64Ms, s.T512Ms, len(d.rates))
	}
	// An idle keep-alive is not slow throughput. Discard the incomplete
	// interval, then require a fresh full window before contributing again.
	// No new stream or synthetic page timings are created by a resume.
	if now.Before(d.last) || now.Sub(d.last) > 5*time.Second {
		*s = RoxiDelivery{ID: s.ID, Exit: s.Exit, StartMs: now.UnixMilli(), EndMs: now.UnixMilli(), Stalled: true}
		d.resumed = true
		d.last, d.start = now, now
		if !d.progressStart.IsZero() || n >= 512<<10 {
			d.progressStart, d.windowStart = now, now
		}
		d.progressBytes, d.lastSlow, d.windowBytes = 0, 0, 0
		d.rates, d.pos = nil, 0
		d.progressReported = false
		return
	}
	s.Bytes += uint64(n)
	d.last = now
	elapsed := now.Sub(d.start)
	s.EndMs = s.StartMs + elapsed.Milliseconds()
	if s.EndMs == s.StartMs {
		s.EndMs++
	}
	if s.Stalled && !d.resumed {
		return
	}
	ms := uint64((elapsed + d.setup).Milliseconds())
	if ms == 0 {
		ms = 1
	}
	if !d.resumed && s.T4Ms == 0 && s.Bytes >= 4<<10 {
		s.T4Ms = ms
	}
	if !d.resumed && s.T64Ms == 0 && s.Bytes >= 64<<10 {
		s.T64Ms = ms
	}
	if d.progressStart.IsZero() {
		if s.Bytes >= 512<<10 {
			if !d.resumed {
				s.T512Ms = ms
			}
			d.windowStart = now
			d.progressStart = now
		}
		return
	}
	if s.Exit == "DIRECT" {
		d.progressBytes += uint64(n)
		if dt := now.Sub(d.progressStart); dt >= 6*time.Second {
			rate := uint64(float64(d.progressBytes) / dt.Seconds())
			if d.progressBytes < 64<<10 || rate > RoxiSlowRate {
				if d.progressReported && rate > RoxiSlowRate {
					if sink, ok := d.sink.(progressSink); ok {
						sink.ReportRoxiProgress(rate)
					}
					d.progressReported = false
				}
				d.lastSlow = 0
			} else if d.lastSlow != 0 {
				if sink, ok := d.sink.(progressSink); ok {
					if d.lastSlow > rate {
						rate = d.lastSlow
					}
					sink.ReportRoxiProgress(rate)
				}
				d.progressReported = true
				d.lastSlow = 0
			} else {
				d.lastSlow = rate
			}
			d.progressStart, d.progressBytes = now, 0
		}
	}
	d.windowBytes += uint64(n)
	if delta := now.Sub(d.windowStart); d.windowBytes >= 4<<20 && delta >= time.Millisecond {
		rate := uint64(float64(d.windowBytes) / delta.Seconds())
		s.Stalled = false
		if s.Exit == "DIRECT" {
			if sink, ok := d.sink.(directRateSink); ok {
				sink.ReportRoxiDirectRate(rate)
			}
		}
		if s.Exit == "HY2" && len(d.rates) == 1 {
			if sink, ok := d.sink.(proxyRateSink); ok {
				lower := d.rates[0]
				if rate < lower {
					lower = rate
				}
				sink.ReportRoxiProxyRate(lower)
			}
		}
		// A bounded window prevents large downloads from growing this slice.
		const capacity = 31
		if len(d.rates) < capacity {
			d.rates = append(d.rates, rate)
		} else {
			d.rates[d.pos] = rate
			d.pos = (d.pos + 1) % capacity
		}
		d.windowBytes = 0
		d.windowStart = now
	}
}

func (d *deliveryMeter) checkProgress(now time.Time, t4, t64, t512 uint64, windows int) {
	s := d.result
	if now.Sub(d.lastCheck) < time.Second && t4 == s.T4Ms && t64 == s.T64Ms && t512 == s.T512Ms && (windows == 0) == (len(d.rates) == 0) {
		return
	}
	d.lastCheck = now
	if sink, ok := d.sink.(checkSink); ok {
		if len(d.rates) == 1 {
			s.BPS = d.rates[0]
		}
		sink.ReportRoxiCheck(s, now)
	}
}

func (d *deliveryMeter) close() {
	d.mu.Lock()
	sink := d.sink
	d.sink = nil
	d.mu.Unlock()
	if sink == nil {
		return
	}
	s := d.result
	if n := len(d.rates); n > 0 && !s.Stalled {
		sort.Slice(d.rates, func(i, j int) bool { return d.rates[i] < d.rates[j] })
		s.BPS = d.rates[(n-1)/2] + (d.rates[n/2]-d.rates[(n-1)/2])/2
	}
	sink.ReportRoxi(s)
}
