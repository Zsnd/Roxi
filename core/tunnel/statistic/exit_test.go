package statistic

import (
	"encoding/json"
	"net"
	"runtime"
	"strconv"
	"testing"

	"github.com/metacubex/mihomo/common/buf"
	C "github.com/metacubex/mihomo/constant"
)

type testStream struct {
	C.Conn
	chain C.Chain
}

func (s testStream) Chains() C.Chain           { return s.chain }
func (testStream) ProviderChains() C.Chain     { return nil }
func (testStream) RemoteDestination() string   { return "" }
func (testStream) Close() error                { return nil }
func (testStream) Read(b []byte) (int, error)  { return len(b), nil }
func (testStream) Write(b []byte) (int, error) { return len(b), nil }
func (testStream) ReadBuffer(b *buf.Buffer) error {
	_, err := b.Write([]byte("data"))
	return err
}
func (testStream) WriteBuffer(*buf.Buffer) error { return nil }

type testPacket struct {
	C.PacketConn
	chain C.Chain
}

func (p testPacket) Chains() C.Chain                        { return p.chain }
func (testPacket) ProviderChains() C.Chain                  { return nil }
func (testPacket) RemoteDestination() string                { return "" }
func (testPacket) Close() error                             { return nil }
func (testPacket) ReadFrom(b []byte) (int, net.Addr, error) { return len(b), nil, nil }
func (testPacket) WaitReadFrom() ([]byte, func(), net.Addr, error) {
	return []byte("reply"), nil, nil, nil
}
func (testPacket) WriteTo(b []byte, _ net.Addr) (int, error) { return len(b), nil }

func checkTotals(t *testing.T, m *Manager, up, down, proxyUp, proxyDown, directUp, directDown int64) {
	t.Helper()
	raw, err := json.Marshal(m.Snapshot())
	if err != nil {
		t.Fatal(err)
	}
	var fields map[string]json.RawMessage
	if err := json.Unmarshal(raw, &fields); err != nil {
		t.Fatal(err)
	}
	for key, want := range map[string]int64{
		"uploadTotal": up, "downloadTotal": down,
		"proxyUploadTotal": proxyUp, "proxyDownloadTotal": proxyDown,
		"directUploadTotal": directUp, "directDownloadTotal": directDown,
	} {
		if string(fields[key]) != strconv.FormatInt(want, 10) {
			t.Fatalf("%s: got %s, want %d", key, fields[key], want)
		}
	}
	if u, d := m.Total(); u != up || d != down {
		t.Fatalf("Total() = %d/%d, want %d/%d", u, d, up, down)
	}
}

func TestExitTotalsSurviveShortConnections(t *testing.T) {
	m := new(Manager)
	tcp := NewTCPTracker(testStream{chain: C.Chain{"HY2", "DIRECT"}}, m, &C.Metadata{}, nil, 1, 2, true)
	tcp.Write([]byte("abc"))
	tcp.Read(make([]byte, 5))
	tcp.WriteBuffer(buf.As([]byte("abcdef")))
	data := buf.New()
	defer data.Release()
	tcp.ReadBuffer(data)
	_, writers := tcp.UnwrapWriter()
	_, readers := tcp.UnwrapReader()
	writers[0](7)
	readers[0](8)
	tcp.Close()
	udp := NewUDPTracker(testPacket{chain: C.Chain{"DIRECT", "HY2"}}, m, &C.Metadata{}, nil, 9, 10, true)
	udp.WriteTo([]byte("ab"), nil)
	udp.ReadFrom(make([]byte, 3))
	udp.WaitReadFrom()
	udp.Close()
	if len(m.Snapshot().Connections) != 0 {
		t.Fatal("closed streams still active")
	}
	checkTotals(t, m, 28, 37, 17, 19, 11, 18)
}

func TestInnerUnknownAndReset(t *testing.T) {
	m := new(Manager)
	inner := NewTCPTracker(testStream{chain: C.Chain{"HY2"}}, m, &C.Metadata{Type: C.INNER}, nil, 1, 2, true)
	inner.Read(make([]byte, 7))
	off := NewUDPTracker(testPacket{chain: C.Chain{"DIRECT"}}, m, &C.Metadata{}, nil, 3, 4, false)
	off.WriteTo([]byte("off"), nil)
	checkTotals(t, m, 0, 0, 0, 0, 0, 0)

	NewTCPTracker(testStream{chain: C.Chain{"OTHER", "DIRECT"}}, m, &C.Metadata{}, nil, 3, 4, true).Close()
	NewUDPTracker(testPacket{}, m, &C.Metadata{}, nil, 5, 6, true).Close()
	m.PushUploaded(7)
	m.PushDownloaded(8)
	checkTotals(t, m, 15, 18, 0, 0, 0, 0)
	udp := NewUDPTracker(testPacket{chain: C.Chain{"HY2"}}, m, &C.Metadata{}, nil, 1<<34, 12, true)
	tcp := NewTCPTracker(testStream{chain: C.Chain{"DIRECT"}}, m, &C.Metadata{}, nil, 13, 14, true)
	checkTotals(t, m, 1<<34+28, 44, 1<<34, 12, 13, 14)
	m.ResetStatistic()
	checkTotals(t, m, 0, 0, 0, 0, 0, 0)
	udp.WaitReadFrom()
	tcp.Write([]byte("test"))
	checkTotals(t, m, 4, 5, 0, 5, 4, 0)
}

func TestConcurrentExitTotals(t *testing.T) {
	m := new(Manager)
	tcp := NewTCPTracker(testStream{chain: C.Chain{"HY2"}}, m, &C.Metadata{}, nil, 0, 0, true)
	udp := NewUDPTracker(testPacket{chain: C.Chain{"DIRECT"}}, m, &C.Metadata{}, nil, 0, 0, true)
	const count = 10000
	done := make(chan struct{})
	go func() {
		defer close(done)
		for i := 0; i < count; i++ {
			tcp.Write([]byte("xy"))
			udp.WriteTo([]byte("x"), nil)
			tcp.Read(make([]byte, 3))
			udp.WaitReadFrom()
		}
	}()
	for {
		s := m.Snapshot()
		if uint64(s.UploadTotal) != s.ProxyUploadTotal+s.DirectUploadTotal ||
			uint64(s.DownloadTotal) != s.ProxyDownloadTotal+s.DirectDownloadTotal {
			t.Fatalf("inconsistent snapshot: %+v", s)
		}
		select {
		case <-done:
			checkTotals(t, m, 3*count, 8*count, 2*count, 3*count, count, 5*count)
			return
		default:
			runtime.Gosched()
		}
	}
}

func TestRoxiConnectionSnapshotsDuringMemoryRefresh(t *testing.T) {
	// Use deterministic RSS publications, independent of process permissions.
	m := new(Manager)
	const first, last = uint64(1)<<32 - 5000, uint64(1)<<32 + 5000
	m.memory.Store(first)
	done := make(chan struct{})
	go func() {
		defer close(done)
		for rss := first + 1; rss <= last; rss++ {
			m.memory.Store(rss)
		}
	}()
	for previous := first; ; {
		rss := m.Snapshot().Memory
		if rss < previous || rss > last {
			t.Fatalf("inconsistent memory snapshot: %d after %d", rss, previous)
		}
		select {
		case <-done:
			if m.Snapshot().Memory != last {
				t.Fatal("snapshot missed final memory refresh")
			}
			return
		default:
			previous = rss
			runtime.Gosched()
		}
	}
}
