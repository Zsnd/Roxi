package main

import (
	"os"
	"path/filepath"
	"testing"
)

func TestValidateSnapshot(t *testing.T) {
	root := os.Getenv("ROXI_TEST_RULES")
	if root == "" {
		t.Skip("no bundled rules directory")
	}
	if !validateRules(root) {
		t.Fatal("built-in snapshot rejected")
	}
	dir := t.TempDir()
	if validateRules(dir) {
		t.Fatal("missing snapshot accepted")
	}
	for name := range ruleFiles {
		file := name + ".mrs"
		buf, err := os.ReadFile(filepath.Join(root, file))
		if err != nil {
			t.Fatal(err)
		}
		if name == "cn-domain" {
			buf = buf[:len(buf)/2]
		}
		if err := os.WriteFile(filepath.Join(dir, file), buf, 0600); err != nil {
			t.Fatal(err)
		}
	}
	if validateRules(dir) {
		t.Fatal("truncated domain set accepted")
	}
}
