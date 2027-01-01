package outbound

import (
	"context"
	"errors"
	"net"
	"sync/atomic"
	"testing"
	"time"

	"github.com/metacubex/quic-go"
	qtls "github.com/metacubex/sing-quic"
	"github.com/metacubex/sing-quic/hysteria2"
	"github.com/metacubex/tls"
)

// Use a stalled dialer so no socket, DNS lookup or credential is involved.
func TestRoxiHY2CheckCancellation(t *testing.T) {
	ctx, cancel := context.WithTimeout(context.Background(), 3*time.Second)
	defer cancel()
	entered := make(chan struct{})
	var attempts atomic.Int32
	pool, err := newRoxiHY2Pool(hysteria2.ClientOptions{
		Context: ctx, TLSConfig: &tls.Config{}, QUICConfig: &quic.Config{},
		QuicDialer: qtls.QuicDialerFunc(func(ctx context.Context, _ string, _ qtls.PacketDialer, _ *tls.Config, _ *quic.Config, _ bool) (net.PacketConn, *quic.Conn, error) {
			if attempts.Add(1) == 1 {
				close(entered)
				<-ctx.Done()
			}
			return nil, nil, net.ErrClosed
		}),
	})
	if err != nil {
		t.Fatal(err)
	}
	original := pool.active
	enabled := func() bool { return true }
	result := make(chan error, 1)
	go func() {
		_, err := pool.health(ctx, 1, enabled)
		result <- err
	}()
	select {
	case <-entered:
	case <-ctx.Done():
		t.Fatal("check did not start")
	}

	// An overlapping request joins the original check. Cancelling the
	// waiter shouldn't cancel the owner or start another authentication.
	wait, stop := context.WithTimeout(ctx, 20*time.Millisecond)
	defer stop()
	if _, err := pool.health(wait, 1, enabled); !errors.Is(err, context.DeadlineExceeded) || attempts.Load() != 1 {
		t.Fatalf("overlapping probe: %v, attempts %d", err, attempts.Load())
	}
	if err := pool.CloseWithError(net.ErrClosed); err != nil {
		t.Fatal(err)
	}
	select {
	case err := <-result:
		if !errors.Is(err, context.Canceled) {
			t.Fatalf("stale result: %v", err)
		}
	case <-ctx.Done():
		t.Fatal("reset did not interrupt independent authentication")
	}
	if _, err := pool.health(ctx, 2, func() bool { return false }); !errors.Is(err, context.Canceled) {
		t.Fatal("obsolete adapter reported a result")
	}
	if _, err := pool.health(ctx, 1, enabled); !errors.Is(err, context.Canceled) || attempts.Load() != 2 {
		t.Fatal("accepted a delayed check from the previous network")
	}
	state, err := pool.health(ctx, 3, enabled)
	if err != nil || state.Current || state.Fresh || state.Reconnected || pool.active != original || attempts.Load() != 3 {
		t.Fatalf("fresh failure after reset: %+v, err %v", state, err)
	}
}
