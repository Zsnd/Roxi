package tunnel

import (
	"context"
	"io"
	"net"
	"net/netip"
	"testing"
	"time"

	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/rules/common"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

// Emulate the UDP listeners and outbound sockets only. Packets still traverse
// the core's actual rule matcher, NAT table, counters and write-back proxy.
type tunDatagram struct {
	src, dst netip.AddrPort
	replies  chan string
	done     chan struct{}
}

func (p tunDatagram) LocalAddr() net.Addr { return net.UDPAddrFromAddrPort(p.src) }
func (p tunDatagram) Data() []byte        { return []byte{1} }
func (p tunDatagram) Drop()               { close(p.done) }
func (p tunDatagram) WriteBack(data []byte, from net.Addr) (int, error) {
	p.replies <- p.dst.String() + " from " + from.String()
	return len(data), nil
}

type tunOutbound struct {
	C.PacketConn
	name    string
	sent    chan udpSend
	stop    chan struct{}
	receive chan net.Addr
}

type udpSend struct {
	conn *tunOutbound
	addr net.Addr
}

func (p *tunOutbound) Chains() C.Chain                 { return C.Chain{p.name} }
func (p *tunOutbound) ProviderChains() C.Chain         { return nil }
func (p *tunOutbound) RemoteDestination() string       { return "test" }
func (p *tunOutbound) Close() error                    { return nil }
func (p *tunOutbound) SetReadDeadline(time.Time) error { return nil }
func (p *tunOutbound) WriteTo(data []byte, addr net.Addr) (int, error) {
	p.sent <- udpSend{p, addr}
	return len(data), nil
}
func (p *tunOutbound) WaitReadFrom() ([]byte, func(), net.Addr, error) {
	select {
	case from := <-p.receive:
		return []byte{2}, nil, from, nil
	case <-p.stop:
		return nil, nil, nil, io.EOF
	}
}

type tunTestProxy struct {
	flowProxy
	sent chan udpSend
	stop chan struct{}
}

func (p tunTestProxy) ListenPacketContext(context.Context, *C.Metadata) (C.PacketConn, error) {
	return &tunOutbound{name: p.name, sent: p.sent, stop: p.stop, receive: make(chan net.Addr, 1)}, nil
}

func TestRoxiTunUDPReusesOnlySameDestination(t *testing.T) {
	testRoxiDatagramRoutes(t, C.TUN)
}

func TestRoxiSocks5UDPReusesOnlySameDestination(t *testing.T) {
	testRoxiDatagramRoutes(t, C.SOCKS5)
}

func testRoxiDatagramRoutes(t *testing.T, inbound C.Type) {
	flowSetup(t, "observe")
	was := Status()
	OnRunning()
	defer status.Store(was)
	sent, replies := make(chan udpSend, 1), make(chan string, 1)
	stop := make(chan struct{})
	defer close(stop)
	for name, p := range proxies {
		proxies[name] = tunTestProxy{p.(flowProxy), sent, stop}
	}
	for _, cidr := range []string{"192.0.2.1/32", "2001:db8::1/128"} {
		r, err := common.NewIPCIDR(cidr, "DIRECT", common.WithIPCIDRNoResolve(true))
		if err != nil {
			t.Fatal(err)
		}
		rules = append([]C.Rule{r}, rules...)
	}

	// The same source visits two IPs, and two ports on the same IP.
	// Deliver replies out of order, after every destination has been used.
	for _, tc := range []struct{ src, a, b, c string }{
		{"192.0.2.77:33333", "192.0.2.1:443", "192.0.2.2:443", "192.0.2.1:444"},
		{"[2001:db8::77]:33333", "[2001:db8::1]:443", "[2001:db8::2]:443", "[2001:db8::1]:444"},
	} {
		src := netip.MustParseAddrPort(tc.src)
		send := func(target, want string) udpSend {
			t.Helper()
			dst := netip.MustParseAddrPort(target)
			m := &C.Metadata{Type: inbound, NetWork: C.UDP, SrcIP: src.Addr(), SrcPort: src.Port(), DstIP: dst.Addr(), DstPort: dst.Port()}
			done := make(chan struct{})
			Tunnel.HandleUDPPacket(tunDatagram{src, dst, replies, done}, m)
			// Accounting runs after WriteTo and before packet.Drop.
			select {
			case <-done:
			case <-time.After(2 * time.Second):
				t.Fatal("sender did not finish")
			}
			select {
			case got := <-sent:
				if got.conn.name != want || got.addr.String() != target {
					t.Errorf("%s -> %s: got %s %s, want %s", src, target, got.conn.name, got.addr, want)
				}
				return got
			default:
				t.Fatal("no datagram sent")
				return udpSend{}
			}
		}
		before := statistic.DefaultManager.Snapshot()
		var a, b udpSend
		if src.Addr().Is4() {
			a, b = send(tc.a, "DIRECT"), send(tc.b, "HY2")
		} else {
			b, a = send(tc.b, "HY2"), send(tc.a, "DIRECT")
		}
		c := send(tc.c, "DIRECT")
		if send(tc.a, "DIRECT").conn != a.conn {
			t.Error("same tuple opened a second socket")
		}
		for _, d := range []udpSend{b, c, a} {
			d.conn.receive <- d.addr
			want := d.addr.String() + " from " + d.addr.String()
			select {
			case got := <-replies:
				if got != want {
					t.Errorf("reply went to %s, want %s", got, want)
				}
			case <-time.After(2 * time.Second):
				t.Fatal("no reply")
			}
		}
		after := statistic.DefaultManager.Snapshot()
		if after.ProxyUploadTotal-before.ProxyUploadTotal != 1 || after.DirectUploadTotal-before.DirectUploadTotal != 3 ||
			after.ProxyDownloadTotal-before.ProxyDownloadTotal != 1 || after.DirectDownloadTotal-before.DirectDownloadTotal != 2 {
			t.Error("UDP bytes attributed to the wrong exit")
		}
	}
}
