package tunnel_test

// The adapters exercise the real relay, tracker, QUIC client and server.
// The only listeners are ephemeral loopback sockets. A public address is
// used as routing metadata, never as an actual socket destination.
import (
	"context"
	"encoding/json"
	"io"
	"net"
	"net/netip"
	"os"
	"sync/atomic"
	"testing"
	"time"

	"github.com/metacubex/mihomo/adapter"
	"github.com/metacubex/mihomo/adapter/outbound"
	"github.com/metacubex/mihomo/component/ca"
	"github.com/metacubex/mihomo/component/resolver"
	"github.com/metacubex/mihomo/component/trie"
	C "github.com/metacubex/mihomo/constant"
	P "github.com/metacubex/mihomo/constant/provider"
	"github.com/metacubex/mihomo/listener/inbound"
	"github.com/metacubex/mihomo/rules/common"
	T "github.com/metacubex/mihomo/tunnel"
)

type localProvider struct{ P.RuleProvider }

func (localProvider) Count() int { return 1 }

type localDial struct {
	C.Proxy
	port uint16
}

func (p localDial) DialContext(ctx context.Context, _ *C.Metadata) (C.Conn, error) {
	return p.Proxy.DialContext(ctx, &C.Metadata{NetWork: C.TCP, DstIP: netip.MustParseAddr("127.0.0.1"), DstPort: p.port})
}

const payloadSize = 5 << 20

type transferService struct {
	C.Tunnel
	delay    atomic.Int64
	requests atomic.Int32
}

func (s *transferService) HandleTCPConn(c net.Conn, _ *C.Metadata) {
	defer c.Close()
	c.SetDeadline(time.Now().Add(10 * time.Second))
	var request [1]byte
	if _, err := io.ReadFull(c, request[:]); err != nil || request[0] != 42 {
		return
	}
	s.requests.Add(1)
	block := make([]byte, 256<<10)
	for n := 0; n < payloadSize; n += len(block) {
		time.Sleep(time.Duration(s.delay.Load()))
		if _, err := c.Write(block); err != nil {
			return
		}
	}
}

