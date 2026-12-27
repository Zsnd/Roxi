package tunnel

import (
	"context"
	"net"
	"net/netip"
	"slices"
	"time"

	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
)

// The ordinary rule loop deliberately does not resolve names. Only an
// unmatched automatic flow may consult the direct resolver. A burst of
// unrelated lookups must never queue subsequent requests behind slow DNS.
var roxiDomesticSlots = make(chan struct{}, 8)

// Check each public answer in rule order, including manual CIDRs before
// cn-ip. Only a unanimous DIRECT decision can authorize a direct dial.
// Return the original rule for conflicts so a probe cannot override them.
func (f *roxiFlow) domesticRule(ips []netip.Addr, selected int) (C.Proxy, C.Rule) {
	configMux.RLock()
	defer configMux.RUnlock()
	if len(ips) > 64 || !roxiEnabled() {
		return nil, f.Rule
	}
	var matched C.Rule
	unclassified := false
	for i, ip := range ips {
		if !RoxiPublic(ip) {
			return nil, f.Rule
		}
		m := &C.Metadata{DstIP: ip.Unmap()}
		covered := false
		for _, r := range rules {
			if r.RuleType() != C.IPCIDR && !(r.RuleType() == C.RuleSet && r.Payload() == "cn-ip") {
				continue
			}
			// Do not count each candidate address as a live rule hit.
			if w, ok := r.(C.RuleWrapper); ok {
				if w.IsDisabled() {
					continue
				}
				r = w.Unwrap()
			}
			if hit, exit := r.Match(m, C.RuleMatchHelper{}); hit {
				if exit != "DIRECT" {
					return nil, f.Rule
				}
				// Preserve any hit for conflict detection, but attribute a
				// successful dial to the selected address's rule.
				if matched == nil || i == selected {
					matched = r
				}
				covered = true
				break
			}
		}
		unclassified = unclassified || !covered
	}
	if matched == nil {
		return nil, nil
	}
	if unclassified {
		return nil, f.Rule
	}
	return proxies["DIRECT"], matched
}

// A non-nil rule consumes the adaptive flow, including on pre-write dial
// failure. In that case the caller sends the untouched request through HY2.
func (f *roxiFlow) dialDomestic(m *C.Metadata) (C.Conn, C.Rule) {
	if f.direct || f.entry.slot == 0 || f.entry.ctx.Err() != nil || m.Host == "" ||
		m.DstIP.IsValid() || (m.DstPort != 443 && m.DstPort != 80) {
		return nil, nil
	}
	select {
	case roxiDomesticSlots <- struct{}{}:
		defer func() { <-roxiDomesticSlots }()
	default:
		return nil, nil
	}
	lookup, cancel := context.WithTimeout(f.entry.ctx, 300*time.Millisecond)
	defer cancel()
	ips, err := resolver.LookupIPWithResolver(lookup, roxiHost(m.Host), resolver.DirectHostResolver)
	if err != nil || lookup.Err() != nil {
		return nil, nil
	}
	// Select without filtering or reordering the resolver's answers.
	// Every address still has to pass the rule and relay checks.
	selected := 0
	if RoxiDirectIPv4Only() {
		selected = slices.IndexFunc(ips, func(ip netip.Addr) bool { return ip.Unmap().Is4() })
		if selected < 0 {
			return nil, f.Rule
		}
	}
	direct, rule := f.domesticRule(ips, selected)
	if direct == nil {
		return nil, rule
	}
	node, _, err := net.SplitHostPort(f.original.Addr())
	if err != nil || lookup.Err() != nil {
		return nil, f.Rule
	}
	nodes, err := resolver.LookupIPWithResolver(lookup, node, resolver.ProxyServerHostResolver)
	if err != nil || len(nodes) == 0 || lookup.Err() != nil {
		return nil, f.Rule
	}
	for _, addr := range ips {
		for _, n := range nodes {
			if n.Unmap() == addr.Unmap() {
				return nil, f.Rule
			}
		}
	}
	target := m.Clone()
	target.Host, target.SniffHost, target.DstIP = "", "", ips[selected].Unmap()
	ctx, stop := context.WithTimeout(f.entry.ctx, time.Second)
	defer stop()
	conn, err := direct.DialContext(ctx, target)
	if err != nil || conn == nil || ctx.Err() != nil {
		if conn != nil {
			conn.Close()
		}
		return nil, f.Rule
	}
	m.DstIP = target.DstIP
	return conn, rule
}

// A successful classification must not leave an empty assessment waiting
// for a probe, or cancel another concurrent flow for this application.
func (f *roxiFlow) releaseDomestic() {
	f.release()
	rx.Lock()
	defer rx.Unlock()
	if e := rx.entries[f.key]; e == f.entry && e.idle() && !e.failed && e.recent == nil && !e.pin.IsValid() {
		dropRoxi(f.key)
	}
}
