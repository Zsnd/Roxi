package statistic

// MobileStats samples the same atomic counters as Snapshot, without walking
// active connections or consuming the bounded history shared with HTTP.
func (m *Manager) MobileStats() [7]int64 {
	s := m.totals()
	m.recent.mu.Lock()
	pending := m.recent.size
	m.recent.mu.Unlock()
	return [7]int64{
		s.UploadTotal, s.DownloadTotal,
		int64(s.ProxyUploadTotal), int64(s.ProxyDownloadTotal),
		int64(s.DirectUploadTotal), int64(s.DirectDownloadTotal),
		int64(pending),
	}
}
