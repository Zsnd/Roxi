package route

import (
	"bytes"
	"context"
	"crypto/tls"
	"crypto/x509"
	"encoding/json"
	"errors"
	"io"
	"net"
	"net/netip"
	"strings"
	"sync/atomic"
	"syscall"
	"time"

	"github.com/metacubex/chi/render"
	"github.com/metacubex/http"
	"github.com/metacubex/mihomo/component/resolver"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/tunnel"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

type roxiProbeRequest struct {
	ConnectionID string `json:"connectionId"`
	Host         string `json:"host"`
	Generation   uint64 `json:"generation"`
}

type roxiProbeSample struct {
	Status    string `json:"status"`
	ElapsedMs uint32 `json:"elapsedMs"`
}

type roxiProbeResponse struct {
	Generation uint64          `json:"generation"`
	Direct     roxiProbeSample `json:"direct"`
	HY2        roxiProbeSample `json:"hy2"`
}

func parseRoxiProbe(r io.Reader) (req roxiProbeRequest, valid bool) {
	data, err := io.ReadAll(io.LimitReader(r, 1025))
	if err != nil || len(data) > 1024 {
		return
	}
	dec := json.NewDecoder(bytes.NewReader(data))
	dec.DisallowUnknownFields()
	if dec.Decode(&req) != nil || dec.Decode(new(any)) != io.EOF {
		return
	}
	return req, req.Generation > 0 && len(req.ConnectionID) > 0 && len(req.ConnectionID) <= 64 && len(req.Host) > 0 && len(req.Host) <= 256
}

func roxiProbeTarget(key string, info *statistic.TrackerInfo, node string) (host string, passive, ok bool) {
	if info == nil || info.Rule != "Match" || info.RulePayload != "" || info.Chain.Last() != "HY2" {
		return "", false, false
	}
	target, host, passive, valid := tunnel.RoxiDestination(info.Metadata)
	return host, passive, valid && key == target && !strings.EqualFold(strings.TrimSuffix(node, "."), host)
}

func roxiProbeAddress(ips, nodes []netip.Addr, known netip.Addr, allow func(netip.Addr) bool) netip.Addr {
	var selected netip.Addr
	for _, ip := range ips {
		ip = ip.Unmap()
		// A mixed or newly classified answer is never permission to probe.
		if !tunnel.RoxiPublic(ip) || !allow(ip) {
			return netip.Addr{}
		}
		for _, node := range nodes {
			if ip == node.Unmap() {
				return netip.Addr{}
			}
		}
		if known.IsValid() {
			if ip == known.Unmap() {
				selected = ip
			}
		} else if !selected.IsValid() || (selected.Is6() && ip.Is4()) {
			selected = ip
		}
	}
	// An existing IPv6 connection cannot authorize testing a different IP.
	if selected.Is6() && tunnel.RoxiDirectIPv4Only() {
		return netip.Addr{}
	}
	return selected
}

type roxiProbeDial func(context.Context, *C.Metadata) (net.Conn, error)

func roxiDialThrough(p C.Proxy) roxiProbeDial {
	return func(ctx context.Context, m *C.Metadata) (net.Conn, error) {
		return p.DialContext(ctx, m)
	}
}

func roxiProbeTLS(ctx context.Context, host string, ip netip.Addr, dial roxiProbeDial, roots *x509.CertPool) roxiProbeSample {
	unknown := roxiProbeSample{Status: "unknown"}
	if ctx.Err() != nil {
		return unknown
	}
	start := time.Now()
	// Omit Metadata.Host to prevent either adapter from resolving again.
	// HY2 opens a lazy stream, so only the TLS read proves target reachability.
	conn, err := dial(ctx, &C.Metadata{NetWork: C.TCP, Type: C.INNER, DstIP: ip, DstPort: 443})
	if err == nil {
		defer conn.Close()
		if deadline, ok := ctx.Deadline(); ok {
			_ = conn.SetDeadline(deadline)
		}
		secure := tls.Client(conn, &tls.Config{ServerName: host, RootCAs: roots, MinVersion: tls.VersionTLS12})
		err = secure.HandshakeContext(ctx)
	}
	if errors.Is(ctx.Err(), context.Canceled) {
		return unknown
	}
	var timeout net.Error
	switch {
	case errors.Is(ctx.Err(), context.DeadlineExceeded), errors.Is(err, context.DeadlineExceeded), errors.As(err, &timeout) && timeout.Timeout():
		return roxiProbeSample{Status: "timeout"}
	case errors.Is(err, syscall.ECONNRESET), errors.Is(err, syscall.Errno(10054)): // Windows WSAECONNRESET
		return roxiProbeSample{Status: "reset"}
	case err != nil:
		return unknown
	}
	ms := time.Since(start).Milliseconds()
	if ms < 1 {
		ms = 1
	}
	return roxiProbeSample{Status: "ok", ElapsedMs: uint32(ms)}
}

func roxiProbeBoth(ctx context.Context, host string, ip netip.Addr, direct, hy2 roxiProbeDial, roots *x509.CertPool) (roxiProbeSample, roxiProbeSample) {
	ctx, cancel := context.WithTimeout(ctx, 4*time.Second)
	defer cancel()
	done := make(chan roxiProbeSample, 1)
	go func() { done <- roxiProbeTLS(ctx, host, ip, direct, roots) }()
	via := roxiProbeTLS(ctx, host, ip, hy2, roots)
	return <-done, via
}

var roxiTesting atomic.Bool

// Failures are already classified by the probes. A successful comparison
// that rotates a CDN pin resets this target only; it is not a failed pair.
func (p *roxiProbeResponse) bind(info *statistic.TrackerInfo, grant context.Context, ip netip.Addr) bool {
	if p.Direct.Status != p.HY2.Status || (p.Direct.Status != "ok" && p.Direct.Status != "passive") {
		return true
	}
	valid, changed := tunnel.BindRoxiProbeResult(p.Generation, info, grant, ip)
	if changed {
		p.Direct, p.HY2 = roxiProbeSample{Status: "changed"}, roxiProbeSample{Status: "changed"}
	}
	return valid
}

func checkRoxiTarget(w http.ResponseWriter, r *http.Request) {
	hy2, ok := r.Context().Value(CtxKeyProxy).(C.Proxy)
	req, parsed := parseRoxiProbe(r.Body)
	if !ok || hy2.Name() != "HY2" || hy2.Type() != C.Hysteria2 || !parsed {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	info, automatic := tunnel.RoxiProbeInfo(req.Generation, req.ConnectionID)
	node, _, err := net.SplitHostPort(hy2.Addr())
	host, passive, valid := roxiProbeTarget(req.Host, info, node)
	if err != nil || !valid || (passive && !automatic) {
		w.WriteHeader(http.StatusConflict)
		return
	}
	grant, granted := tunnel.RoxiGrant(req.Generation, info)
	direct := tunnel.Proxies()["DIRECT"]
	if !granted || grant.Err() != nil || direct == nil || direct.Type() != C.Direct {
		w.WriteHeader(http.StatusConflict)
		return
	}
	if !roxiTesting.CompareAndSwap(false, true) {
		w.WriteHeader(http.StatusTooManyRequests)
		return
	}
	defer roxiTesting.Store(false)
	ctx, cancel := context.WithCancel(r.Context())
	defer cancel()
	stop := context.AfterFunc(grant, cancel)
	defer stop()
	if grant.Err() != nil {
		w.WriteHeader(http.StatusConflict)
		return
	}
	dns, stopDNS := context.WithTimeout(ctx, time.Second)
	nodes, err := resolver.LookupIPWithResolver(dns, node, resolver.ProxyServerHostResolver)
	var target netip.Addr
	if err == nil && len(nodes) > 0 {
		if info.Metadata.Host == "" {
			ip := info.Metadata.DstIP.Unmap()
			target = roxiProbeAddress([]netip.Addr{ip}, nodes, ip, tunnel.RoxiAllowsIP)
		} else if ips, e := resolver.LookupIPWithResolver(dns, host, resolver.DirectHostResolver); e == nil && dns.Err() == nil {
			target = roxiProbeAddress(ips, nodes, info.Metadata.DstIP, tunnel.RoxiAllowsIP)
		}
	}
	stopDNS()
	if grant.Err() != nil || ctx.Err() != nil || (!automatic && statistic.DefaultManager.Get(req.ConnectionID) == nil) {
		w.WriteHeader(http.StatusConflict)
		return
	}
	// No eligible destination means neither path was tested. Reporting
	// two failures would incorrectly suspend unrelated choices.
	if !target.IsValid() {
		w.WriteHeader(http.StatusConflict)
		return
	}
	response := roxiProbeResponse{Generation: req.Generation}
	if passive {
		// A literal address or port 80 says nothing about TLS support.
		// Leave reachability and performance to actual application traffic.
		response.Direct.Status, response.HY2.Status = "passive", "passive"
	} else {
		response.Direct, response.HY2 = roxiProbeBoth(ctx, host, target, roxiDialThrough(direct), roxiDialThrough(hy2), nil)
	}
	if !response.bind(info, grant, target) || grant.Err() != nil || ctx.Err() != nil {
		w.WriteHeader(http.StatusConflict)
		return
	}
	render.JSON(w, r, response)
}
