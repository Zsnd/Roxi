package main

import (
	"context"
	"encoding/json"
	"io"
	"net"
	"net/netip"
	"strings"
	"sync/atomic"

	"github.com/metacubex/mihomo/component/resolver"
	"github.com/metacubex/mihomo/config"
	P "github.com/metacubex/mihomo/constant/provider"
	"github.com/metacubex/mihomo/dns"
	"github.com/metacubex/mihomo/rules"
	"github.com/metacubex/mihomo/rules/bundle"
	"github.com/metacubex/mihomo/rules/provider"
	"github.com/metacubex/mihomo/tunnel"
	D "github.com/miekg/dns"
)

// A rule change must not run the full config parser, change the active proxy,
// or publish a partial provider map. The last good snapshot remains usable.
func updateRules(payload string) (ok bool) {
	service.Lock()
	defer service.Unlock()
	defer func() {
		if recover() != nil {
			ok = false
		}
	}()
	var input struct {
		Lines     []string                  `json:"rules"`
		Providers map[string]map[string]any `json:"rule-providers"`
	}
	if service.server == nil || len(tunnel.RuleProviders()) != len(ruleFiles) ||
		json.Unmarshal([]byte(payload), &input) != nil || len(input.Providers) != len(ruleFiles) ||
		!validProviders(input.Providers, service.home) || len(input.Lines) <= len(ruleFiles) ||
		input.Lines[len(input.Lines)-1] != "MATCH,HY2" {
		return false
	}
	// Rebuild only the app's supported local policy. In particular, never
	// trigger geo-data downloads by accepting other Mihomo rule types.
	// A hot update may change manual rules and provider contents but must
	// never remove or reorder the bundled providers or change their exits.
	old := tunnel.Rules()
	if len(old) <= len(ruleFiles) {
		return false
	}
	first := len(input.Lines) - len(ruleFiles) - 1
	for i, line := range input.Lines[:len(input.Lines)-1] {
		if i >= first {
			r := old[len(old)-len(input.Lines)+i]
			want := "RULE-SET," + r.Payload() + "," + r.Adapter()
			if r.Payload() == "cn-ip" {
				want += ",no-resolve"
			}
			if line != want {
				return false
			}
			continue
		}
		kind, _, _ := strings.Cut(line, ",")
		switch kind {
		case "DOMAIN", "DOMAIN-SUFFIX", "DOMAIN-WILDCARD", "IP-CIDR", "IP-CIDR6", "PROCESS-NAME":
		default:
			return false
		}
	}
	prepared := make(map[string]P.RuleProvider, len(input.Providers))
	defer func() {
		// Before the swap this releases a failed candidate. After it, the
		// old file watchers can be retired without closing user connections.
		for _, rp := range prepared {
			if closer, ok := rp.(io.Closer); ok {
				_ = closer.Close()
			}
		}
	}()
	for name, params := range input.Providers {
		rp, err := provider.ParseRuleProvider(name, params, rules.ParseRule, bundle.MakeBundleFile)
		if err != nil {
			return false
		}
		prepared[name] = rp
		if rp.Initial() != nil || rp.Count() == 0 {
			return false
		}
	}
	parsed, err := config.ParseMobileRules(input.Lines, tunnel.Proxies(), prepared)
	if err != nil {
		return false
	}
	_, _, prepared = tunnel.UpdateRules(parsed, nil, prepared)
	return true
}

// Install permanent indirections before attaching the TUN. A single atomic
// pointer covers regular, direct and node lookups. Existing queries finish
// with their original resolver, while the fake address mapping is unchanged.
type mobileDNS struct {
	cfg     *config.DNS
	direct  bool
	current atomic.Pointer[[3]resolver.Resolver]
}
type lookup struct {
	owner *mobileDNS
	slot  int
}

func (l lookup) get() resolver.Resolver { return l.owner.current.Load()[l.slot] }
func (l lookup) LookupIP(c context.Context, h string) ([]netip.Addr, error) {
	return l.get().LookupIP(c, h)
}
func (l lookup) LookupIPv4(c context.Context, h string) ([]netip.Addr, error) {
	return l.get().LookupIPv4(c, h)
}
func (l lookup) LookupIPv6(c context.Context, h string) ([]netip.Addr, error) {
	return l.get().LookupIPv6(c, h)
}
func (l lookup) ResolveECH(c context.Context, h string) ([]byte, error) {
	return l.get().ResolveECH(c, h)
}
func (l lookup) ExchangeContext(c context.Context, m *D.Msg) (*D.Msg, error) {
	return l.get().ExchangeContext(c, m)
}
func (l lookup) Invalid() bool    { return l.get().Invalid() }
func (l lookup) ClearCache()      { l.get().ClearCache() }
func (l lookup) ResetConnection() { l.get().ResetConnection() }

func attachDNS(cfg *config.DNS, direct bool) *mobileDNS {
	mapper, ok := resolver.DefaultHostMapper.(*dns.ResolverEnhancer)
	if !cfg.Enable || !ok || resolver.DefaultResolver == nil {
		return nil
	}
	current := &mobileDNS{cfg: cfg, direct: direct}
	current.current.Store(&[3]resolver.Resolver{resolver.DefaultResolver, resolver.DirectHostResolver, resolver.ProxyServerHostResolver})
	resolver.DefaultResolver = lookup{current, 0}
	resolver.DirectHostResolver = lookup{current, 1}
	resolver.ProxyServerHostResolver = lookup{current, 2}
	resolver.DefaultService = dns.NewService(resolver.DefaultResolver, mapper)
	return current
}

func updateDNS(payload string) (ok bool) {
	service.Lock()
	defer service.Unlock()
	defer func() {
		if recover() != nil {
			ok = false
		}
	}()
	engine := service.dns
	var servers []string
	if service.server == nil || engine == nil || json.Unmarshal([]byte(payload), &servers) != nil || len(servers) == 0 || len(servers) > 32 {
		return false
	}
	var physical []dns.NameServer
	for _, server := range servers {
		addr, err := netip.ParseAddr(server)
		if err != nil || addr.Zone() != "" || addr.IsUnspecified() || addr.IsMulticast() ||
			engine.cfg.FakeIPRange.Contains(addr.Unmap()) || engine.cfg.FakeIPRange6.Contains(addr) {
			return false
		}
		physical = append(physical, dns.NameServer{Addr: net.JoinHostPort(addr.String(), "53")})
	}
	c := engine.cfg
	main := c.NameServer
	if engine.direct {
		main = physical
	}
	policies := append([]dns.Policy(nil), c.NameServerPolicy...)
	// Policy.config only creates physical DNS policies for local suffixes.
	for i := range policies {
		policies[i].NameServers = physical
	}
	next := dns.NewResolver(dns.Config{
		Main: main, Default: physical, ProxyServer: physical, DirectServer: physical,
		Policy: policies, IPv6: c.IPv6, IPv6Timeout: c.IPv6Timeout,
		CacheAlgorithm: c.CacheAlgorithm, CacheMaxSize: c.CacheMaxSize,
		DirectFollowPolicy: c.DirectFollowPolicy,
	})
	if !next.Invalid() || !next.DirectResolver.Invalid() || !next.ProxyResolver.Invalid() {
		return false
	}
	stopBackupLocked()
	tunnel.RevokeMobileRoutes()
	engine.current.Store(&[3]resolver.Resolver{next, next.DirectResolver, next.ProxyResolver})
	return true
}

func suspendAdaptive() {
	service.Lock()
	defer service.Unlock()
	if service.server != nil {
		tunnel.RevokeMobileRoutes()
	}
}
