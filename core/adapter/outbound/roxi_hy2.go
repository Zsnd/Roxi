package outbound

import (
	"context"
	"errors"
	"net"
	"sync"
	"sync/atomic"
	"time"

	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/quic-go"
	qtls "github.com/metacubex/sing-quic"
	"github.com/metacubex/sing-quic/hysteria2"
	M "github.com/metacubex/sing/common/metadata"
	"github.com/metacubex/tls"
)

// Each client owns its own QUIC transport, including during a check. Keep the
// original dialer, CA pool and TLS settings even if another config is loading.
type roxiHY2Session struct {
	*hysteria2.Client
	dialed atomic.Pointer[quic.Conn]
	path   atomic.Pointer[quic.Conn]
}

func newRoxiSession(options hysteria2.ClientOptions) (*roxiHY2Session, error) {
	s := &roxiHY2Session{}
	options.TLSConfig = options.TLSConfig.Clone()
	options.QUICConfig = options.QUICConfig.Clone()
	dial := options.QuicDialer
	options.QuicDialer = qtls.QuicDialerFunc(func(ctx context.Context, addr string, listener qtls.PacketDialer, cfg *tls.Config, q *quic.Config, early bool) (net.PacketConn, *quic.Conn, error) {
		pc, conn, err := dial.DialContext(ctx, addr, listener, cfg, q, early)
		if err == nil {
			s.dialed.Store(conn)
		}
		return pc, conn, err
	})
	client, err := hysteria2.NewClient(options)
	if err != nil {
		return nil, err
	}
	s.Client = client
	return s, nil
}

type roxiHY2Pool struct {
	options hysteria2.ClientOptions
	mu      sync.Mutex
	active  *roxiHY2Session
	dialing int
	check   *roxiHY2Check
	epoch   uint64
}

func newRoxiHY2Pool(options hysteria2.ClientOptions) (*roxiHY2Pool, error) {
	s, err := newRoxiSession(options)
	if err != nil {
		return nil, err
	}
	return &roxiHY2Pool{options: options, active: s}, nil
}

// Don't hold the selection lock during a network call. A pending business dial
// may itself replace a dead path in sing-quic. Never race it with a handoff.
func (p *roxiHY2Pool) acquire() *roxiHY2Session {
	p.mu.Lock()
	defer p.mu.Unlock()
	p.dialing++
	return p.active
}

func (p *roxiHY2Pool) DialConn(ctx context.Context, addr M.Socksaddr) (net.Conn, error) {
	s := p.acquire()
	conn, err := s.DialConn(ctx, addr)
	p.release(s, err)
	return conn, err
}

func (p *roxiHY2Pool) ListenPacket(ctx context.Context) (net.PacketConn, error) {
	s := p.acquire()
	pc, err := s.ListenPacket(ctx)
	p.release(s, err)
	return pc, err
}

// The QUIC dialer returns before HY2 authentication. Only a successful
// DialConn or ListenPacket may publish the transport as an active path.
func (p *roxiHY2Pool) release(s *roxiHY2Session, err error) {
	p.mu.Lock()
	if err == nil {
		s.path.Store(s.dialed.Load())
	}
	p.dialing--
	p.mu.Unlock()
}

func (p *roxiHY2Pool) CloseWithError(err error) error {
	p.mu.Lock()
	if p.check != nil {
		p.check.cancel()
		p.check = nil
	}
	s := p.active
	p.mu.Unlock()
	return s.CloseWithError(err)
}

// Current describes the pre-existing path. On the first check there is no
// previous session, so installing the first connection isn't a reconnect.
type RoxiHY2Health struct {
	Current     bool  `json:"current"`
	Fresh       bool  `json:"fresh"`
	Reconnected bool  `json:"reconnected"`
	FreshMS     int64 `json:"fresh_ms"`
}

type roxiHY2Check struct {
	done   chan struct{}
	cancel context.CancelFunc
	result RoxiHY2Health
	err    error
}

func CheckRoxiHY2(ctx context.Context, adapter C.ProxyAdapter, epoch uint64, valid func() bool) (RoxiHY2Health, error) {
	if wrapped, ok := adapter.(*autoCloseProxyAdapter); ok {
		adapter = wrapped.ProxyAdapter
	}
	h, ok := adapter.(*Hysteria2)
	if !ok || h.client == nil {
		return RoxiHY2Health{}, errors.New("unsupported HY2 adapter")
	}
	return h.client.health(ctx, epoch, valid)
}

