package statistic

import (
	"os"
	"time"

	"github.com/metacubex/mihomo/common/atomic"
	"github.com/metacubex/mihomo/common/xsync"
	"github.com/metacubex/mihomo/component/memory"
)

var DefaultManager *Manager

func init() {
	DefaultManager = &Manager{pid: int32(os.Getpid())}

	go DefaultManager.handle()
}

type exit uint8

const (
	exitOther exit = iota
	exitProxy
	exitDirect
	exitExcluded
)

type counters struct {
	uploadTemp   atomic.Int64
	downloadTemp atomic.Int64
	uploadBlip   atomic.Int64
	downloadBlip atomic.Int64
	uploaded     [exitExcluded]atomic.Int64
	downloaded   [exitExcluded]atomic.Int64
}

type Manager struct {
	connections xsync.Map[string, Tracker]
	stats       atomic.Pointer[counters]
	recent      roxiHistory
	pid         int32
	memory      atomic.Uint64
}

func (m *Manager) current() *counters {
	if c := m.stats.Load(); c != nil {
		return c
	}
	m.stats.CompareAndSwap(nil, new(counters))
	return m.stats.Load()
}

func (m *Manager) Join(c Tracker) {
	m.connections.Store(c.ID(), c)
}

func (m *Manager) Leave(c Tracker) {
	if current, ok := m.connections.LoadAndDelete(c.ID()); ok {
		m.recent.record(current.Info(), "")
	}
}

func (m *Manager) Get(id string) (c Tracker) {
	if value, ok := m.connections.Load(id); ok {
		c = value
	}
	return
}

func (m *Manager) Range(f func(c Tracker) bool) {
	m.connections.Range(func(key string, value Tracker) bool {
		return f(value)
	})
}

func (m *Manager) PushUploaded(size int64) {
	m.pushUploaded(exitOther, size)
}

func (m *Manager) PushDownloaded(size int64) {
	m.pushDownloaded(exitOther, size)
}

func (m *Manager) pushUploaded(route exit, size int64) {
	if route != exitExcluded {
		c := m.current()
		c.uploadTemp.Add(size)
		c.uploaded[route].Add(size)
	}
}

func (m *Manager) pushDownloaded(route exit, size int64) {
	if route != exitExcluded {
		c := m.current()
		c.downloadTemp.Add(size)
		c.downloaded[route].Add(size)
	}
}

func (m *Manager) Now() (up int64, down int64) {
	c := m.current()
	return c.uploadBlip.Load(), c.downloadBlip.Load()
}

// Load each counter once. The totals and their breakdown always describe
// the same bytes, even while traffic is flowing or a reset swaps the counters.
func (m *Manager) totals() Snapshot {
	c := m.current()
	pu, pd := c.uploaded[exitProxy].Load(), c.downloaded[exitProxy].Load()
	du, dd := c.uploaded[exitDirect].Load(), c.downloaded[exitDirect].Load()
	return Snapshot{
		UploadTotal:         pu + du + c.uploaded[exitOther].Load(),
		DownloadTotal:       pd + dd + c.downloaded[exitOther].Load(),
		ProxyUploadTotal:    uint64(pu),
		ProxyDownloadTotal:  uint64(pd),
		DirectUploadTotal:   uint64(du),
		DirectDownloadTotal: uint64(dd),
	}
}

func (m *Manager) Total() (up, down int64) {
	s := m.totals()
	return s.UploadTotal, s.DownloadTotal
}

func (m *Manager) Memory() uint64 {
	m.updateMemory()
	return m.memory.Load()
}

func (m *Manager) Snapshot() *Snapshot {
	var connections []*TrackerInfo
	m.Range(func(c Tracker) bool {
		connections = append(connections, c.Info())
		return true
	})
	s := m.totals()
	s.Connections = connections
	s.Memory = m.memory.Load()
	return &s
}

func (m *Manager) updateMemory() {
	stat, err := memory.GetMemoryInfo(m.pid)
	if err != nil {
		return
	}
	m.memory.Store(stat.RSS)
}

func (m *Manager) ResetStatistic() {
	m.stats.Store(new(counters))
	m.recent.reset()
}

func (m *Manager) handle() {
	ticker := time.NewTicker(time.Second)

	for range ticker.C {
		c := m.current()
		c.uploadBlip.Store(c.uploadTemp.Swap(0))
		c.downloadBlip.Store(c.downloadTemp.Swap(0))
	}
}

type Snapshot struct {
	ProxyUploadTotal    uint64         `json:"proxyUploadTotal"`
	ProxyDownloadTotal  uint64         `json:"proxyDownloadTotal"`
	DirectUploadTotal   uint64         `json:"directUploadTotal"`
	DirectDownloadTotal uint64         `json:"directDownloadTotal"`
	DownloadTotal       int64          `json:"downloadTotal"`
	UploadTotal         int64          `json:"uploadTotal"`
	Connections         []*TrackerInfo `json:"connections"`
	Memory              uint64         `json:"memory"`
}
