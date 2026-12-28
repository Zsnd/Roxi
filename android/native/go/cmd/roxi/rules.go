package main

import (
	"bytes"
	"encoding/binary"
	"encoding/hex"
	"io"
	"os"
	"path/filepath"

	"github.com/klauspost/compress/zstd"
	C "github.com/metacubex/mihomo/constant"
	P "github.com/metacubex/mihomo/constant/provider"
	"github.com/metacubex/mihomo/rules/provider"
	"github.com/metacubex/mihomo/tunnel"
)

// CMFA disables the upstream safe-path check. Keep the controller restricted
// to one complete snapshot installed beneath the application's private home.
func validProviders(providers map[string]map[string]any, home string) bool {
	if len(providers) == 0 {
		return true
	}
	if len(providers) != len(ruleFiles) {
		return false
	}
	snapshot := ""
	for name, kind := range ruleFiles {
		rp := providers[name]
		path, _ := rp["path"].(string)
		dir := filepath.Dir(path)
		expected := "domain"
		if kind == P.IPCIDR {
			expected = "ipcidr"
		}
		if len(rp) != 4 || rp["type"] != "file" || rp["format"] != "mrs" || rp["behavior"] != expected ||
			filepath.Dir(dir) != filepath.Join(home, "rules") || path != filepath.Join(dir, name+".mrs") ||
			snapshot != "" && snapshot != dir {
			return false
		}
		snapshot = dir
	}
	id := filepath.Base(snapshot)
	if id != "builtin" {
		if decoded, err := hex.DecodeString(id); err != nil || len(decoded) != 20 {
			return false
		}
	}
	return validateRules(snapshot)
}

var ruleFiles = map[string]P.RuleBehavior{
	"google": P.Domain, "cn-domain": P.Domain, "microsoft-cn": P.Domain, "apple-cn": P.Domain,
	"gfw": P.Domain, "openai": P.Domain, "github": P.Domain, "cn-ip": P.IPCIDR,
}

// Validate a separate snapshot without touching the live configuration,
// providers or their cache. Never trust lengths in a downloaded MRS file.
func validateRules(dir string) (ok bool) {
	defer func() {
		if recover() != nil {
			ok = false
		}
	}()
	if !filepath.IsAbs(dir) {
		return false
	}
	domains := make(map[string]func(string) bool)
	for name, behavior := range ruleFiles {
		if !validRuleFile(filepath.Join(dir, name+".mrs"), behavior, name, domains) {
			return false
		}
	}
	return tunnel.ValidateRoxiDomains(func(name, host string) bool {
		match := domains[name]
		return match != nil && match(host)
	})
}

func validRuleFile(path string, behavior P.RuleBehavior, name string, domains map[string]func(string) bool) bool {
	const compressed = 8 << 20
	const expanded = 32 << 20
	file, err := os.Open(path)
	if err != nil {
		return false
	}
	defer file.Close()
	buf, err := io.ReadAll(io.LimitReader(file, compressed+1))
	if err != nil || len(buf) == 0 || len(buf) > compressed {
		return false
	}
	decoder, err := zstd.NewReader(nil, zstd.WithDecoderConcurrency(1), zstd.WithDecoderMaxMemory(expanded))
	if err != nil {
		return false
	}
	defer decoder.Close()
	data, err := decoder.DecodeAll(buf, nil)
	if err != nil || len(data) < 22 || !bytes.Equal(data[:4], provider.MrsMagicBytes[:]) || data[4] != behavior.Byte() {
		return false
	}
	count := binary.BigEndian.Uint64(data[5:13])
	if count == 0 || count > expanded {
		return false
	}
	data = data[13:]
	// Validate sizes before the upstream reader allocates each backing array.
	skip := func(width uint64, empty bool) bool {
		if len(data) < 8 {
			return false
		}
		n := binary.BigEndian.Uint64(data)
		data = data[8:]
		if !empty && n == 0 || n > uint64(len(data))/width {
			return false
		}
		data = data[n*width:]
		return true
	}
	if !skip(1, true) || len(data) == 0 || data[0] != 1 {
		return false
	}
	body := data
	data = data[1:]
	if behavior == P.Domain {
		if !skip(8, false) || !skip(8, false) || !skip(1, false) || len(data) != 0 {
			return false
		}
		strategy := provider.NewDomainStrategy()
		if strategy.FromMrs(bytes.NewReader(body), int(count)) != nil {
			return false
		}
		domains[name] = func(host string) bool {
			return strategy.Match(&C.Metadata{Host: host, NetWork: C.TCP, DstPort: 443}, C.RuleMatchHelper{})
		}
		return true
	}
	if !skip(32, false) || len(data) != 0 {
		return false
	}
	return provider.NewIPCidrStrategy().FromMrs(bytes.NewReader(body), int(count)) == nil
}
