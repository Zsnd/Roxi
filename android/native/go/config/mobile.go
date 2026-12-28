package config

import (
	C "github.com/metacubex/mihomo/constant"
	P "github.com/metacubex/mihomo/constant/provider"
)

// ParseMobileRules deliberately avoids ParseRawConfig's temporary global changes.
// The caller has already prepared the eight immutable local providers.
func ParseMobileRules(lines []string, proxies map[string]C.Proxy, providers map[string]P.RuleProvider) ([]C.Rule, error) {
	return parseRules(lines, proxies, providers, nil, "rules")
}
