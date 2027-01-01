package main

import (
	"context"
	"encoding/json"
	"errors"
	"net"
	"net/netip"
	"os"
	"path/filepath"
	"strings"
	"sync"
	"syscall"

	"github.com/metacubex/http"
	"github.com/metacubex/mihomo/component/ca"
	"github.com/metacubex/mihomo/component/dialer"
	"github.com/metacubex/mihomo/component/fakeip"
	"github.com/metacubex/mihomo/component/process"
	"github.com/metacubex/mihomo/component/resolver"
	"github.com/metacubex/mihomo/config"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/hub/executor"
	"github.com/metacubex/mihomo/hub/route"
	"github.com/metacubex/mihomo/listener"
	LC "github.com/metacubex/mihomo/listener/config"
	"github.com/metacubex/mihomo/log"
	"github.com/metacubex/mihomo/tunnel"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

func main() {}

type callbacks interface {
	protect(int) bool
	packageFor(int, netip.AddrPort, netip.AddrPort) string
	release()
}

// One engine per process. The separate read lock lets dialers call Java even
// while ApplyConfig is waiting on them and pins the global reference until
// the last in-flight JNI operation has returned.
var service struct {
	sync.Mutex
	server    *http.Server
	listener  net.Listener
	serveDone <-chan struct{}
	pools     [2]*fakeip.Pool
	home      string
	dns       *mobileDNS
	token     string
	backupID  int64
	backup    *backupDial
}
var hooks struct {
	sync.RWMutex
	selfTest bool
	app      callbacks
}

func init() {
	log.SetLevel(log.SILENT)
	dialer.DefaultSocketHook = protectSocket
	process.DefaultPackageNameResolver = packageFor
	net.DefaultResolver = &net.Resolver{
		PreferGo: true,
		Dial:     (&net.Dialer{Control: protectSocket}).DialContext,
	}
}

func protectSocket(_, _ string, c syscall.RawConn) error {
	hooks.RLock()
	defer hooks.RUnlock()
	if hooks.selfTest {
		return nil
	}
	ok := false
	if hooks.app != nil {
		if err := c.Control(func(fd uintptr) { ok = hooks.app.protect(int(fd)) }); err != nil {
			return err
		}
	}
	if !ok {
		return errors.New("VPN socket protection failed")
	}
	return nil
}

func flow(m *C.Metadata) (proto int, src, dst netip.AddrPort) {
	if m == nil || m.Type != C.TUN {
		return
	}
	switch m.NetWork {
	case C.TCP:
		proto = 6
	case C.UDP:
		proto = 17
	default:
		return
	}
	src = netip.AddrPortFrom(m.SrcIP.Unmap(), m.SrcPort)
	dst = netip.AddrPortFrom(m.DstIP, m.DstPort)
	// Android's connection owner API needs the original (possibly fake) IP,
	// before Mihomo has replaced it by its associated hostname or resolved IP.
	if raw, ok := m.RawDstAddr.(interface{ AddrPort() netip.AddrPort }); ok {
		dst = raw.AddrPort()
	}
	dst = netip.AddrPortFrom(dst.Addr().Unmap(), dst.Port())
	return
}

func packageFor(m *C.Metadata) (string, error) {
	proto, src, dst := flow(m)
	if proto != 0 && src.IsValid() && dst.IsValid() {
		hooks.RLock()
		defer hooks.RUnlock()
		if hooks.app != nil {
			if name := hooks.app.packageFor(proto, src, dst); name != "" {
				return name, nil
			}
		}
	}
	return "", process.ErrNotFound
}

// Only the app-generated JSON profile enters Mihomo. In particular the
// imported server cannot add a listener, a controller, or remote providers.
var errController = errors.New("invalid controller")

type sessionParameters struct {
	*config.RawConfig
	directIPv4Only bool
}

func parameters(payload string, fd int) (*sessionParameters, error) {
	// Android JSONObject escapes slashes, including the ones in CIDRs, URLs,
	// paths and PEMs. A RawMessage would keep those JSON-only escapes intact
	// and cause the downstream YAML reader to reject an otherwise valid profile.
	var src map[string]any
	if err := json.Unmarshal([]byte(payload), &src); err != nil {
		return nil, err
	}
	var directIPv4Only bool
	if value, present := src["roxi-direct-ipv4-only"]; present {
		var ok bool
		if directIPv4Only, ok = value.(bool); !ok {
			return nil, errors.New("invalid direct IPv4 option")
		}
	}
	fields := map[string]any{}
	for _, key := range []string{
		"external-controller", "secret", "mode", "ipv6", "find-process-mode", "profile",
		"dns", "tun", "tls", "rules", "rule-providers", "proxies", "tcp-concurrent", "unified-delay",
	} {
		if v, ok := src[key]; ok {
			fields[key] = v
		}
	}
	data, err := json.Marshal(fields)
	if err != nil {
		return nil, err
	}
	raw, err := config.UnmarshalRawConfig(data)
	if err != nil {
		return nil, err
	}
	addr, err := netip.ParseAddrPort(raw.ExternalController)
	if err != nil || addr.Addr() != netip.MustParseAddr("127.0.0.1") || addr.Port() == 0 || len(raw.Secret) < 16 {
		return nil, errController
	}
	raw.AllowLan = false
	raw.BindAddress = "127.0.0.1"
	raw.DNS.Listen = ""
	raw.LogLevel = log.SILENT
	raw.GeoAutoUpdate = false
	raw.Profile.StoreSelected = false
	raw.Profile.StoreFakeIP = false
	raw.Tun.AutoRoute = false
	raw.Tun.AutoRedirect = false
	raw.Tun.AutoDetectInterface = false
	raw.Tun.StrictRoute = false
	raw.Tun.Enable = fd >= 0
	raw.Tun.FileDescriptor = 0
	if fd >= 0 {
		raw.Tun.FileDescriptor = fd
	}
	return &sessionParameters{RawConfig: raw, directIPv4Only: directIPv4Only}, nil
}

var errCertificate = errors.New("invalid custom certificate")

type mobileDirect struct{ C.Proxy }

func (d mobileDirect) DialContext(ctx context.Context, m *C.Metadata) (C.Conn, error) {
	conn, err := d.Proxy.DialContext(ctx, m)
	// Android's VPN can offer IPv6 on an IPv4-only uplink. For a literal
	// address there's no other DNS answer to try. Mark this dial as terminal
	// so the app can fall back without waiting for the tunnel's retry budget.
	if err != nil && m.Type == C.TUN && m.NetWork == C.TCP && m.DNSMode == C.DNSNormal &&
		m.Host == "" && m.DstIP.Unmap().Is6() && errors.Is(err, syscall.ENETUNREACH) {
		return conn, errors.Join(resolver.ErrIPv6Disabled, err)
	}
	return conn, err
}

func parseSession(raw *sessionParameters) (*config.Config, error) {
	// HY2 captures a pointer to the CA pool during ParseRawConfig. Waiting
	// until ApplyConfig would trust the private CA only for unrelated HTTP
	// and DNS clients. Scope it to the adapter construction instead.
	if len(raw.TLS.CustomTrustCert) > 0 {
		ca.ResetCertificate()
		defer ca.ResetCertificate()
		for _, cert := range raw.TLS.CustomTrustCert {
			if err := ca.AddCertificate(cert); err != nil {
				return nil, errCertificate
			}
		}
		raw.TLS.CustomTrustCert = nil
	}
	cfg, err := config.ParseRawConfig(raw.RawConfig)
	if err != nil {
		return nil, err
	}
	cfg.Proxies["DIRECT"] = mobileDirect{cfg.Proxies["DIRECT"]}
	return cfg, nil
}

// Parser diagnostics may include credentials or paths. Never forward their
// text through JNI, only the index of a fixed local message.
func configurationError(err error) int {
	if errors.Is(err, errCertificate) {
		return 10
	}
	if errors.Is(err, errController) {
		return 11
	}
	s := strings.ToLower(err.Error())
	switch {
	case strings.Contains(s, "rule"):
		return 12
	case strings.Contains(s, "dns") || strings.Contains(s, "nameserver"):
		return 13
	case strings.Contains(s, "proxy") || strings.Contains(s, "hysteria"):
		return 9
	case strings.Contains(s, "tun"):
		return 4
	}
	return 2
}

func start(payload, home string, fd int, app callbacks) (code int) {
	service.Lock()
	defer service.Unlock()
	installed := false
	defer func() {
		if recover() != nil {
			code = 5
		}
		if code != 0 {
			if installed {
				stopLocked()
			} else if app != nil {
				app.release()
			}
		}
	}()
	if service.server != nil {
		return 1
	}
	raw, err := parameters(payload, fd)
	if err != nil {
		return configurationError(err)
	}
	if !filepath.IsAbs(home) || os.MkdirAll(home, 0700) != nil {
		return 7
	}
	if fd < -1 || fd >= 0 && app == nil {
		return 4
	}
	if len(raw.Proxy) != 1 || raw.Proxy[0]["name"] != "HY2" || raw.Proxy[0]["type"] != "hysteria2" {
		return 9
	}
	if !validProviders(raw.RuleProvider, home) {
		return 8
	}
	C.SetHomeDir(home)
	cfg, err := parseSession(raw)
	if err != nil {
		return configurationError(err)
	}
	ln, err := net.Listen("tcp4", raw.ExternalController)
	if err != nil {
		return 3
	}
	installed = true
	service.listener = ln
	service.server = route.MobileController(raw.Secret)
	service.token = raw.Secret
	hooks.Lock()
	hooks.selfTest = fd < 0
	hooks.app = app
	hooks.Unlock()
	statistic.DefaultManager.ResetStatistic()
	// Keep synthetic addresses valid while the same VPN device is up. The
	// upstream resolver, real DNS answers and routing grants are never reused.
	next := [2]*fakeip.Pool{cfg.DNS.FakeIPPool, cfg.DNS.FakeIPPool6}
	for i, previous := range service.pools {
		if previous != nil && next[i] != nil && previous.IPNet() == next[i].IPNet() {
			next[i] = previous
		}
	}
	cfg.DNS.FakeIPPool, cfg.DNS.FakeIPPool6 = next[0], next[1]
	service.pools = next
	tunnel.SetRoxiDirectIPv4Only(raw.directIPv4Only)
	// No TUN traffic may observe an intermediate resolver during setup.
	tun := cfg.General.Tun
	cfg.General.Tun.Enable = false
	executor.ApplyConfig(cfg, true)
	service.home = home
	service.dns = attachDNS(cfg.DNS, len(raw.Rule) > 0 && raw.Rule[len(raw.Rule)-1] == "MATCH,DIRECT")
	if tun.Enable {
		listener.ReCreateTun(tun, tunnel.Tunnel)
	}
	if fd >= 0 && !listener.GetTunConf().Enable {
		return 4
	}
	for _, rp := range cfg.RuleProviders {
		if rp.Count() == 0 {
			return 6
		}
	}
	// A non-nil server can outlive a failed Serve. Give each session its
	// own completion signal so a retiring listener cannot poison a reload.
	done := make(chan struct{})
	service.serveDone = done
	go func(server *http.Server) {
		defer close(done)
		_ = server.Serve(ln)
	}(service.server)
	return 0
}

func resetNetwork() {
	service.Lock()
	defer service.Unlock()
	if service.server == nil {
		return
	}
	stopBackupLocked()
	tunnel.RevokeMobileRoutes()
	closeFlows()
}

func closeFlows() {
	statistic.DefaultManager.Range(func(c statistic.Tracker) bool { _ = c.Close(); return true })
	if h := tunnel.Proxies()["HY2"]; h != nil {
		_ = h.Close()
	}
	resolver.ClearCache()
	resolver.ResetConnection()
}

func stop() {
	service.Lock()
	defer service.Unlock()
	stopLocked()
	service.pools = [2]*fakeip.Pool{}
}

func pauseForReload() {
	service.Lock()
	defer service.Unlock()
	stopLocked()
}

func stopLocked() {
	if service.listener == nil {
		return
	}
	stopBackupLocked()
	service.token = ""
	if service.server != nil {
		_ = service.server.Close()
	}
	_ = service.listener.Close()
	service.listener = nil
	service.server = nil
	service.serveDone = nil
	service.home = ""
	service.dns = nil
	tunnel.OnSuspend()
	hooks.Lock()
	app := hooks.app
	hooks.app = nil
	hooks.selfTest = false
	hooks.Unlock()
	if app != nil {
		app.release()
	}
	listener.ReCreateTun(LC.Tun{}, tunnel.Tunnel)
	closeFlows()
	tunnel.SetRoxiDirectIPv4Only(false)
	// Release the previous proxy credentials, providers and DNS state. A normal
	// CLI process exits here, but Android may keep this process around for days.
	if empty, err := config.Parse([]byte(`{"mode":"rule","log-level":"silent","profile":{"store-selected":false}}`)); err == nil {
		executor.ApplyConfig(empty, true)
	}
	tunnel.OnSuspend()
}
