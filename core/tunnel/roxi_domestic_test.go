package tunnel

import (
	"context"
	"net"
	"net/netip"
	"slices"
	"testing"
	"time"

	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/rules/common"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

// The test resolver supplies answers only for the synthetic destination and
// HY2 relay. Both outbound adapters terminate at in-memory pipes.
type domesticResolver struct {
	resolver.Resolver
	answer func(context.Context) []netip.Addr
	node   netip.Addr
}

func (r domesticResolver) Invalid() bool { return true }
func (r domesticResolver) LookupIP(ctx context.Context, host string) ([]netip.Addr, error) {
	if host == "node.domain.net" {
		if r.node.IsValid() {
			return []netip.Addr{r.node}, nil
		}
		return []netip.Addr{netip.MustParseAddr("8.8.8.7")}, nil
	}
	if host != "download.example.com" {
		return nil, resolver.ErrIPNotFound
	}
	return r.answer(ctx), ctx.Err()
}

type domesticProxy struct {
	pipeProxy
	dial func(context.Context, *C.Metadata) error
}

func (p domesticProxy) DialContext(ctx context.Context, m *C.Metadata) (C.Conn, error) {
	if err := p.dial(ctx, m); err != nil {
		return nil, err
	}
	return p.pipeProxy.DialContext(ctx, m)
}

func domesticSetup(t *testing.T, lookup func(context.Context) []netip.Addr) (*C.Metadata, uint64, chan string) {
	t.Helper()
	m, _, gen := flowSetup(t, "observe")
	was, direct, node, v6 := Status(), resolver.DirectHostResolver, resolver.ProxyServerHostResolver, resolver.DisableIPv6
	t.Cleanup(func() {
		status.Store(was)
		resolver.DirectHostResolver, resolver.ProxyServerHostResolver, resolver.DisableIPv6 = direct, node, v6
	})
	OnRunning()
	dns := domesticResolver{answer: lookup}
	resolver.DirectHostResolver, resolver.ProxyServerHostResolver, resolver.DisableIPv6 = dns, dns, false
	cn, err := common.NewIPCIDR("8.8.8.0/24", "DIRECT", common.WithIPCIDRNoResolve(true))
	if err != nil {
		t.Fatal(err)
	}
	rules = append([]C.Rule{flowRemoteRule{cn, "cn-ip"}}, rules...)
	sent := make(chan string, 4)
	for name, p := range proxies {
		proxies[name] = pipeProxy{p.(flowProxy), sent}
	}
	if !ApplyRoxiAutomatic(gen+1, nil) {
		t.Fatal("automatic")
	}
	return m, gen + 1, sent
}

func domesticRelay(t *testing.T, m *C.Metadata, sent chan string, want string) {
	t.Helper()
	domesticRelayRule(t, m, sent, want, "RuleSet", "cn-ip")
}

func domesticRelayRule(t *testing.T, m *C.Metadata, sent chan string, want, kind, payload string) {
	t.Helper()
	client, server := net.Pipe()
	defer client.Close()
	client.SetDeadline(time.Now().Add(3 * time.Second))
	done := make(chan struct{})
	go func() { defer close(done); Tunnel.HandleTCPConn(server, m) }()
	if _, err := client.Write([]byte{6}); err != nil {
		t.Fatal(err)
	}
	select {
	case got := <-sent:
		if got != want {
			t.Fatalf("got %s, want %s", got, want)
		}
	case <-time.After(3 * time.Second):
		t.Fatal("no delivery")
	}
	if want == "DIRECT" {
		matched := false
		statistic.DefaultManager.Range(func(c statistic.Tracker) bool {
			i := c.Info()
			if i.Metadata.Host == m.Host && i.Rule == kind && i.RulePayload == payload && i.Chain.Last() == "DIRECT" {
				matched = true
			}
			return true
		})
		if !matched {
			t.Errorf("missing direct attribution to %s %s", kind, payload)
		}
	}
	client.Close()
	select {
	case <-done:
	case <-time.After(3 * time.Second):
		t.Fatal("relay did not close")
	}
	if len(sent) != 0 {
		t.Fatal("request replayed")
	}
}

func TestRoxiDomesticUsesFirstMatchingCIDRForEachAddress(t *testing.T) {
	for _, tc := range []struct {
		name                string
		ips                 []string
		want, kind, payload string
	}{
		{"manual in domestic range", []string{"8.8.8.8"}, "DIRECT", "IPCIDR", "8.8.8.8/32"},
		{"manual IPv6", []string{"2606:4700:4700::1111"}, "DIRECT", "IPCIDR", "2606:4700:4700::/48"},
		{"manual then domestic", []string{"8.8.8.8", "8.8.8.9"}, "DIRECT", "IPCIDR", "8.8.8.8/32"},
		{"domestic then manual", []string{"8.8.8.9", "8.8.8.8"}, "DIRECT", "RuleSet", "cn-ip"},
		{"conflicting manual", []string{"8.8.8.8", "8.8.8.6"}, "HY2", "", ""},
		{"unclassified", []string{"8.8.8.8", "9.9.9.9"}, "HY2", "", ""},
		{"private", []string{"8.8.8.8", "10.0.0.1"}, "HY2", "", ""},
		{"relay", []string{"8.8.8.8", "8.8.8.7"}, "HY2", "", ""},
	} {
		t.Run(tc.name, func(t *testing.T) {
			m, _, sent := domesticSetup(t, func(context.Context) []netip.Addr {
				var ips []netip.Addr
				for _, s := range tc.ips {
					ips = append(ips, netip.MustParseAddr(s))
				}
				return ips
			})
			var manual []C.Rule
			for _, r := range [][2]string{
				{"8.8.8.8/32", "DIRECT"},
				{"8.8.8.7/32", "DIRECT"},
				{"8.8.8.6/32", "HY2"},
				{"2606:4700:4700::/48", "DIRECT"},
				{"2606:4700::/32", "HY2"},
				{"10.0.0.0/8", "DIRECT"},
			} {
				ip, err := common.NewIPCIDR(r[0], r[1], common.WithIPCIDRNoResolve(true))
				if err != nil {
					t.Fatal(err)
				}
				manual = append(manual, ip)
			}
			rules = append(manual, rules...)
			domesticRelayRule(t, m, sent, tc.want, tc.kind, tc.payload)
			if len(RoxiSnapshot().States) != 0 {
				t.Error("fixed routing must not schedule a probe")
			}
		})
	}
}

func TestRoxiDomesticIPv4Only(t *testing.T) {
	defer SetRoxiDirectIPv4Only(RoxiDirectIPv4Only())
	SetRoxiDirectIPv4Only(true)
	v6 := netip.MustParseAddr("2606:4700:4700::1111")
	v4 := netip.MustParseAddr("8.8.8.9")
	for _, tc := range []struct {
		name   string
		ips    []netip.Addr
		v6Rule string
		node   netip.Addr
		want   string
	}{
		{"IPv6 first", []netip.Addr{v6, v4, netip.MustParseAddr("8.8.8.8")}, "DIRECT", netip.Addr{}, "DIRECT"},
		{"IPv6 only", []netip.Addr{v6}, "DIRECT", netip.Addr{}, "HY2"},
		{"conflict", []netip.Addr{v4, v6}, "HY2", netip.Addr{}, "HY2"},
		{"relay", []netip.Addr{v6, v4}, "DIRECT", v6, "HY2"},
	} {
		t.Run(tc.name, func(t *testing.T) {
			cached := slices.Clone(tc.ips)
			m, _, sent := domesticSetup(t, func(context.Context) []netip.Addr { return cached })
			if tc.node.IsValid() {
				resolver.ProxyServerHostResolver = domesticResolver{node: tc.node}
			}
			r, err := common.NewIPCIDR("2606:4700:4700::/48", tc.v6Rule, common.WithIPCIDRNoResolve(true))
			if err != nil {
				t.Fatal(err)
			}
			rules = append([]C.Rule{r}, rules...)
			domesticRelay(t, m, sent, tc.want)
			if !slices.Equal(cached, tc.ips) {
				t.Fatal("changed cached DNS answer order")
			}
			if tc.want == "DIRECT" && m.DstIP != v4 {
				t.Errorf("selected %s, want first IPv4 %s", m.DstIP, v4)
			}
			if tc.want == "HY2" && m.DstIP.IsValid() {
				t.Fatal("fallback lost the original domain")
			}
		})
	}
}

func TestRoxiDomesticFirstConnection(t *testing.T) {
	ip := netip.MustParseAddr("8.8.8.8")
	m, _, sent := domesticSetup(t, func(context.Context) []netip.Addr {
		return []netip.Addr{ip, netip.MustParseAddr("8.8.8.9")}
	})
	proxies["DIRECT"] = domesticProxy{proxies["DIRECT"].(pipeProxy), func(_ context.Context, target *C.Metadata) error {
		if target.Host != "" || target.DstIP != ip || target.DstPort != 443 {
			t.Error("DIRECT must use the actual validated address")
		}
		return nil
	}}
	domesticRelay(t, m, sent, "DIRECT")
	if s := RoxiSnapshot(); len(s.States) != 0 || len(s.Samples) != 0 {
		t.Error("classified target still eligible for adaptive probes")
	}
}

func TestRoxiDomesticHTTP(t *testing.T) {
	m, _, sent := domesticSetup(t, func(context.Context) []netip.Addr {
		return []netip.Addr{netip.MustParseAddr("8.8.8.8")}
	})
	m.Type, m.DstPort = C.TUN, 80
	domesticRelay(t, m, sent, "DIRECT")
}

func TestRoxiDomesticLateDialCannotSurviveRevocation(t *testing.T) {
	m, gen, sent := domesticSetup(t, func(context.Context) []netip.Addr {
		return []netip.Addr{netip.MustParseAddr("8.8.8.8")}
	})
	called := false
	proxies["DIRECT"] = domesticProxy{proxies["DIRECT"].(pipeProxy), func(ctx context.Context, target *C.Metadata) error {
		called = true
		if !ApplyRoxiChoices(gen+1, nil) || ctx.Err() == nil {
			t.Error("revocation did not cancel dial")
		}
		return nil
	}}
	domesticRelay(t, m, sent, "HY2")
	if !called {
		t.Fatal("no direct attempt")
	}
}

func TestRoxiDomesticDialFailure(t *testing.T) {
	m, _, sent := domesticSetup(t, func(context.Context) []netip.Addr {
		return []netip.Addr{netip.MustParseAddr("8.8.8.8")}
	})
	attempts := 0
	proxies["DIRECT"] = domesticProxy{proxies["DIRECT"].(pipeProxy), func(context.Context, *C.Metadata) error {
		attempts++
		return context.DeadlineExceeded
	}}
	domesticRelay(t, m, sent, "HY2")
	if attempts != 1 || m.DstIP.IsValid() || len(RoxiSnapshot().States) != 0 {
		t.Fatal("failed direct attempt must preserve the original domain and bypass learning", attempts)
	}
}

func TestRoxiDomesticRequiresUnanimousAnswersAndNoOverride(t *testing.T) {
	for _, bad := range []string{"10.0.0.1", "9.9.9.9", "8.8.8.7", "8.8.8.6", "198.18.0.1"} {
		t.Run(bad, func(t *testing.T) {
			m, _, sent := domesticSetup(t, func(context.Context) []netip.Addr {
				return []netip.Addr{netip.MustParseAddr("8.8.8.8"), netip.MustParseAddr(bad)}
			})
			manual, _ := common.NewIPCIDR("8.8.8.6/32", "HY2", common.WithIPCIDRNoResolve(true))
			rules = append([]C.Rule{manual}, rules...)
			domesticRelay(t, m, sent, "HY2")
			if len(RoxiSnapshot().States) != 0 {
				t.Error("blocked address must not remain queued for an adaptive probe")
			}
		})
	}
}

func TestRoxiDomesticOtherPublicTargetsRemainAdaptive(t *testing.T) {
	m, _, sent := domesticSetup(t, func(context.Context) []netip.Addr {
		return []netip.Addr{netip.MustParseAddr("9.9.9.9")}
	})
	domesticRelay(t, m, sent, "HY2")
	if s := RoxiSnapshot(); len(s.States) != 1 || s.States[0].ConnectionID == "" {
		t.Fatal("unclassified public address lost its actual connection")
	}
}

func TestRoxiDomesticRetainsPendingFailure(t *testing.T) {
	m, _, sent := domesticSetup(t, func(context.Context) []netip.Addr {
		return []netip.Addr{netip.MustParseAddr("8.8.8.8")}
	})
	f := flowMatch(t, m, "HY2")
	f.entry.failed = true // The controller has not yet observed the change.
	f.release()
	domesticRelay(t, m, sent, "DIRECT")
	if s := RoxiSnapshot(); len(s.States) != 1 || !s.States[0].Failed {
		t.Fatal("the controller would restore an obsolete cached choice")
	}
}

func TestRoxiDomesticOnlyWhenAutomaticAndUnmatched(t *testing.T) {
	m, gen, sent := domesticSetup(t, func(context.Context) []netip.Addr {
		t.Error("unexpected direct DNS lookup")
		return []netip.Addr{netip.MustParseAddr("8.8.8.8")}
	})
	before := rules
	rules = append([]C.Rule{common.NewDomain(m.Host, "HY2")}, rules...)
	domesticRelay(t, m.Clone(), sent, "HY2")
	rules = before
	if !ApplyRoxiChoices(gen+1, nil) {
		t.Fatal("stop")
	}
	domesticRelay(t, m.Clone(), sent, "HY2")
}

func TestRoxiDomesticDNSRevocation(t *testing.T) {
	entered := make(chan struct{})
	m, gen, sent := domesticSetup(t, func(ctx context.Context) []netip.Addr {
		close(entered)
		<-ctx.Done()
		return []netip.Addr{netip.MustParseAddr("8.8.8.8")}
	})
	revoked := make(chan bool, 1)
	go func() {
		select {
		case <-entered:
			revoked <- ApplyRoxiChoices(gen+1, nil)
		case <-time.After(time.Second):
			revoked <- false
		}
	}()
	domesticRelay(t, m, sent, "HY2")
	if !<-revoked {
		t.Fatal("lookup was not revocable")
	}
}

func TestRoxiDomesticDNSBudget(t *testing.T) {
	m, _, sent := domesticSetup(t, func(ctx context.Context) []netip.Addr {
		<-ctx.Done()
		return nil
	})
	start := time.Now()
	domesticRelay(t, m, sent, "HY2")
	if time.Since(start) > time.Second {
		t.Fatal("resolver stalled the original route")
	}
}
