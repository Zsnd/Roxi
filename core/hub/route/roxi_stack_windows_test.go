package route

import (
	"context"
	"errors"
	"net/netip"
	"syscall"
	"testing"

	"github.com/metacubex/mihomo/adapter/outbound"
	"github.com/metacubex/mihomo/component/dialer"
	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
	"golang.org/x/sys/windows"
)

func TestRoxiWindowsDirectNoRoute(t *testing.T) {
	hook, disabled := dialer.DefaultSocketHook, resolver.DisableIPv6
	defer func() { dialer.DefaultSocketHook, resolver.DisableIPv6 = hook, disabled }()
	resolver.DisableIPv6 = false
	direct := outbound.NewDirect()
	for _, tc := range []struct {
		inbound  C.Type
		code     syscall.Errno
		ip       string
		terminal bool
	}{
		{C.TUN, windows.WSAENETUNREACH, "2001:db8::1", true},
		{C.SOCKS5, windows.ERROR_NETWORK_UNREACHABLE, "2001:db8::1", true},
		{C.HTTPS, windows.WSAENETUNREACH, "2001:db8::1", true},
		{C.HTTP, windows.WSAENETUNREACH, "192.0.2.1", false},
		{C.TUN, windows.WSAECONNRESET, "2001:db8::1", false},
	} {
		dialer.DefaultSocketHook = func(_, _ string, _ syscall.RawConn) error { return tc.code }
		m := &C.Metadata{Type: tc.inbound, NetWork: C.TCP, DstIP: netip.MustParseAddr(tc.ip), DstPort: 80}
		_, err := direct.DialContext(context.Background(), m)
		if !errors.Is(err, tc.code) || errors.Is(err, resolver.ErrIPv6Disabled) != tc.terminal {
			t.Errorf("%+v: %v", tc, err)
		}
	}
}
