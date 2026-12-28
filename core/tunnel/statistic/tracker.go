package statistic

import (
	"io"
	"net"
	"time"

	"github.com/metacubex/mihomo/common/atomic"
	"github.com/metacubex/mihomo/common/buf"
	N "github.com/metacubex/mihomo/common/net"
	"github.com/metacubex/mihomo/common/utils"
	C "github.com/metacubex/mihomo/constant"

	"github.com/gofrs/uuid/v5"
)

type Tracker interface {
	ID() string
	Close() error
	Info() *TrackerInfo
	C.Connection
}

type TrackerInfo struct {
	UUID          uuid.UUID    `json:"id"`
	Metadata      *C.Metadata  `json:"metadata"`
	UploadTotal   atomic.Int64 `json:"upload"`
	DownloadTotal atomic.Int64 `json:"download"`
	Start         time.Time    `json:"start"`
	Chain         C.Chain      `json:"chains"`
	ProviderChain C.Chain      `json:"providerChains"`
	Rule          string       `json:"rule"`
	RulePayload   string       `json:"rulePayload"`
	DialEpoch     uint64       `json:"dialEpoch,omitempty"`
	recentEpoch   uint64
}

// Resolve once when the tracker is attached. Chain.Last is the leaf at
// chains[0]; a later name may describe a selector, not the actual exit.
func (m *Manager) countFrom(info *TrackerInfo, enabled bool) exit {
	if !enabled || info.Metadata.Type == C.INNER {
		return exitExcluded
	}
	info.recentEpoch = m.recent.epoch()
	route := exitOther
	switch info.Chain.Last() {
	case "HY2":
		route = exitProxy
	case "DIRECT":
		route = exitDirect
	}
	if n := info.UploadTotal.Load(); n > 0 {
		m.pushUploaded(route, n)
	}
	if n := info.DownloadTotal.Load(); n > 0 {
		m.pushDownloaded(route, n)
	}
	return route
}

type tcpTracker struct {
	C.Conn `json:"-"`
	*TrackerInfo
	manager  *Manager
	route    exit
	delivery *deliveryMeter
	relay    bool
}

func (tt *tcpTracker) ID() string {
	return tt.UUID.String()
}

func (tt *tcpTracker) Info() *TrackerInfo {
	return tt.TrackerInfo
}

func (tt *tcpTracker) Read(b []byte) (int, error) {
	n, err := tt.Conn.Read(b)
	tt.download(int64(n))
	return n, err
}

func (tt *tcpTracker) ReadBuffer(buffer *buf.Buffer) (err error) {
	err = tt.Conn.ReadBuffer(buffer)
	tt.download(int64(buffer.Len()))
	return
}

func (tt *tcpTracker) UnwrapReader() (io.Reader, []N.CountFunc) {
	return tt.Conn, []N.CountFunc{tt.download}
}

func (tt *tcpTracker) download(n int64) {
	tt.manager.pushDownloaded(tt.route, n)
	tt.DownloadTotal.Add(n)
	if tt.delivery != nil {
		tt.delivery.read(n, time.Now())
	}
}

func (tt *tcpTracker) Write(b []byte) (int, error) {
	n, err := tt.Conn.Write(b)
	upload := int64(n)
	tt.manager.pushUploaded(tt.route, upload)
	tt.UploadTotal.Add(upload)
	return n, err
}

func (tt *tcpTracker) WriteBuffer(buffer *buf.Buffer) (err error) {
	upload := int64(buffer.Len())
	err = tt.Conn.WriteBuffer(buffer)
	tt.manager.pushUploaded(tt.route, upload)
	tt.UploadTotal.Add(upload)
	return
}

func (tt *tcpTracker) UnwrapWriter() (io.Writer, []N.CountFunc) {
	return tt.Conn, []N.CountFunc{func(upload int64) {
		tt.manager.pushUploaded(tt.route, upload)
		tt.UploadTotal.Add(upload)
	}}
}

// FinishRoxi runs once the relay has joined both copy loops. Close can
// happen concurrently with the final zero-copy read accounting callback.
func (tt *tcpTracker) FinishRoxi() {
	if tt.relay {
		tt.manager.Leave(tt)
	}
	if tt.delivery != nil {
		tt.delivery.close()
	}
}

func (tt *tcpTracker) Close() error {
	if !tt.relay {
		tt.manager.Leave(tt)
	}
	return tt.Conn.Close()
}

func (tt *tcpTracker) Upstream() any {
	return tt.Conn
}

