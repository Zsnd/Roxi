package outbound

import (
	"context"

	C "github.com/metacubex/mihomo/constant"
)

// ProbeRoxiBackup never registers the candidate as an active proxy. The
// regular constructor retains the same socket protection, resolver and TLS
// verification (including fingerprint pinning) as the main HY2 adapter.
func ProbeRoxiBackup(ctx context.Context, option Hysteria2Option, pem string) bool {
	if ctx.Err() != nil || option.SkipCertVerify || pem != "" && option.Fingerprint != "" {
		return false
	}
	h, err := NewHysteria2(option)
	if err != nil {
		return false
	}
	defer h.Close()
	if pem != "" {
		// NewHysteria2 captured the default system/embedded pool. Never add
		// this node's CA to it, even briefly. Replace the undialed client.
		options := h.client.options
		options.TLSConfig = options.TLSConfig.Clone()
		options.TLSConfig.RootCAs = options.TLSConfig.RootCAs.Clone()
		if !options.TLSConfig.RootCAs.AppendCertsFromPEM([]byte(pem)) {
			return false
		}
		session, err := newRoxiSession(options)
		if err != nil {
			return false
		}
		_ = h.Close()
		h.client.active = session
	}
	conn, err := h.DialContext(ctx, &C.Metadata{NetWork: C.TCP, Type: C.INNER})
	if err != nil {
		return false
	}
	// HY2 writes a target only on the first stream write. Close after auth.
	_ = conn.Close()
	return ctx.Err() == nil
}
