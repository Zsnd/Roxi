package tunnel

import (
	_ "embed"
	"net"
	"strings"

	C "github.com/metacubex/mihomo/constant"
	P "github.com/metacubex/mihomo/constant/provider"
)

// Windows evaluates the very same fixtures on converted, staged lists.
//
//go:embed roxi_targets.csv
var roxiTargets string

var roxiDomainProviders = [...]string{"google", "cn-domain", "microsoft-cn", "apple-cn", "gfw", "openai", "github"}

// ValidateRoxiDomains tests a candidate snapshot, never the running rules.
// Only named domain providers participate: manual overrides, adaptive choices
// and the no-resolve IP list must not change acceptance of a fetched snapshot.
func ValidateRoxiDomains(matches func(name, host string) bool) bool {
	for _, line := range strings.Split(strings.TrimSpace(roxiTargets), "\n") {
		host, want, ok := strings.Cut(strings.TrimSpace(line), ",")
		if !ok || host == "" || want == "" {
			return false
		}
		got := ""
		for _, name := range roxiDomainProviders {
			if matches(name, host) {
				got = name
				break
			}
		}
		if got != want && (host == "services.googleapis.cn" || got == "" || roxiDomainExit(got) != roxiDomainExit(want)) {
			return false
		}
	}
	return roxiTargets != ""
}

func roxiDomainExit(provider string) string {
	switch provider {
	case "cn-domain", "microsoft-cn", "apple-cn":
		return "DIRECT"
	case "google", "gfw", "openai", "github":
		return "HY2"
	default:
		return ""
	}
}

type RoxiPreview struct {
	Matches  []string `json:"matches"`
	Exit     string   `json:"exit"`
	Adaptive bool     `json:"adaptive"`
}

// PreviewRoxiDomain evaluates only domain rules against a synthetic HTTPS host.
// No name resolution, process lookup, logging, hit counters or route learning.
func PreviewRoxiDomain(raw string) (RoxiPreview, bool) {
	host := roxiHost(raw)
	if !validRoxiLabelSequence(host) {
		return RoxiPreview{}, false
	}
	configMux.RLock()
	defer configMux.RUnlock()
	if mode != Rule {
		return RoxiPreview{}, false
	}
	metadata := &C.Metadata{Host: host, NetWork: C.TCP, DstPort: 443}
	result := RoxiPreview{}
	for _, rule := range rules {
		if wrapper, ok := rule.(C.RuleWrapper); ok {
			if wrapper.IsDisabled() {
				continue
			}
			rule = wrapper.Unwrap()
		}
		var kind string
		switch rule.RuleType() {
		case C.Domain:
			kind = "DOMAIN"
		case C.DomainWildcard:
			kind = "DOMAIN-WILDCARD"
		case C.DomainSuffix:
			kind = "DOMAIN-SUFFIX"
		case C.RuleSet:
			// Skip IP and classical providers, which can consult DNS or processes.
			list := ruleProviders[rule.Payload()]
			if list == nil || list.Behavior() != P.Domain {
				continue
			}
			kind = "RULE-SET"
		case C.MATCH:
			if len(result.Matches) == 0 {
				result.Exit = rule.Adapter()
				result.Matches = []string{"MATCH," + result.Exit}
				if rx.active.Load() && roxiEnabled() && validRoxiDomain(host) {
					node, _, err := net.SplitHostPort(proxies["HY2"].Addr())
					result.Adaptive = err == nil && host != roxiHost(node)
				}
			}
			return result, true
		default:
			continue
		}
		if hit, exit := rule.Match(metadata, C.RuleMatchHelper{}); hit {
			if len(result.Matches) == 0 {
				result.Exit = exit
			}
			result.Matches = append(result.Matches, kind+","+rule.Payload()+","+exit)
		}
	}
	return result, len(result.Matches) != 0
}
