package statistic

import (
	"context"
	"crypto/tls"
	"encoding/json"
	"errors"
	"fmt"
	"net"
	"strings"
	"sync"
	"syscall"
	"testing"

	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/rules/common"
)

func TestRoxiRecentOnceWithoutDoubleCounting(t *testing.T) {
	m := &Manager{}
	meta := &C.Metadata{Host: "download.example.com", DstPort: 443, Process: "browser", InUser: "secret-user"}
	tcp := NewTCPTracker(testStream{chain: C.Chain{"HY2", "selector"}}, m, meta, common.NewDomain(meta.Host, "HY2"), 5, 11, true)
	udp := NewUDPTracker(testPacket{chain: C.Chain{"DIRECT"}}, m, &C.Metadata{NetWork: C.UDP, Host: "other.example.com"}, nil, 2, 3, true)
	if len(m.DrainRoxiClosed()) != 0 {
		t.Fatal("active connections in history")
	}
	var wg sync.WaitGroup
	for i := 0; i < 8; i++ {
		wg.Add(1)
		go func() { defer wg.Done(); _ = tcp.Close() }()
	}
	wg.Wait()
	meta.Host = "changed.example.com"
	_ = udp.Close()
	_ = NewTCPTracker(testStream{}, m, &C.Metadata{Type: C.INNER}, nil, 1, 2, true).Close()
	_ = NewTCPTracker(testStream{}, m, &C.Metadata{}, nil, 1, 2, false).Close()
	checkTotals(t, m, 7, 14, 5, 11, 2, 3)
	records := m.DrainRoxiClosed()
	if len(records) != 2 || records[0].UUID != udp.UUID || records[0].Chain.Last() != "DIRECT" || records[1].UUID != tcp.UUID {
		t.Fatalf("unexpected count or order: %+v", records)
	}
	got := records[1]
	if got.Chain.Last() != "HY2" || got.Metadata.Host != "download.example.com" || got.Metadata.Process != "browser" || got.Metadata.InUser != "" ||
		got.DurationMs < 0 || got.Failure != "" || got.RulePayload != "download.example.com" || got.DownloadTotal.Load() != 11 || got.UploadTotal.Load() != 5 {
		t.Fatal("incomplete or mutable snapshot")
	}
	if len(m.DrainRoxiClosed()) != 0 || len(m.Snapshot().Connections) != 0 {
		t.Fatal("duplicated close")
	}
	checkTotals(t, m, 7, 14, 5, 11, 2, 3)
}

func TestRoxiFailurePrivacyAndBounds(t *testing.T) {
	m := &Manager{}
	for _, tc := range []struct {
		err  error
		want string
	}{
		{context.Canceled, "canceled"}, {context.DeadlineExceeded, "timeout"},
		{&net.DNSError{Name: "secret-internal-host"}, "dns"}, {resolver.ErrIPNotFound, "dns"},
		{syscall.ECONNREFUSED, "refused"}, {syscall.ECONNRESET, "reset"},
		{syscall.ENETUNREACH, "unreachable"}, {syscall.EHOSTUNREACH, "unreachable"},
		{tls.RecordHeaderError{}, "tls"}, {errors.New("secret-internal-message"), "other"},
	} {
		m.BeginRoxiDial().Failed(&C.Metadata{Host: "failed.example.com", InUser: "secret", RemoteDst: "secret"}, common.NewMatch("HY2"), "HY2", fmt.Errorf("secret: %w", tc.err))
		out := m.DrainRoxiClosed()
		if len(out) != 1 || out[0].Failure != tc.want || out[0].Rule != "Match" || out[0].Chain.Last() != "HY2" || out[0].Start.IsZero() {
			t.Fatalf("failed to project %s: %+v", tc.want, out)
		}
		raw, err := json.Marshal(out)
		if err != nil || strings.Contains(string(raw), "secret") {
			t.Fatal("sensitive data or marshal failure", err)
		}
	}
	m.BeginRoxiDial().Failed(&C.Metadata{Type: C.INNER}, nil, "DIRECT", context.Canceled)
	m.BeginRoxiDial().Failed(&C.Metadata{}, nil, "DIRECT", nil)
	if len(m.DrainRoxiClosed()) != 0 {
		t.Fatal("unexpected failure")
	}
	for i := 0; i < roxiHistoryLimit+11; i++ {
		m.BeginRoxiDial().Failed(&C.Metadata{DstPort: uint16(i)}, nil, "DIRECT", context.Canceled)
	}
	out := m.DrainRoxiClosed()
	if len(out) != roxiHistoryLimit {
		t.Fatalf("history size %d", len(out))
	}
	for i, item := range out {
		if int(item.Metadata.DstPort) != roxiHistoryLimit+10-i {
			t.Fatal("bad ring order")
		}
	}
	checkTotals(t, m, 0, 0, 0, 0, 0, 0)
}

func TestRoxiRelayWaitsForLastCopyCallback(t *testing.T) {
	m := &Manager{}
	stream := NewRoxiRelayTracker(testStream{chain: C.Chain{"HY2"}}, m, &C.Metadata{}, nil, 8)
	_, callbacks := stream.UnwrapReader()
	_ = stream.Close() // The other direction may close before our byte count arrives.
	if len(m.DrainRoxiClosed()) != 0 {
		t.Fatal("closed snapshot published before copy finished")
	}
	callbacks[0](97)
	stream.FinishRoxi()
	stream.FinishRoxi()
	got := m.DrainRoxiClosed()
	if len(got) != 1 || got[0].DownloadTotal.Load() != 97 || got[0].UploadTotal.Load() != 8 || len(m.Snapshot().Connections) != 0 {
		t.Fatal("missing final byte count, duplicate snapshot or leaked relay")
	}
}

func TestRoxiLateFailureKeepsDialPolicy(t *testing.T) {
	m := &Manager{}
	meta := &C.Metadata{Host: "sample.example.org"}
	old := m.BeginRoxiDial()
	m.AdvanceRoxiPolicy()
	m.BeginRoxiDial().Failed(meta, nil, "HY2", context.DeadlineExceeded)
	old.Failed(meta, nil, "HY2", context.DeadlineExceeded)
	got := m.DrainRoxiClosed()
	if len(got) != 2 || got[0].DialEpoch != 0 || got[1].DialEpoch != 1 {
		t.Fatal("late failure attributed to new policy")
	}
}

func TestRoxiResetExcludesOldDialsAndTrackers(t *testing.T) {
	m := &Manager{}
	dial := m.BeginRoxiDial()
	meta := &C.Metadata{Host: "old.example.com"}
	tcp := NewTCPTracker(testStream{chain: C.Chain{"DIRECT"}}, m, meta, nil, 1, 2, true)
	m.BeginRoxiDial().Failed(meta, nil, "HY2", context.Canceled)
	m.ResetStatistic()
	dial.Failed(meta, nil, "HY2", context.Canceled)
	_ = tcp.Close()
	if len(m.DrainRoxiClosed()) != 0 {
		t.Fatal("previous generation reappeared")
	}
	m.BeginRoxiDial().Failed(meta, nil, "HY2", context.Canceled)
	if len(m.DrainRoxiClosed()) != 1 {
		t.Fatal("new generation lost")
	}
}
