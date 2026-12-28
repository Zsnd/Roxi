package route

import (
	"context"
	"encoding/json"
	"strings"
	"testing"

	"github.com/metacubex/http/httptest"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/rules/common"
	"github.com/metacubex/mihomo/tunnel"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

func TestRoxiClosedOnlyOnDrain(t *testing.T) {
	statistic.DefaultManager.DrainRoxiClosed()
	statistic.DefaultManager.BeginRoxiDial().Failed(&C.Metadata{Host: "example.org", DstPort: 443}, nil, "HY2", context.DeadlineExceeded)
	for _, tc := range []struct {
		query string
		want  int
	}{
		{"", -1}, {"?drain=false", -1}, {"?drain=1", -1}, {"?drain=true", 1}, {"?drain=true", 0},
	} {
		rec := httptest.NewRecorder()
		getConnections(rec, httptest.NewRequest("GET", "/connections"+tc.query, nil))
		var doc struct {
			Closed []map[string]any `json:"closed"`
		}
		if rec.Code != 200 || json.Unmarshal(rec.Body.Bytes(), &doc) != nil {
			t.Fatal(rec.Code, rec.Body)
		}
		if tc.want < 0 {
			if strings.Contains(rec.Body.String(), `"closed"`) {
				t.Fatal("normal snapshot consumed history")
			}
			continue
		}
		if doc.Closed == nil || len(doc.Closed) != tc.want || rec.Header().Get("Cache-Control") != "no-store" {
			t.Fatal("invalid drain", rec.Body)
		}
		if tc.want > 0 {
			row := doc.Closed[0]
			if row["failure"] != "timeout" || row["id"] == nil || row["durationMs"] == nil || row["upload"] != float64(0) || row["download"] != float64(0) {
				t.Fatalf("unexpected schema: %+v", row)
			}
		}
	}
}

func TestRoxiDomainPreviewAPI(t *testing.T) {
	r, s, p := tunnel.UpdateRules([]C.Rule{common.NewDomainSuffix("example.org", "DIRECT"), common.NewMatch("HY2")}, nil, nil)
	defer tunnel.UpdateRules(r, s, p)
	post := func(name, body string) *httptest.ResponseRecorder {
		req := httptest.NewRequest("POST", "/", strings.NewReader(body))
		req = req.WithContext(context.WithValue(req.Context(), CtxKeyProxy, flowTestProxy{name: name}))
		rec := httptest.NewRecorder()
		previewRoxiDomain(rec, req)
		return rec
	}
	const body = `{"host":"a.example.org"}`
	for _, bad := range []string{"", "{}", body + "{}", strings.Repeat(" ", 1024) + body, `{"host":"a.example.org","mode":"dns"}`, `{"host":"https://a.example.org/"}`} {
		if post("HY2", bad).Code != 400 {
			t.Fatal("invalid preview accepted")
		}
	}
	if post("DIRECT", body).Code != 400 {
		t.Fatal("unexpected proxy")
	}
	got := post("HY2", body)
	var doc tunnel.RoxiPreview
	if got.Code != 200 || got.Header().Get("Cache-Control") != "no-store" || json.Unmarshal(got.Body.Bytes(), &doc) != nil || doc.Exit != "DIRECT" || doc.Adaptive || len(doc.Matches) != 1 || doc.Matches[0] != "DOMAIN-SUFFIX,example.org,DIRECT" {
		t.Fatal(got.Code, got.Body)
	}
}