func NewTCPTracker(conn C.Conn, manager *Manager, metadata *C.Metadata, rule C.Rule, uploadTotal int64, downloadTotal int64, pushToManager bool) *tcpTracker {
	return newTCPTracker(conn, manager, metadata, rule, uploadTotal, downloadTotal, pushToManager, false)
}

// NewRoxiRelayTracker keeps counting until both relay directions have joined.
// The caller must defer FinishRoxi immediately, even for non-adaptive flows.
func NewRoxiRelayTracker(conn C.Conn, manager *Manager, metadata *C.Metadata, rule C.Rule, uploadTotal int64) *tcpTracker {
	return newTCPTracker(conn, manager, metadata, rule, uploadTotal, 0, true, true)
}

func newTCPTracker(conn C.Conn, manager *Manager, metadata *C.Metadata, rule C.Rule, uploadTotal int64, downloadTotal int64, pushToManager bool, relay bool) *tcpTracker {
	metadata.RemoteDst = conn.RemoteDestination()

	t := &tcpTracker{
		Conn:    conn,
		manager: manager,
		relay:   relay,
		TrackerInfo: &TrackerInfo{
			UUID:          utils.NewUUIDV4(),
			Start:         time.Now(),
			Metadata:      metadata,
			Chain:         conn.Chains(),
			ProviderChain: conn.ProviderChains(),
			Rule:          "",
			UploadTotal:   atomic.NewInt64(uploadTotal),
			DownloadTotal: atomic.NewInt64(downloadTotal),
		},
	}
	t.route = manager.countFrom(t.TrackerInfo, pushToManager)

	if rule != nil {
		t.TrackerInfo.Rule = rule.RuleType().String()
		t.TrackerInfo.RulePayload = rule.Payload()
		if sink, ok := rule.(deliverySink); ok && (t.route == exitProxy || t.route == exitDirect) {
			t.delivery = newDelivery(sink, t.ID(), t.Chain.Last(), t.Start, downloadTotal)
		}
	}

	manager.Join(t)
	return t
}

type udpTracker struct {
	C.PacketConn `json:"-"`
	*TrackerInfo
	manager *Manager
	route   exit
}

func (ut *udpTracker) ID() string {
	return ut.UUID.String()
}

func (ut *udpTracker) Info() *TrackerInfo {
	return ut.TrackerInfo
}

func (ut *udpTracker) ReadFrom(b []byte) (int, net.Addr, error) {
	n, addr, err := ut.PacketConn.ReadFrom(b)
	download := int64(n)
	ut.manager.pushDownloaded(ut.route, download)
	ut.DownloadTotal.Add(download)
	return n, addr, err
}

func (ut *udpTracker) WaitReadFrom() (data []byte, put func(), addr net.Addr, err error) {
	data, put, addr, err = ut.PacketConn.WaitReadFrom()
	download := int64(len(data))
	ut.manager.pushDownloaded(ut.route, download)
	ut.DownloadTotal.Add(download)
	return
}

func (ut *udpTracker) WriteTo(b []byte, addr net.Addr) (int, error) {
	n, err := ut.PacketConn.WriteTo(b, addr)
	upload := int64(n)
	ut.manager.pushUploaded(ut.route, upload)
	ut.UploadTotal.Add(upload)
	return n, err
}

func (ut *udpTracker) Close() error {
	ut.manager.Leave(ut)
	return ut.PacketConn.Close()
}

func (ut *udpTracker) Upstream() any {
	return ut.PacketConn
}

func NewUDPTracker(conn C.PacketConn, manager *Manager, metadata *C.Metadata, rule C.Rule, uploadTotal int64, downloadTotal int64, pushToManager bool) *udpTracker {
	metadata.RemoteDst = conn.RemoteDestination()

	ut := &udpTracker{
		PacketConn: conn,
		manager:    manager,
		TrackerInfo: &TrackerInfo{
			UUID:          utils.NewUUIDV4(),
			Start:         time.Now(),
			Metadata:      metadata,
			Chain:         conn.Chains(),
			ProviderChain: conn.ProviderChains(),
			Rule:          "",
			UploadTotal:   atomic.NewInt64(uploadTotal),
			DownloadTotal: atomic.NewInt64(downloadTotal),
		},
	}
	ut.route = manager.countFrom(ut.TrackerInfo, pushToManager)

	if rule != nil {
		ut.TrackerInfo.Rule = rule.RuleType().String()
		ut.TrackerInfo.RulePayload = rule.Payload()
	}

	manager.Join(ut)
	return ut
}
