package main

import (
	"bytes"
	"context"
	"encoding/json"
	"fmt"
	"testing"
	"time"

	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/tunnel"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

type pollConn struct {
	C.Conn
	exit string
}

func (c pollConn) Chains() C.Chain         { return C.Chain{c.exit} }
func (pollConn) ProviderChains() C.Chain   { return nil }
func (pollConn) RemoteDestination() string { return "" }
func (pollConn) Close() error              { return nil }

type pollSentinel struct {
	statistic.Tracker
	reads int
}

func (*pollSentinel) ID() string { return "no-active-snapshot" }
func (s *pollSentinel) Info() *statistic.TrackerInfo {
	s.reads++
	return nil
}

func TestMobilePoll(t *testing.T) {
	if code := start(directTestProfile(t), t.TempDir(), -1, nil); code != 0 {
		t.Fatalf("start: %d", code)
	}
	defer stop()
	m := statistic.DefaultManager
	guard := &pollSentinel{}
	m.Join(guard)
	defer m.Leave(guard)
	m.PushUploaded(1)
	m.PushDownloaded(2)
	const large = 1 << 34
	statistic.NewTCPTracker(pollConn{exit: "HY2"}, m, &C.Metadata{Host: "a.example"}, nil, large, 4, true).Close()
	live := statistic.NewTCPTracker(pollConn{exit: "DIRECT"}, m, &C.Metadata{Host: "live.example"}, nil, 8, 16, true)
	defer live.Close()
	const process = "示例🦊"
	m.BeginRoxiDial().Failed(&C.Metadata{Process: process}, nil, "DIRECT", context.DeadlineExceeded)
	want := [7]int64{large + 9, 22, large, 4, 8, 16, 2}
	if stats, ok := pollStats(); !ok || stats != want {
		t.Fatalf("poll: %v, %v", stats, ok)
	}
	var closed []struct {
		Metadata struct{ Host, Process string }
		Failure  string
	}
	body := drainClosed()
	if !bytes.Contains(body, []byte(process)) || json.Unmarshal(body, &closed) != nil || len(closed) != 2 ||
		closed[0].Metadata.Process != process || closed[0].Failure != "timeout" || closed[1].Metadata.Host != "a.example" {
		t.Fatal("expected only completed flows, newest first, in UTF-8")
	}
	want[6] = 0
	if stats, ok := pollStats(); !ok || stats != want || string(drainClosed()) != "[]" || guard.reads != 0 {
		t.Fatal("drain repeated, counters changed or active connections traversed")
	}
	for i := 0; i < 150; i++ {
		m.BeginRoxiDial().Failed(&C.Metadata{}, nil, "HY2", context.Canceled)
	}
	if stats, ok := pollStats(); !ok || stats[6] != 128 || len(m.DrainRoxiClosed()) != 128 || string(drainClosed()) != "[]" {
		t.Fatal("mobile and HTTP drains must share one bounded queue")
	}
}

func TestMobilePollLifetime(t *testing.T) {
	unavailable := func() {
		t.Helper()
		if _, ok := pollStats(); ok || drainClosed() != nil || adaptiveStep([]byte(`{"generation":1,"begin":true}`)) != nil {
			t.Fatal("read succeeded without a live controller")
		}
	}
	unavailable()
	defer stop()
	dir := t.TempDir()
	if code := start(directTestProfile(t), dir, -1, nil); code != 0 {
		t.Fatalf("start: %d", code)
	}
	func() {
		service.Lock()
		defer service.Unlock()
		unavailable()
	}()
	if _, ok := readMobile(func() int { panic("read failed") }); ok {
		t.Fatal("unexpected successful read")
	}
	statistic.DefaultManager.BeginRoxiDial().Failed(&C.Metadata{}, nil, "DIRECT", context.Canceled)
	_ = service.listener.Close()
	select {
	case <-service.serveDone:
	case <-time.After(2 * time.Second):
		t.Fatal("listener did not exit")
	}
	unavailable()
	if len(statistic.DefaultManager.DrainRoxiClosed()) != 1 {
		t.Fatal("failed poll consumed history")
	}
	pauseForReload()
	unavailable()
	if code := start(directTestProfile(t), dir, -1, nil); code != 0 {
		t.Fatalf("restart: %d", code)
	}
	if stats, ok := pollStats(); !ok || stats != [7]int64{} {
		t.Fatal("reloaded session inherited old controller state")
	}
	stop()
	unavailable()
}

// Run with the rule providers and live controller from TestEmbeddedLifetime.
func checkMobileAdaptiveStep(t *testing.T) {
	t.Helper()
	for _, invalid := range [][]byte{nil, []byte("not json"), []byte("{}"), make([]byte, 512<<10+1)} {
		if adaptiveStep(invalid) != nil {
			t.Fatal("invalid input accepted")
		}
	}
	gen := tunnel.RoxiSnapshot().Generation + 1
	begin := fmt.Sprintf(`{"generation":%d,"begin":true,"changesOnly":true,"remembered":[{"host":"cdn.example.com","process":"org.roxi.player","family":"v4","pin":"8.8.8.8","expiresMs":0}]}`, gen)
	var first struct {
		Generation uint64
		Memory     []tunnel.RoxiSeed
		Publish    struct {
			Generation uint64
			Automatic  bool
			Remembered []tunnel.RoxiSeed
			Choices    []tunnel.RoxiChoice
		}
	}
	if json.Unmarshal(adaptiveStep([]byte(begin)), &first) != nil || first.Generation != gen || len(first.Memory) != 1 ||
		!first.Publish.Automatic || first.Publish.Generation != gen || first.Publish.Choices == nil || len(first.Publish.Remembered) != 1 {
		t.Fatal("invalid initial publication")
	}
	if !tunnel.ApplyRoxiRemembered(gen, first.Publish.Remembered) {
		t.Fatal("could not install remembered routes")
	}
	hidden := fmt.Sprintf(`{"generation":%d,"changesOnly":true,"views":false}`, gen)
	var idle map[string]json.RawMessage
	if json.Unmarshal(adaptiveStep([]byte(hidden)), &idle) != nil || string(idle["generation"]) != fmt.Sprint(gen) ||
		idle["memory"] != nil || idle["views"] != nil || idle["publish"] != nil || idle["probe"] != nil {
		t.Fatal("idle step sent a full checkpoint or duplicated a pending action")
	}
	if adaptiveStep([]byte(fmt.Sprintf(`{"generation":%d}`, gen+2))) != nil {
		t.Fatal("unexpected acceptance of a stale step")
	}
}
