package route

import (
	"context"
	"errors"
	"net/netip"
	"syscall"
	"testing"

	"github.com/metacubex/http/httptest"
	"github.com/metacubex/mihomo/adapter"
	"github.com/metacubex/mihomo/adapter/outbound"
	"github.com/metacubex/mihomo/component/dialer"
	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/tunnel"
)

type stackResolver struct {
	resolver.Resolver
}

func (stackResolver) Invalid() bool { return true }
func (stackResolver) LookupIP(_ context.Context, host string) ([]netip.Addr, error) {
	if ip, err := netip.ParseAddr(host); err == nil {
		return []netip.Addr{ip}, nil
	}
	return []netip.Addr{netip.MustParseAddr("2001:db8::1")}, nil
}
func (stackResolver) LookupIPv4(_ context.Context, host string) ([]netip.Addr, error) {
	if host == "nas.corp.example" || host == "v6only.example" {
		return nil, resolver.ErrIPNotFound
	}
	return []netip.Addr{netip.MustParseAddr("192.0.2.1")}, nil
}
func (stackResolver) LookupIPv6(_ context.Context, host string) ([]netip.Addr, error) {
	if ip, err := netip.ParseAddr(host); err == nil {
		return []netip.Addr{ip}, nil
	}
	ips := []netip.Addr{netip.MustParseAddr("2001:db8::1")}
	if host == "nas.corp.example" {
		ips = append(ips, netip.MustParseAddr("fd00::10"))
	}
	return ips, nil
}

func TestRoxiDirectStack(t *testing.T) {
	direct := outbound.NewDirect()
	previous, providers := tunnel.UpdateProxies(map[string]C.Proxy{
		"DIRECT": adapter.NewProxy(direct), "HY2": flowTestProxy{name: "HY2"},
	}, nil)
	defer tunnel.UpdateProxies(previous, providers)
	request := func(url string, want int) {
		t.Helper()
		rec := httptest.NewRecorder()
		proxyRouter().ServeHTTP(rec, httptest.NewRequest("PUT", url, nil))
		if rec.Code != want {
			t.Fatalf("%s: status %d, want %d", url, rec.Code, want)
		}
	}
	const stack = "/DIRECT/ip-stack?ipv4-only="
	request(stack+"true", 204)
	defer request(stack+"false", 204)
	request(stack+"true&ipv4-only=false", 400)
	request(stack+"bad", 400)
	request("/HY2/ip-stack?ipv4-only=false", 400)

	hook, dns, disabled := dialer.DefaultSocketHook, resolver.DirectHostResolver, resolver.DisableIPv6
	defer func() {
		dialer.DefaultSocketHook, resolver.DirectHostResolver, resolver.DisableIPv6 = hook, dns, disabled
	}()
	resolver.DirectHostResolver, resolver.DisableIPv6 = stackResolver{}, false
	var dialed string
	dialer.DefaultSocketHook = func(_, address string, _ syscall.RawConn) error {
		dialed = address
		return syscall.ECONNRESET
	}
	ctx := context.Background()
	check := func(host, literal, want string) {
		t.Helper()
		m := &C.Metadata{Type: C.TUN, NetWork: C.TCP, Host: host, DstPort: 80}
		if literal != "" {
			m.DstIP = netip.MustParseAddr(literal)
		}
		dialed = ""
		_, err := direct.DialContext(ctx, m)
		if dialed != want || (want == "") != errors.Is(err, resolver.ErrIPv6Disabled) {
			t.Errorf("TCP %s %s: dialed %q, want %q, err=%v", host, literal, dialed, want, err)
		}
		m.NetWork = C.UDP
		err = direct.ResolveUDP(ctx, m)
		if want == "" && !errors.Is(err, resolver.ErrIPv6Disabled) ||
			want != "" && (err != nil || m.AddrPort().String() != want) {
			t.Errorf("UDP %s %s: got %s, want %q, err=%v", host, literal, m.AddrPort(), want, err)
		}
	}
	check("", "2001:db8::1", "")
	check("", "::1", "[::1]:80")
	check("", "fd00::1", "[fd00::1]:80")
	check("", "192.0.2.1", "192.0.2.1:80")
	check("video.example", "", "192.0.2.1:80")
	previousDNS := resolver.DefaultResolver
	resolver.DefaultResolver = resolver.DirectHostResolver
	defer func() { resolver.DefaultResolver = previousDNS }()
	check("video.example", "2001:db8::1", "192.0.2.1:80")
	check("nas.corp.example", "", "[fd00::10]:80")
	check("v6only.example", "", "")
	check("printer.lan", "", "[2001:db8::1]:80")
	request(stack+"false", 204)
	check("video.example", "", "[2001:db8::1]:80")
	check("", "2001:db8::1", "[2001:db8::1]:80")
}