func TestRoxiDownload(t *testing.T) {
	if os.Getenv("ROXI_DOWNLOAD_TEST") != "1" {
		t.Skip("opt-in loopback HY2 download")
	}
	cert, key, pin, err := ca.NewRandomTLSKeyPair(ca.KeyPairTypeRSA)
	if err != nil {
		t.Fatal(err)
	}
	const secret = "isolated-local-test"
	in, err := inbound.NewHysteria2(&inbound.Hysteria2Option{BaseOption: inbound.BaseOption{NameStr: "test", Listen: "127.0.0.1", Port: "0"}, Users: map[string]string{"test": secret}, Certificate: cert, PrivateKey: key})
	if err != nil {
		t.Fatal(err)
	}
	via := &transferService{Tunnel: T.Tunnel}
	if err := in.Listen(via); err != nil {
		t.Fatal(err)
	}
	defer in.Close()
	addr, err := netip.ParseAddrPort(in.Address())
	if err != nil || !addr.Addr().IsLoopback() {
		t.Fatal("nonlocal listener")
	}
	out, err := outbound.NewHysteria2(outbound.Hysteria2Option{Name: "HY2", Server: "127.0.0.1", Port: int(addr.Port()), Password: secret, Fingerprint: pin})
	if err != nil {
		t.Fatal(err)
	}
	defer out.Close()
	listener, err := net.Listen("tcp4", "127.0.0.1:0")
	if err != nil {
		t.Fatal(err)
	}
	defer listener.Close()
	direct := &transferService{}
	go func() {
		for {
			c, err := listener.Accept()
			if err != nil {
				return
			}
			go direct.HandleTCPConn(c, nil)
		}
	}()
	port := uint16(listener.Addr().(*net.TCPAddr).Port)
	prev, providers := T.UpdateProxies(map[string]C.Proxy{"HY2": adapter.NewProxy(out), "DIRECT": localDial{adapter.NewProxy(outbound.NewDirect()), port}}, nil)
	defer T.UpdateProxies(prev, providers)
	rules, subs, sets := T.UpdateRules([]C.Rule{common.NewMatch("HY2")}, nil, map[string]P.RuleProvider{"cn-domain": localProvider{}, "cn-ip": localProvider{}})
	defer T.UpdateRules(rules, subs, sets)
	switch T.Status() {
	case T.Suspend:
		defer T.OnSuspend()
	case T.Inner:
		defer T.OnInnerLoading()
	}
	T.OnRunning()
	const host = "cdn.example.com"
	hosts := resolver.DefaultHosts
	defer func() { resolver.DefaultHosts = hosts }()
	resolver.DefaultHosts = resolver.NewHosts(trie.New[resolver.HostValue]())
	target := netip.MustParseAddr("8.8.8.8")
	record, err := resolver.NewHostValueByIPs([]netip.Addr{target})
	if err != nil || resolver.DefaultHosts.Insert(host, record) != nil {
		t.Fatal("mock DNS")
	}
	for _, typ := range []C.Type{C.HTTPS, C.TUN} {
		fast, slow := via, direct
		if typ == C.TUN {
			fast, slow = direct, via
		}
		fast.delay.Store(int64(2 * time.Millisecond))
		slow.delay.Store(int64(25 * time.Millisecond))
		gen := T.RoxiSnapshot().Generation + 1
		m := &C.Metadata{Type: typ, NetWork: C.TCP, ProcessPath: "sample.exe", Host: host, DstIP: target, DstPort: 443}
		if !T.ApplyRoxiAutomatic(gen, nil) {
			t.Fatal("start automatic discovery")
		}
		read := func(want string) uint64 {
			t.Helper()
			a, b := net.Pipe()
			a.SetDeadline(time.Now().Add(12 * time.Second))
			done := make(chan struct{})
			go func() { defer close(done); T.Tunnel.HandleTCPConn(b, m.Clone()) }()
			if _, err := a.Write([]byte{42}); err != nil {
				t.Fatal(err)
			}
			if _, err := io.CopyN(io.Discard, a, payloadSize); err != nil {
				t.Fatal(err)
			}
			a.Close()
			select {
			case <-done:
			case <-time.After(3 * time.Second):
				t.Fatal("hang")
			}
			if want == "" {
				return 0
			}
			samples := T.RoxiSnapshot().Samples
			if len(samples) == 0 {
				t.Fatal("missing download")
			}
			s := samples[len(samples)-1]
			if s.Exit != want || s.Bytes != payloadSize || s.BPS == 0 || s.Stalled {
				t.Fatalf("%s %+v", want, s)
			}
			return s.BPS
		}
		fastMin, slowMax := ^uint64(0), uint64(0)
		measure := func(route string, server *transferService) {
			speed := read(route)
			if server == fast && speed < fastMin {
				fastMin = speed
			}
			if server == slow && speed > slowMax {
				slowMax = speed
			}
		}
		for i := 0; i < 3; i++ {
			measure("HY2", via)
		}
		states := T.RoxiSnapshot().States
		if len(states) != 1 || states[0].Slot == 0 || states[0].Host != host || states[0].Process != m.ProcessPath {
			t.Fatal("automatic discovery failed")
		}
		info, auto := T.RoxiProbeInfo(gen, states[0].ConnectionID)
		if !auto || info == nil {
			t.Fatal("missing completed HY2 tracker")
		}
		grant, ok := T.RoxiGrant(gen, info)
		if !ok || !T.BindRoxiProbe(gen, info, grant, target) {
			t.Fatal("binding")
		}
		c := T.RoxiChoice{Host: host, Process: m.ProcessPath, Family: "v4", Mode: "trial", Slot: states[0].Slot, TrialID: 1, TTLSecs: 600}
		if !T.ApplyRoxiAutomatic(gen, []T.RoxiChoice{c}) {
			t.Fatal("trial")
		}
		for i := 0; i < 3; i++ {
			measure("DIRECT", direct)
		}
		data, err := json.Marshal(T.RoxiSnapshot())
		if err != nil {
			t.Fatal(err)
		}
		t.Logf("Roxi %v transfer report %s", typ, data)
		if 4*fastMin < 5*slowMax {
			t.Fatal("inconclusive transfer advantage")
		}
		read("HY2")
		c.Mode = "direct"
		c.TrialID++
		if !T.ApplyRoxiAutomatic(gen, []T.RoxiChoice{c}) {
			t.Fatal("automatic temporary choice")
		}
		read("DIRECT")
		if !T.ApplyRoxiChoices(gen+1, nil) || T.ApplyRoxiAutomatic(gen, []T.RoxiChoice{c}) {
			t.Fatal("network change")
		}
		read("")
		if len(T.RoxiSnapshot().Samples) != 0 {
			t.Fatal("retained old-network samples")
		}
	}
	if via.requests.Load() != 10 || direct.requests.Load() != 8 {
		t.Fatal("incorrect exits or duplicate request", via.requests.Load(), direct.requests.Load())
	}
}
