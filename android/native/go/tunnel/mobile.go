package tunnel

// RevokeMobileRoutes discards the old network's live routing decisions. The
// app re-seeds them with a strictly newer generation after a network change.
func RevokeMobileRoutes() { resetRoxi() }
