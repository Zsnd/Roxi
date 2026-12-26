package tunnel

import (
	"context"
	"io"
	"net"
	"net/netip"
	"sync/atomic"
	"testing"
	"time"

	N "github.com/metacubex/mihomo/common/net"
	C "github.com/metacubex/mihomo/constant"
)

type warmProxy struct {
	flowProxy
	started  chan *C.Metadata
	finished chan struct{}
}

func (p warmProxy) DialContext(ctx context.Context, m *C.Metadata) (C.Conn, error) {
	p.started <- m
	<-ctx.Done()
	p.finished <- struct{}{}
	return nil, ctx.Err()
}

func TestRoxiSetupBudget(t *testing.T) {
	trial := roxiSetupBudget(true, 0, 0)
	cold := roxiSetupBudget(false, 0, 0)
	if trial >= cold || roxiSetupBudget(false, 1, 0) >= trial || roxiSetupBudget(false, 0, 20*time.Millisecond) >= cold || roxiSetupBudget(false, 0, time.Second) > 1800*time.Millisecond {
		t.Fatal("invalid budgets")
	}
	m, _, g := flowSetup(t, "observe")
	setupFlowDNS(t, m.Host, "8.8.8.8", "9.9.9.9")
	if !ApplyRoxiRemembered(g+1, []RoxiSeed{{Host: m.Host, Process: m.ProcessPath, Family: "unknown", Pin: "8.8.8.8"}}) {
		t.Fatal("restore")
	}
	base := warmProxy{proxies["HY2"].(flowProxy), make(chan *C.Metadata, 5), make(chan struct{}, 5)}
	blocked := blockedFlow{flowProxy{name: "DIRECT", kind: C.Direct}, make(chan struct{}, 3), true}
	proxies["HY2"] = base
	for i, want := range []time.Duration{cold, roxiSetupBudget(false, 1, 0)} {
		f := flowMatch(t, m, "DIRECT")
		if f.budget != want {
			t.Fatal("timeout not adjusted", i, f.budget)
		}
		f.budget = 180 * time.Millisecond
		start := time.Now()
		if f.dialPreferred(context.Background(), blocked, m) != nil || time.Since(start) > time.Second {
			t.Fatal("failed to abandon slow setup")
		}
		f.release()
		select {
		case warm := <-base.started:
			if warm.Host != "" || warm.DstIP.IsValid() || warm.DstPort != 0 || warm.Type != C.INNER {
				t.Fatal("warm-up carried application metadata")
			}
		case <-time.After(time.Second):
			t.Fatal("missing warmup")
		}
		select {
		case <-base.finished:
		case <-time.After(time.Second):
			t.Fatal("warmup leaked")
		}
	}
	if st := RoxiSnapshot().States[0]; st.Mode != "observe" || st.Reason != "dial" {
		t.Fatal(st)
	}
}

func TestRoxiWarmupLimitAndCancel(t *testing.T) {
	ctx, cancel := context.WithCancel(context.Background())
	defer cancel()
	p := warmProxy{flowProxy{name: "HY2", kind: C.Hysteria2}, make(chan *C.Metadata, 4), make(chan struct{}, 4)}
	done := make(chan struct{}, 3)
	for i := 0; i < 3; i++ {
		go func() { roxiWarmNode(ctx, p); done <- struct{}{} }()
	}
	for i := 0; i < 2; i++ {
		select {
		case <-p.started:
		case <-time.After(time.Second):
			t.Fatal("warmup not dispatched")
		}
	}
	select {
	case <-done:
	case <-time.After(time.Second):
		t.Fatal("warmup queued instead of skipping")
	}
	cancel()
	for i := 0; i < 2; i++ {
		select {
		case <-done:
		case <-time.After(time.Second):
			t.Fatal("canceled warmup leaked")
		}
	}
	roxiWarmNode(ctx, p)
	if len(p.started) != 0 || len(roxiWarmSlots) != 0 {
		t.Fatal("unexpected extra warm-up")
	}
}

type failFirstWrite struct {
	roxiPipe
	writes *atomic.Int32
}

func (f failFirstWrite) NeedHandshake() bool { return true }
func (f failFirstWrite) Write(data []byte) (int, error) {
	if len(data) > 0 {
		f.writes.Add(1)
	}
	return 0, io.ErrUnexpectedEOF
}

type lazyFailProxy struct {
	flowProxy
	writes *atomic.Int32
}

func (p lazyFailProxy) DialContext(ctx context.Context, m *C.Metadata) (C.Conn, error) {
	a, b := net.Pipe()
	_ = b.Close()
	return failFirstWrite{roxiPipe{N.NewExtendedConn(a), p.Name()}, p.writes}, nil
}
func TestRoxiNoRetryAfterInitialApplicationWrite(t *testing.T) {
	m, _, g := flowSetup(t, "observe")
	prior := Status()
	OnRunning()
	defer status.Store(prior)
	var writes atomic.Int32
	proxies["HY2"] = lazyFailProxy{proxies["HY2"].(flowProxy), &writes}
	if !ApplyRoxiAutomatic(g+1, nil) {
		t.Fatal("automatic")
	}
	m.DstIP = netip.MustParseAddr("8.8.8.8")
	a, b := net.Pipe()
	defer a.Close()
	_ = a.SetDeadline(time.Now().Add(2 * time.Second))
	done := make(chan struct{})
	go func() { defer close(done); Tunnel.HandleTCPConn(b, m.Clone()) }()
	if _, err := a.Write([]byte("x")); err != nil {
		t.Fatal(err)
	}
	select {
	case <-done:
	case <-time.After(2 * time.Second):
		t.Fatal("relay failed to stop")
	}
	if writes.Load() != 1 {
		t.Fatal("application bytes replayed", writes.Load())
	}
}
