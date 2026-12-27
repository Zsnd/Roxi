package outbound

import (
	"context"
	"errors"
	"fmt"
	"net/netip"
	"runtime"
	"strings"
	"syscall"

	"github.com/metacubex/mihomo/component/dialer"
	"github.com/metacubex/mihomo/component/loopback"
	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/tunnel"
)

type Direct struct {
	*Base
	loopBack *loopback.Detector
}

type DirectOption struct {
	BasicOption
	Name string `proxy:"name"`
}

// Apply the uplink hint only after routing chose the built-in DIRECT exit.
// Keep intranet names, ULA, link-local and loopback addresses reachable.
func (d *Direct) roxiStack(m *C.Metadata) (C.DNSPrefer, error) {
	if d.Name() != "DIRECT" || !tunnel.RoxiDirectIPv4Only() {
		return d.prefer, nil
	}
	if m.Host == "" {
		if ip := m.DstIP.Unmap(); ip.Is6() && ip.As16()[0]&0xe0 == 0x20 {
			return d.prefer, resolver.ErrIPv6Disabled
		}
		return d.prefer, nil
	}
	host := strings.ToLower(strings.TrimSuffix(m.Host, "."))
	if !strings.Contains(host, ".") {
		return d.prefer, nil
	}
	for _, suffix := range []string{"localhost", "lan", "local", "home.arpa"} {
		if host == suffix || strings.HasSuffix(host, "."+suffix) {
			return d.prefer, nil
		}
	}
	return C.IPv4Only, nil
}

// Split DNS can use an ordinary name for a local IPv6-only host. Only
// consult AAAA after a missing A answer, never after a failed TCP connect.
func roxiLocalIPv6(ctx context.Context, host string, err error) (netip.Addr, error) {
	if ctx.Err() != nil || (!errors.Is(err, resolver.ErrIPNotFound) && !errors.Is(err, dialer.ErrorNoIpAddress)) {
		return netip.Addr{}, err
	}
	ips, lookupErr := resolver.LookupIPv6WithResolver(ctx, host, resolver.DirectHostResolver)
	if lookupErr != nil || len(ips) == 0 {
		return netip.Addr{}, err
	}
	for _, ip := range ips {
		if ip.Is6() && !ip.Is4In6() && (ip.IsPrivate() || ip.IsLoopback() || ip.IsLinkLocalUnicast()) {
			return ip, nil
		}
	}
	return netip.Addr{}, resolver.ErrIPv6Disabled
}

// DialContext implements C.ProxyAdapter
func (d *Direct) DialContext(ctx context.Context, metadata *C.Metadata) (C.Conn, error) {
	if err := d.loopBack.CheckConn(metadata); err != nil {
		return nil, err
	}
	prefer, err := d.roxiStack(metadata)
	if err != nil {
		return nil, err
	}
	opts := d.DialOptions()
	if prefer != d.prefer {
		opts = append(opts, dialer.WithOnlySingleStack(true))
	}
	opts = append(opts, dialer.WithResolver(resolver.DirectHostResolver))
	c, err := dialer.DialContext(ctx, "tcp", metadata.RemoteAddress(), opts...)
	if err != nil && prefer != d.prefer {
		ip, lookupErr := roxiLocalIPv6(ctx, metadata.Host, err)
		if lookupErr != nil {
			return nil, lookupErr
		}
		c, err = dialer.DialContext(ctx, "tcp6", netip.AddrPortFrom(ip, metadata.DstPort).String(), d.DialOptions()...)
	}
	if err != nil {
		// Windows can report either WSAENETUNREACH or ConnectEx's
		// ERROR_NETWORK_UNREACHABLE. The route may change after sampling.
		if runtime.GOOS == "windows" && d.Name() == "DIRECT" && metadata.Host == "" &&
			metadata.DNSMode == C.DNSNormal && metadata.DstIP.Unmap().Is6() &&
			(errors.Is(err, syscall.Errno(10051)) || errors.Is(err, syscall.Errno(1231))) {
			return nil, errors.Join(resolver.ErrIPv6Disabled, err)
		}
		return nil, err
	}
	return d.loopBack.NewConn(NewConn(c, d)), nil
}

