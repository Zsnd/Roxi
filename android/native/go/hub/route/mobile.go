package route

import (
	"time"

	"github.com/metacubex/chi"
	"github.com/metacubex/http"
)

// MobileController deliberately omits config writes, restarts, upgrades, files,
// browser access and websockets. The app supplies a fresh secret for each VPN.
func MobileController(secret string) *http.Server {
	r := chi.NewRouter()
	r.Use(authentication(secret))
	r.Use(func(next http.Handler) http.Handler {
		return http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
			if req.Header.Get("Upgrade") != "" || req.Header.Get("Origin") != "" {
				w.WriteHeader(http.StatusForbidden)
				return
			}
			w.Header().Set("Cache-Control", "no-store")
			next.ServeHTTP(w, req)
		})
	})
	r.Get("/version", version)
	r.Get("/configs", getConfigs)
	r.Get("/connections", getConnections)
	// Only the fixed diagnostic target may use the default resolver.
	r.Get("/dns/query", func(w http.ResponseWriter, req *http.Request) {
		if req.URL.RawQuery != "name=www.google.com&type=A" {
			http.NotFound(w, req)
			return
		}
		queryDNS(w, req)
	})
	r.Route("/proxies/{name}", func(r chi.Router) {
		r.Use(parseProxyName, findProxyByName)
		r.Use(func(next http.Handler) http.Handler {
			return http.HandlerFunc(func(w http.ResponseWriter, req *http.Request) {
				if !hasRoxiFlowProxy(req) {
					http.NotFound(w, req)
					return
				}
				next.ServeHTTP(w, req)
			})
		})
		r.Get("/", getProxy)
		r.Get("/delay", getProxyDelay)
		r.Post("/handshake", checkRoxiNode)
		r.Post("/health", checkRoxiHealth)
		r.Post("/route-test", checkRoxiTarget)
		r.Post("/rule-preview", previewRoxiDomain)
		r.Put("/route-choices", updateRoxiChoices)
		r.Get("/route-observations", getRoxiObservations)
	})
	return &http.Server{Handler: r, ReadHeaderTimeout: 3 * time.Second, ReadTimeout: 5 * time.Second, WriteTimeout: 20 * time.Second, IdleTimeout: 15 * time.Second, MaxHeaderBytes: 16 << 10}
}
