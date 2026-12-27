package tunnel

import "sync/atomic"

// One core serves one uplink. Keep this independent of rule reloads and the
// global resolver: the HY2 node and its targets retain their own IP families.
var roxiDirectIPv4Only atomic.Bool

func SetRoxiDirectIPv4Only(only bool) { roxiDirectIPv4Only.Store(only) }
func RoxiDirectIPv4Only() bool        { return roxiDirectIPv4Only.Load() }
