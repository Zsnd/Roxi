package tunnel

import (
	"os"
	"path/filepath"
	"reflect"
	"strings"
	"testing"

	"github.com/metacubex/mihomo/component/resource"
	C "github.com/metacubex/mihomo/constant"
	P "github.com/metacubex/mihomo/constant/provider"
	"github.com/metacubex/mihomo/rules/common"
	"github.com/metacubex/mihomo/rules/provider"
	"github.com/metacubex/mihomo/rules/wrapper"
)

func TestRoxiPreviewOrderAndCounters(t *testing.T) {
	flowSetup(t, "observe")
	provider.SetTunnel(Tunnel)
	sets := map[string]P.RuleProvider{
		"google":    provider.NewInlineProvider("google", P.Domain, []string{"+.googleapis.cn"}, nil),
		"cn-domain": provider.NewInlineProvider("cn-domain", P.Domain, []string{"+.cn"}, nil),
		"cn-ip":     provider.NewInlineProvider("cn-ip", P.IPCIDR, []string{"0.0.0.0/0"}, nil),
	}
	manual := wrapper.NewRuleWrapper(common.NewDomain("services.googleapis.cn", "DIRECT"))
	wildcard, err := common.NewDomainWildcard("*.googleapis.cn", "HY2")
	if err != nil {
		t.Fatal(err)
	}
	chain := []C.Rule{manual, wildcard, common.NewDomainSuffix("googleapis.cn", "DIRECT")}
	for _, name := range []string{"google", "cn-domain", "cn-ip"} {
		r, err := provider.NewRuleSet(name, roxiDomainExit(name), false, false)
		if err != nil {
			t.Fatal(err)
		}
		chain = append(chain, wrapper.NewRuleWrapper(r))
	}
	chain = append(chain, common.NewMatch("HY2"))
	UpdateRules(chain, nil, sets)
	if !ApplyRoxiAutomatic(RoxiSnapshot().Generation+1, nil) {
		t.Fatal("enable automatic")
	}
	before := RoxiSnapshot()
	want := []string{
		"DOMAIN,services.googleapis.cn,DIRECT", "DOMAIN-WILDCARD,*.googleapis.cn,HY2",
		"DOMAIN-SUFFIX,googleapis.cn,DIRECT", "RULE-SET,google,HY2", "RULE-SET,cn-domain,DIRECT",
	}
	check := func(host, exit string, adaptive bool, hits []string) {
		t.Helper()
		got, ok := PreviewRoxiDomain(host)
		if !ok || got.Exit != exit || got.Adaptive != adaptive || !reflect.DeepEqual(got.Matches, hits) {
			t.Fatalf("preview %q = %+v, want %s/%v/%v", host, got, exit, adaptive, hits)
		}
	}
	check("Services.GoogleApis.Cn.", "DIRECT", false, want)
	manual.SetDisabled(true)
	check("services.googleapis.cn", "HY2", false, want[1:])
	check("elsewhere.domain.net", "HY2", true, []string{"MATCH,HY2"})
	check("node.domain.net", "HY2", false, []string{"MATCH,HY2"})
	check("localhost", "HY2", false, []string{"MATCH,HY2"})
	for _, raw := range []string{"", "https://a.com", "a.com:443", "*.cn", "a..com", "127.0.0.1", "::1", strings.Repeat("a", 64) + ".net"} {
		if _, ok := PreviewRoxiDomain(raw); ok {
			t.Fatalf("accepted %q", raw)
		}
	}
	if !reflect.DeepEqual(before, RoxiSnapshot()) {
		t.Fatal("preview changed adaptive state")
	}
	for _, r := range chain {
		if w, ok := r.(C.RuleWrapper); ok && w.HitCount()+w.MissCount() != 0 {
			t.Fatal("preview changed match counters")
		}
	}
	for _, exit := range []string{"HY2", "DIRECT"} {
		UpdateRules([]C.Rule{common.NewMatch(exit)}, nil, nil)
		check("services.googleapis.cn", exit, false, []string{"MATCH," + exit})
	}
}

func TestRoxiCandidateValidation(t *testing.T) {
	candidate := make(map[string]string)
	for _, line := range strings.Split(strings.TrimSpace(roxiTargets), "\n") {
		host, name, _ := strings.Cut(strings.TrimSpace(line), ",")
		candidate[host] = name
	}
	valid := func() bool {
		return ValidateRoxiDomains(func(name, host string) bool { return candidate[host] == name })
	}
	candidate["github.com"] = "github"
	candidate["api.openai.com"] = "openai"
	if !valid() {
		t.Fatal("same-exit moves rejected")
	}
	for _, change := range [][2]string{
		{"services.googleapis.cn", "gfw"},
		{"redirector.xn--ngstr-lra8j.com", "cn-domain"},
		{"api.bilibili.com", "google"},
		{"chatgpt.com", ""},
	} {
		old := candidate[change[0]]
		candidate[change[0]] = change[1]
		if valid() {
			t.Fatal("bad snapshot accepted", change)
		}
		candidate[change[0]] = old
	}
}

// CI supplies the immutable bundled providers; release tests pin exact
// first matches while runtime validation allows equivalent provider moves.
func TestRoxiMRSDomains(t *testing.T) {
	dir := os.Getenv("ROXI_TEST_RULES")
	if dir == "" {
		t.Skip("ROXI_TEST_RULES not set")
	}
	flowSetup(t, "observe")
	provider.SetTunnel(Tunnel)
	sets := make(map[string]P.RuleProvider)
	var chain []C.Rule
	for _, name := range append(roxiDomainProviders[:], "cn-ip") {
		behavior, exit := P.Domain, roxiDomainExit(name)
		if name == "cn-ip" {
			behavior, exit = P.IPCIDR, "DIRECT"
		}
		p := provider.NewRuleSetProvider(name, behavior, P.MrsRule, 0, resource.NewFileVehicle(filepath.Join(dir, name+".mrs")), nil, nil, nil)
		t.Cleanup(func() { _ = p.(*provider.RuleSetProvider).Close() })
		if err := p.Initial(); err != nil || p.Count() == 0 {
			t.Fatalf("loading %s: %v", name, err)
		}
		sets[name] = p
		r, err := provider.NewRuleSet(name, exit, false, name == "cn-ip")
		if err != nil {
			t.Fatal(err)
		}
		chain = append(chain, wrapper.NewRuleWrapper(r))
	}
	chain = append(chain, common.NewMatch("HY2"))
	UpdateRules(chain, nil, sets)
	for _, line := range strings.Split(strings.TrimSpace(roxiTargets), "\n") {
		host, name, _ := strings.Cut(strings.TrimSpace(line), ",")
		got, ok := PreviewRoxiDomain(host)
		if !ok || len(got.Matches) == 0 || got.Matches[0] != "RULE-SET,"+name+","+roxiDomainExit(name) || got.Adaptive {
			t.Errorf("unexpected first match for %s: %+v", line, got)
		}
	}
	play, _ := PreviewRoxiDomain("services.googleapis.cn")
	if len(play.Matches) < 2 || play.Matches[1] != "RULE-SET,cn-domain,DIRECT" {
		t.Errorf("expected Play conflict, got %+v", play)
	}
	UpdateRules(append([]C.Rule{common.NewDomain("services.googleapis.cn", "DIRECT")}, chain...), nil, sets)
	if !ValidateRoxiDomains(func(name, host string) bool {
		return sets[name].Match(&C.Metadata{Host: host}, C.RuleMatchHelper{})
	}) {
		t.Fatal("manual overlay must not block a valid snapshot")
	}
}
