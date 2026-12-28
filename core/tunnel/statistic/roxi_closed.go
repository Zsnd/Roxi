package statistic

import (
	"context"
	"crypto/tls"
	"errors"
	"net"
	"strings"
	"sync"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/metacubex/mihomo/common/utils"
	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
)

const roxiHistoryLimit = 128

// RoxiClosed has the same wire fields as an active connection. It owns a
// detached snapshot so the ring retains neither sockets nor dial errors.
type RoxiClosed struct {
	*TrackerInfo
	DurationMs int64  `json:"durationMs"`
	Failure    string `json:"failure"`
}

type roxiHistory struct {
	mu         sync.Mutex
	generation atomic.Uint64
	policy     atomic.Uint64
	events     [roxiHistoryLimit]RoxiClosed
	next, size int
}

// Zero marks trackers excluded by countFrom.
func (h *roxiHistory) epoch() uint64 { return h.generation.Load() + 1 }

func (h *roxiHistory) reset() {
	h.mu.Lock()
	defer h.mu.Unlock()
	h.generation.Add(1)
	h.events = [roxiHistoryLimit]RoxiClosed{}
	h.next, h.size = 0, 0
}

// Retain only the destination, process and route fields used by the clients.
// Drop oversized values instead of truncating a hostname or a process key.
func roxiField(s string, limit int) string {
	if len(s) > limit {
		return ""
	}
	return strings.Clone(s)
}

func (h *roxiHistory) record(t *TrackerInfo, failure string) {
	if t == nil || t.recentEpoch == 0 || t.Metadata == nil || t.Metadata.Type == C.INNER {
		return
	}
	m := t.Metadata
	snapshot := &TrackerInfo{
		UUID: t.UUID, Start: t.Start, DialEpoch: t.DialEpoch,
		Metadata: &C.Metadata{
			NetWork: m.NetWork, Type: m.Type, DstIP: m.DstIP, DstPort: m.DstPort, DNSMode: m.DNSMode,
			Host: roxiField(m.Host, 254), Uid: m.Uid,
			Process: roxiField(m.Process, 512), ProcessPath: roxiField(m.ProcessPath, 4096),
		},
		Chain: C.Chain{roxiField(t.Chain.Last(), 128)},
		Rule:  roxiField(t.Rule, 64), RulePayload: roxiField(t.RulePayload, 512),
	}
	snapshot.UploadTotal.Store(t.UploadTotal.Load())
	snapshot.DownloadTotal.Store(t.DownloadTotal.Load())
	event := RoxiClosed{snapshot, time.Since(t.Start).Milliseconds(), failure}
	h.mu.Lock()
	defer h.mu.Unlock()
	if t.recentEpoch != h.epoch() {
		return
	}
	h.events[h.next] = event
	h.next = (h.next + 1) % len(h.events)
	if h.size < len(h.events) {
		h.size++
	}
}

// DrainRoxiClosed transfers ownership once, newest first. Normal connection
// snapshots and websocket subscribers never compete with the client poll.
func (m *Manager) DrainRoxiClosed() []RoxiClosed {
	h := &m.recent
	h.mu.Lock()
	defer h.mu.Unlock()
	out := make([]RoxiClosed, h.size)
	for i := range out {
		n := (h.next + len(h.events) - 1 - i) % len(h.events)
		out[i] = h.events[n]
		h.events[n] = RoxiClosed{}
	}
	h.next, h.size = 0, 0
	return out
}

type RoxiDial struct {
	history *roxiHistory
	epoch   uint64
	policy  uint64
	start   time.Time
}

// Keep pending attempts separate from later retries after hot replacement.
// Unlike a statistics reset, this does not discard queued events.
func (m *Manager) AdvanceRoxiPolicy() { m.recent.policy.Add(1) }

func (m *Manager) BeginRoxiDial() RoxiDial {
	return RoxiDial{&m.recent, m.recent.epoch(), m.recent.policy.Load(), time.Now()}
}

// Failed is called only for the final error after all retries and fallback.
// No successful tracker or traffic accounting is created on this path.
func (d RoxiDial) Failed(metadata *C.Metadata, rule C.Rule, exit string, err error) {
	if err == nil || metadata == nil || metadata.Type == C.INNER {
		return
	}
	t := &TrackerInfo{UUID: utils.NewUUIDV4(), Start: d.start, recentEpoch: d.epoch, DialEpoch: d.policy, Metadata: metadata, Chain: C.Chain{exit}}
	if rule != nil {
		t.Rule, t.RulePayload = rule.RuleType().String(), rule.Payload()
	}
	d.history.record(t, roxiFailure(err))
}

func roxiFailure(err error) string {
	var dns *net.DNSError
	var timeout net.Error
	var cert *tls.CertificateVerificationError
	var record tls.RecordHeaderError
	switch {
	case errors.Is(err, context.Canceled):
		return "canceled"
	case errors.As(err, &dns) || errors.Is(err, resolver.ErrIPNotFound) || errors.Is(err, resolver.ErrIPVersion):
		return "dns"
	case errors.Is(err, context.DeadlineExceeded) || errors.As(err, &timeout) && timeout.Timeout():
		return "timeout"
	case errors.As(err, &cert) || errors.As(err, &record):
		return "tls"
	}
	var errno syscall.Errno
	if errors.As(err, &errno) {
		if code, ok := roxiSocketErrors[errno]; ok {
			return code
		}
	}
	return "other"
}

// Windows wraps Winsock error numbers that differ from syscall.ECONN*.
var roxiSocketErrors = map[syscall.Errno]string{
	syscall.ECONNREFUSED: "refused", syscall.ECONNRESET: "reset",
	syscall.EHOSTUNREACH: "unreachable", syscall.ENETUNREACH: "unreachable",
}
