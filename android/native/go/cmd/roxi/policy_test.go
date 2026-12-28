package main

import (
	"encoding/json"
	"encoding/pem"
	"net"
	"net/http/httptest"
	"os"
	"path/filepath"
	"strings"
	"testing"

	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/tunnel"
)

// Full Android Policy.config fixture, including file names, address rules and
// profile-specific certificate. All addresses and credentials are synthetic.
func TestAndroidPolicy(t *testing.T) {
	root := os.Getenv("ROXI_TEST_RULES")
	if root == "" {
		t.Skip("no bundled rules directory")
	}
	dir := t.TempDir()
	folder := filepath.Join(dir, "rules", "builtin")
	if err := os.MkdirAll(folder, 0700); err != nil {
		t.Fatal(err)
	}
	providers := map[string]any{}
	for name := range ruleFiles {
		file := name + ".mrs"
		path := filepath.Join(folder, file)
		data, err := os.ReadFile(filepath.Join(root, file))
		if err != nil {
			t.Fatal(err)
		}
		if err = os.WriteFile(path, data, 0600); err != nil {
			t.Fatal(err)
		}
		behavior := "domain"
		if name == "cn-ip" {
			behavior = "ipcidr"
		}
		providers[name] = map[string]any{"type": "file", "format": "mrs", "behavior": behavior, "path": path}
	}
	server := httptest.NewTLSServer(nil)
	cert := server.TLS.Certificates[0]
	server.Close()
	ca := pem.EncodeToMemory(&pem.Block{Type: "CERTIFICATE", Bytes: cert.Certificate[0]})
	ln, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	addr := ln.Addr().String()
	ln.Close()
	payload := `{
        "mode":"rule","log-level":"silent","ipv6":true,"allow-lan":false,
        "external-controller":"` + addr + `","secret":"40001000-1000-3000-4000-0123456789ab",
        "find-process-mode":"always","geo-auto-update":false,
        "dns":{
            "enable":true,"ipv6":true,"enhanced-mode":"fake-ip",
            "fake-ip-range":"198.18.0.1/16","fake-ip-range6":"fdfe:dcba:9876::1/64",
            "fake-ip-filter":["+.localhost","+.lan","+.local","+.home.arpa"],
            "nameserver":["https://1.1.1.1/dns-query#HY2"],"default-nameserver":["192.0.2.1"],
            "direct-nameserver":["192.0.2.1"],"proxy-server-nameserver":["192.0.2.1"],
            "nameserver-policy":{"+.localhost":["192.0.2.1"],"+.lan":["192.0.2.1"],"+.local":["192.0.2.1"],"+.home.arpa":["192.0.2.1"]},
            "use-hosts":true
        },
        "tun":{"enable":true,"stack":"gvisor","auto-route":false,"auto-detect-interface":false,
            "strict-route":false,"mtu":1500,"inet6-address":["fdfe:dcba:9876::1/126"],"dns-hijack":["any:53","tcp://any:53"]},
        "proxies":[{"type":"hysteria2","name":"HY2","server":"node.example.test","port":443,
            "udp":true,"skip-cert-verify":false,"password":"local-test","sni":"node.example.test","up":"25 mbps","down":"200 mbps"}],
        "profile":{"store-selected":false,"store-fake-ip":false},
        "rules":["DOMAIN-SUFFIX,localhost,DIRECT","DOMAIN-SUFFIX,lan,DIRECT","DOMAIN-SUFFIX,local,DIRECT","DOMAIN-SUFFIX,home.arpa,DIRECT",
            "IP-CIDR,0.0.0.0/8,DIRECT,no-resolve","IP-CIDR,10.0.0.0/8,DIRECT,no-resolve",
            "IP-CIDR,100.64.0.0/10,DIRECT,no-resolve","IP-CIDR,127.0.0.0/8,DIRECT,no-resolve","IP-CIDR,169.254.0.0/16,DIRECT,no-resolve",
            "IP-CIDR,172.16.0.0/12,DIRECT,no-resolve","IP-CIDR,192.168.0.0/16,DIRECT,no-resolve","IP-CIDR,224.0.0.0/4,DIRECT,no-resolve",
            "IP-CIDR,255.255.255.255/32,DIRECT,no-resolve","IP-CIDR6,::/128,DIRECT,no-resolve","IP-CIDR6,::1/128,DIRECT,no-resolve",
            "IP-CIDR6,fe80::/10,DIRECT,no-resolve","IP-CIDR6,fc00::/7,DIRECT,no-resolve","IP-CIDR6,ff00::/8,DIRECT,no-resolve",
            "DOMAIN,manual.googleapis.cn,DIRECT",
            "RULE-SET,google,HY2","RULE-SET,cn-domain,DIRECT","RULE-SET,microsoft-cn,DIRECT","RULE-SET,apple-cn,DIRECT",
            "RULE-SET,gfw,HY2","RULE-SET,openai,HY2","RULE-SET,github,HY2","RULE-SET,cn-ip,DIRECT,no-resolve","MATCH,HY2"]}`
	var fields map[string]any
	if err = json.Unmarshal([]byte(payload), &fields); err != nil {
		t.Fatal(err)
	}
	fields["rule-providers"] = providers
	fields["tls"] = map[string]any{"custom-certifactes": []string{string(ca)}}
	input, err := json.Marshal(fields)
	if err != nil {
		t.Fatal(err)
	}
	profile := strings.ReplaceAll(string(input), "/", `\/`)
	raw, err := parameters(profile, -1)
	if err != nil {
		t.Fatal(err)
	}
	if _, err = parseSession(raw); err != nil {
		t.Fatal(err)
	}
	defer stop()
	if code := start(profile, dir, -1, nil); code != 0 {
		t.Fatalf("start: %d", code)
	}
	for _, test := range []struct{ host, payload, exit string }{
		{"services.googleapis.cn", "google", "HY2"},
		{"play-apps-download.xn--ngstr-lra8j.com", "google", "HY2"},
		{"maps.googleapis.cn", "google", "HY2"},
		{"play.googleapis.com", "google", "HY2"},
		{"manual.googleapis.cn", "manual.googleapis.cn", "DIRECT"},
		{"example.cn", "cn-domain", "DIRECT"},
	} {
		m := &C.Metadata{Host: test.host, NetWork: C.TCP, DstPort: 443}
		var payload, exit string
		for _, rule := range tunnel.Rules() {
			if hit, target := rule.Match(m, C.RuleMatchHelper{}); hit {
				payload, exit = rule.Payload(), target
				break
			}
		}
		if payload != test.payload || exit != test.exit {
			t.Errorf("%s: got %s via %s, want %s via %s", test.host, payload, exit, test.payload, test.exit)
		}
	}
	controller, outbound, pools := service.server, tunnel.Proxies()["HY2"], service.pools
	mapper, previousDNS := resolver.DefaultHostMapper, service.dns.current.Load()
	if updateDNS(`["198.18.0.2"]`) || updateDNS(`["example.test"]`) || service.dns.current.Load() != previousDNS {
		t.Fatal("invalid DNS replaced active resolvers")
	}
	if !updateDNS(`["192.0.2.23","2001:db8::53"]`) || service.dns.current.Load() == previousDNS {
		t.Fatal("physical DNS not replaced")
	}
	for i, r := range service.dns.current.Load() {
		if r == previousDNS[i] || !r.Invalid() {
			t.Fatal("resolver slot not replaced", i)
		}
	}
	next, err := json.Marshal(map[string]any{"rule-providers": providers, "rules": fields["rules"]})
	if err != nil {
		t.Fatal(err)
	}
	bad := strings.Replace(string(next), "DOMAIN,manual.googleapis.cn,DIRECT", "DOMAIN,manual.googleapis.cn,MISSING", 1)
	if updateRules(bad) {
		t.Fatal("unknown outbound accepted")
	}
	if updateRules(strings.Replace(string(next), "RULE-SET,google,HY2", "RULE-SET,google,DIRECT", 1)) {
		t.Fatal("invalid Google exit accepted")
	}
	if p, ok := tunnel.PreviewRoxiDomain("manual.googleapis.cn"); !ok || p.Exit != "DIRECT" || len(p.Matches) < 2 {
		t.Fatalf("failed candidate damaged active rules: %+v", p)
	}
	if !updateRules(strings.Replace(string(next), "DOMAIN,manual.googleapis.cn,DIRECT", "DOMAIN,other.googleapis.cn,DIRECT", 1)) {
		t.Fatal("rule hot update failed")
	}
	if p, ok := tunnel.PreviewRoxiDomain("manual.googleapis.cn"); !ok || p.Exit != "HY2" || p.Matches[0] != "RULE-SET,google,HY2" {
		t.Fatalf("old rules still active: %+v", p)
	}
	if p, ok := tunnel.PreviewRoxiDomain("other.googleapis.cn"); !ok || p.Exit != "DIRECT" {
		t.Fatalf("new manual rules not active: %+v", p)
	}
	if controller != service.server || outbound != tunnel.Proxies()["HY2"] || pools != service.pools || mapper != resolver.DefaultHostMapper {
		t.Fatal("hot update replaced the controller, proxy or fake IP state")
	}
}
