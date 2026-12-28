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
		if name == "google" {
			continue
		}
		file := name + ".mrs"
		buf, err := os.ReadFile(filepath.Join(root, file))
		if err != nil {
			t.Fatal(err)
		}
		if err := os.WriteFile(filepath.Join(dir, file), buf, 0600); err != nil {
			t.Fatal(err)
		}
	}
	if validateRules(dir) {
		t.Fatal("legacy snapshot without Google accepted")
	}
	wrong, err := os.ReadFile(filepath.Join(root, "github.mrs"))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "google.mrs"), wrong, 0600); err != nil {
		t.Fatal(err)
	}
	if validateRules(dir) {
		t.Fatal("structurally valid list without required Google routes accepted")
	}
	google, err := os.ReadFile(filepath.Join(root, "google.mrs"))
	if err != nil {
		t.Fatal(err)
	}
	if err := os.WriteFile(filepath.Join(dir, "google.mrs"), google[:len(google)/2], 0600); err != nil {
		t.Fatal(err)
	}
	if validateRules(dir) {
		t.Fatal("truncated Google set accepted")
	}
	if err := os.WriteFile(filepath.Join(dir, "google.mrs"), google, 0600); err != nil {
		t.Fatal(err)
	}
	if !validateRules(dir) {
		t.Fatal("repaired snapshot rejected")
	}
}