func (p *roxiHY2Pool) health(ctx context.Context, epoch uint64, valid func() bool) (RoxiHY2Health, error) {
	p.mu.Lock()
	// A worker can supersede a blocking HTTP request on wake or network
	// change. Older requests must neither publish nor join the new check.
	if epoch < p.epoch || ctx.Err() != nil {
		p.mu.Unlock()
		return RoxiHY2Health{}, context.Canceled
	}
	if epoch > p.epoch {
		p.epoch = epoch
		if p.check != nil {
			p.check.cancel()
			p.check = nil
		}
	}
	if inFlight := p.check; inFlight != nil {
		p.mu.Unlock()
		select {
		case <-ctx.Done():
			return RoxiHY2Health{}, ctx.Err()
		case <-inFlight.done:
			return inFlight.result, inFlight.err
		}
	}
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	check := &roxiHY2Check{done: make(chan struct{}), cancel: cancel}
	p.check = check
	old := p.active
	path := old.path.Load()
	p.mu.Unlock()

	// Independent deadlines: a silent old UDP tuple must not consume the
	// entire budget for authenticating the new one, or vice versa.
	reply := startRoxiPathCheck(path)
	waitUntil := time.Now().Add(4 * time.Second)
	candidate, elapsed := p.authenticate(ctx)
	if reply != nil {
		timer := time.NewTimer(time.Until(waitUntil))
		select {
		case <-ctx.Done():
		case <-path.Context().Done():
		case <-reply:
		case <-timer.C:
		}
		timer.Stop()
	}
	p.mu.Lock()
	if ctx.Err() != nil || p.check != check || !valid() {
		check.err = context.Canceled
	} else {
		// Re-check after the independent dial. A late reply or a natural
		// reconnect always wins over retiring a working session.
		now := old.path.Load()
		answered := false
		select {
		case <-reply:
			answered = true
		default:
		}
		live := now != nil && now.Context().Err() == nil &&
			(now != path || answered)
		fresh := candidate != nil && candidate.connected()
		check.result = RoxiHY2Health{Current: live, Fresh: fresh, FreshMS: elapsed}
		switch {
		case live:
			// Keep the active transport, even if independent auth failed.
		case now != path || p.dialing != 0:
			// A business request can still be negotiating a replacement.
			check.err = context.Canceled
		case reply == nil && now != nil && now.Context().Err() == nil:
			// A full stream limit is not evidence of a failed connection.
			check.err = errors.New("could not probe current path")
		case fresh:
			p.active, candidate = candidate, old
			check.result.Current = path == nil
			check.result.Reconnected = path != nil
		}
	}
	if p.check == check {
		p.check = nil
	}
	p.mu.Unlock()
	if candidate != nil {
		_ = candidate.CloseWithError(net.ErrClosed)
	}
	close(check.done)
	return check.result, check.err
}

func (s *roxiHY2Session) connected() bool {
	conn := s.path.Load()
	return conn != nil && conn.Context().Err() == nil
}

// Closing an empty bidirectional stream sends a FIN and solicits a QUIC
// response without writing a HY2 destination or any application data. Simply
// opening the stream locally would also succeed on a blackholed connection.
// Only a peer FIN or RESET_STREAM on this exact stream proves a round trip.
// Other inbound traffic may keep arriving even when the uplink is broken.
func startRoxiPathCheck(path *quic.Conn) <-chan struct{} {
	if path == nil || path.Context().Err() != nil {
		return nil
	}
	stream, err := path.OpenStream()
	if err != nil {
		return nil
	}
	reply := make(chan struct{})
	stream.SetReceiveFinalSizeCallback(func(int64) { close(reply) })
	stream.CancelRead(0)
	if err := stream.Close(); err != nil {
		return nil
	}
	return reply
}

func (p *roxiHY2Pool) authenticate(ctx context.Context) (*roxiHY2Session, int64) {
	ctx, cancel := context.WithTimeout(ctx, 7*time.Second)
	defer cancel()
	start := time.Now()
	s, err := newRoxiSession(p.options)
	if err != nil {
		return nil, 0
	}
	conn, err := s.DialConn(ctx, M.Socksaddr{})
	ms := time.Since(start).Milliseconds()
	if ms < 1 {
		ms = 1
	}
	if err != nil {
		_ = s.CloseWithError(err)
		return nil, ms
	}
	_ = conn.Close()
	s.path.Store(s.dialed.Load())
	return s, ms
}
