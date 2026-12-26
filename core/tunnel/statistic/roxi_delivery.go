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

type deliveryMeter struct {
	mu                       sync.Mutex
	progressStart            time.Time
	progressBytes, lastSlow  uint64
	progressReported         bool
	sink                     deliverySink
	result                   RoxiDelivery
	start, last, windowStart time.Time
	windowBytes              uint64
	rates                    []uint64
	pos                      int
}

func newDelivery(sink deliverySink, id, exit string, start time.Time, alreadyRead int64) *deliveryMeter {
	return &deliveryMeter{
		sink: sink, start: start, last: start,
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
	s.Bytes += uint64(n)
	// An application pause, cancelled transfer or a suspended computer is
	// inconclusive. Never manufacture a zero throughput measurement.
	if now.Before(d.last) || now.Sub(d.last) > 5*time.Second {
		s.Stalled = true
	}
	d.last = now
	elapsed := now.Sub(d.start)
	s.EndMs = s.StartMs + elapsed.Milliseconds()
	if s.EndMs == s.StartMs {
		s.EndMs++
	}
	if s.Stalled {
		return
	}
	ms := uint64(elapsed.Milliseconds())
	if ms == 0 {
		ms = 1
	}
	if s.T4Ms == 0 && s.Bytes >= 4<<10 {
		s.T4Ms = ms
	}
	if s.T64Ms == 0 && s.Bytes >= 64<<10 {
		s.T64Ms = ms
	}
	if s.T512Ms == 0 {
		if s.Bytes >= 512<<10 {
			s.T512Ms = ms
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