// ListenPacketContext implements C.ProxyAdapter
func (d *Direct) ListenPacketContext(ctx context.Context, metadata *C.Metadata) (C.PacketConn, error) {
	if err := d.loopBack.CheckPacketConn(metadata); err != nil {
		return nil, err
	}
	if err := d.ResolveUDP(ctx, metadata); err != nil {
		return nil, err
	}
	packetDialer := dialer.NewDialer(d.DialOptions()...)
	pc, err := packetDialer.ListenPacket(ctx, "udp", "", metadata.AddrPort())
	if err != nil {
		return nil, err
	}
	if runtime.GOOS == "darwin" || runtime.GOOS == "ios" {
		// The outbound socket listens on a wildcard address, so it also receives datagrams sent to
		// local addresses such as the TUN address. If it gets the session's source port (macOS picks
		// IPv6 ephemeral ports without checking IPv4 sockets), then once the client closes, packets
		// written back to it reach this socket and get relayed back forever (#3302, #3349).
		// Keep the colliding socket open while listening again, so the kernel cannot reuse the same port.
		if addr, ok := pc.LocalAddr().(interface{ AddrPort() netip.AddrPort }); ok && addr.AddrPort().Port() == metadata.SrcPort {
			conflict := pc
			defer conflict.Close()
			if pc, err = packetDialer.ListenPacket(ctx, "udp", "", metadata.AddrPort()); err != nil {
				return nil, err
			}
		}
	}
	return d.loopBack.NewPacketConn(NewPacketConn(pc, d)), nil
}

func (d *Direct) ResolveUDP(ctx context.Context, metadata *C.Metadata) error {
	prefer, err := d.roxiStack(metadata)
	if err != nil {
		return err
	}
	dst := metadata.DstIP.Unmap()
	needsIPv4 := prefer != d.prefer && dst.Is6() && dst.As16()[0]&0xe0 == 0x20
	if metadata.Host != "" && (needsIPv4 || !metadata.Resolved() || resolver.DirectHostResolver != resolver.DefaultResolver) {
		ip, err := resolveIPWithResolver(ctx, metadata.Host, prefer, resolver.DirectHostResolver)
		if err != nil && prefer != d.prefer {
			ip, err = roxiLocalIPv6(ctx, metadata.Host, err)
		}
		if err != nil {
			return fmt.Errorf("can't resolve ip: %w", err)
		}
		metadata.DstIP = ip
	}
	return nil
}

func (d *Direct) IsL3Protocol(metadata *C.Metadata) bool {
	return true // tell DNSDialer don't send domain to DialContext, avoid lookback to DefaultResolver
}

func NewDirectWithOption(option DirectOption) *Direct {
	return &Direct{
		Base: NewBase(BaseOption{
			Name:         option.Name,
			Type:         C.Direct,
			ProviderName: option.ProviderName,
			UDP:          true,
			TFO:          option.TFO,
			MPTCP:        option.MPTCP,
			Interface:    option.Interface,
			RoutingMark:  option.RoutingMark,
			Prefer:       option.IPVersion,
		}),
		loopBack: loopback.NewDetector(),
	}
}

func NewDirect() *Direct {
	return &Direct{
		Base: NewBase(BaseOption{
			Name:   "DIRECT",
			Type:   C.Direct,
			UDP:    true,
			Prefer: C.DualStack,
		}),
		loopBack: loopback.NewDetector(),
	}
}

func NewCompatible() *Direct {
	return &Direct{
		Base: NewBase(BaseOption{
			Name:   "COMPATIBLE",
			Type:   C.Compatible,
			UDP:    true,
			Prefer: C.DualStack,
		}),
		loopBack: loopback.NewDetector(),
	}
}
