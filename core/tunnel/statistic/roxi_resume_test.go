package statistic

import (
	"testing"
	"time"
)

type timedRule struct {
	progressRule
	began time.Time
}

func (r *timedRule) RoxiStarted() time.Time { return r.began }

func TestRoxiSetupIncludedOnlyInWait(t *testing.T) {
	start := time.Now()
	spend := func(exit string, pre, read time.Duration) RoxiDelivery {
		r := &timedRule{began: start.Add(-pre)}
		d := newDelivery(r, "sample", exit, start, 0)
		d.read(4<<10, start.Add(read))
		d.read(60<<10, start.Add(read+time.Second))
		d.read(448<<10, start.Add(read+2*time.Second))
		d.read(4<<20, start.Add(read+3*time.Second))
		d.close()
		return r.received[0]
	}
	d := spend("DIRECT", 900*time.Millisecond, 50*time.Millisecond)
	p := spend("HY2", 50*time.Millisecond, 250*time.Millisecond)
	if d.T4Ms != 950 || p.T4Ms != 300 || d.T64Ms != 1950 || p.T512Ms != 2300 || d.BPS != 4<<20 || p.BPS != 4<<20 {
		t.Fatalf("direct=%+v proxy=%+v", d, p)
	}
	if s := spend("HY2", 7*time.Second, 50*time.Millisecond); s.Stalled || s.T4Ms != 7050 {
		t.Fatal("long setup was treated as a pause", s)
	}
}

func TestRoxiResumeDelivery(t *testing.T) {
	r := new(progressRule)
	start := time.Now()
	d := newDelivery(r, "resumed", "DIRECT", start, 0)
	d.read(512<<10, start.Add(time.Second))
	d.read(3<<20, start.Add(2*time.Second))
	d.read(1<<20, start.Add(8*time.Second))
	for i := 1; i <= 120; i++ {
		d.read(100<<10, start.Add(time.Duration(i+8)*time.Second))
	}
	if len(r.signals) != 10 {
		t.Fatal("expected 10 independent slow-window pairs", r.signals)
	}
	d.close()
	d.close()
	if len(r.received) != 1 {
		t.Fatal("wrong sample count")
	}
	s := r.received[0]
	if s.Stalled || s.BPS != 100<<10 || s.T4Ms != 0 || s.T512Ms != 0 {
		t.Fatal("bad resumed transfer", s)
	}
}

func TestRoxiKeepAliveDoesNotTriggerDownload(t *testing.T) {
	r := new(progressRule)
	start := time.Now()
	d := newDelivery(r, "keep-alive", "DIRECT", start, 0)
	d.read(4096, start)
	for i := 0; i <= 12; i++ {
		d.read(12<<10, start.Add(time.Duration(i+8)*time.Second))
	}
	d.close()
	if len(r.signals) != 0 || !r.received[0].Stalled {
		t.Fatal("small resumed response fabricated a download")
	}
}
