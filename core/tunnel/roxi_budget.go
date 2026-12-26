package tunnel

import (
	"context"
	"errors"
	"time"

	C "github.com/metacubex/mihomo/constant"
)

// A failed first write may already have delivered application bytes. This is
// distinct from a failed dial, including a warm-up, which is safe to retry.
var errRoxiFirstWrite = errors.New("Roxi initial application write failed")

// One deadline for both address validation and direct setup. History is
// scoped to the active address and never inherited across a new pin.
func roxiSetupBudget(trial bool, failures int, recent time.Duration) time.Duration {
	if failures > 0 {
		return 500 * time.Millisecond
	}
	if trial {
		return 900 * time.Millisecond
	}
	if recent <= 0 {
		return 1200 * time.Millisecond
	}
	d := 4*recent + 200*time.Millisecond
	if d < 450*time.Millisecond {
		return 450 * time.Millisecond
	}
	if d > 1800*time.Millisecond {
		return 1800 * time.Millisecond
	}
	return d
}

func (f *roxiFlow) noteSetup(d time.Duration) {
	rx.Lock()
	defer rx.Unlock()
	e := f.entry
	if rx.entries[f.key] != e || e.id != f.id || e.pin != f.pin || f.grant.Err() != nil {
		return
	}
	if e.setup <= 0 {
		e.setup = d
	} else {
		e.setup = (3*e.setup + d) / 4
	}
}

// Pinned HY2 opens a stream without sending an address until its first Write.
// Use the same target-free, write-free operation as the node handshake. Its
// completion is never treated as a successful connection to the destination.
var roxiWarmSlots = make(chan struct{}, 2)

func roxiWarmNode(ctx context.Context, p C.Proxy) {
	if ctx.Err() != nil || p.Name() != "HY2" || p.Type() != C.Hysteria2 {
		return
	}
	select {
	case roxiWarmSlots <- struct{}{}:
	default:
		return
	}
	defer func() { <-roxiWarmSlots }()
	if ctx.Err() != nil {
		return
	}
	c, _ := p.DialContext(ctx, &C.Metadata{NetWork: C.TCP, Type: C.INNER})
	if c != nil {
		_ = c.Close()
	}
}

func (f *roxiFlow) dialPreferred(ctx context.Context, p C.Proxy, m *C.Metadata) C.Conn {
	if f.budget > 0 && !f.overlap {
		warm, cancel := context.WithTimeout(f.grant, f.budget)
		defer cancel()
		stop := context.AfterFunc(ctx, cancel)
		defer stop()
		wait := f.budget / 3
		if wait > 450*time.Millisecond {
			wait = 450 * time.Millisecond
		}
		timer := time.AfterFunc(wait, func() { roxiWarmNode(warm, f.original) })
		defer timer.Stop()
	}
	return f.dialOnce(ctx, p, m)
}
