package route

import (
	"context"
	"encoding/json"
	"fmt"
	"strings"
	"testing"

	"github.com/metacubex/http/httptest"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/tunnel"
)

type flowTestProxy struct {
	C.Proxy
	name string
}

func (p flowTestProxy) Name() string        { return p.name }
func (p flowTestProxy) Type() C.AdapterType { return C.Hysteria2 }

func TestRoxiFlowControl(t *testing.T) {
	run := func(name, method, payload string) *httptest.ResponseRecorder {
		req := httptest.NewRequest(method, "/", strings.NewReader(payload))
		req = req.WithContext(context.WithValue(req.Context(), CtxKeyProxy, flowTestProxy{name: name}))
		w := httptest.NewRecorder()
		if method == "GET" {
			getRoxiObservations(w, req)
		} else {
			updateRoxiChoices(w, req)
		}
		return w
	}
	for _, payload := range []string{"", "{}", `{"generation":-1}`, `{"generation":1,"keys":[]}`, `{"generation":1,"choices":[]}{}`, `{"generation":1,"choices":null}`} {
		if r := run("HY2", "PUT", payload); r.Code < 400 {
			t.Fatal("invalid payload accepted", payload)
		}
	}
	if run("OTHER", "GET", "").Code < 400 || run("OTHER", "PUT", `{"generation":1,"choices":[]}`).Code < 400 {
		t.Fatal("accepted non-HY2")
	}
	gen := tunnel.RoxiSnapshot().Generation + 2
	pack := func(g uint64) string { return fmt.Sprintf(`{"generation":%d,"choices":[]}`, g) }
	if r := run("HY2", "PUT", pack(gen)); r.Code != 204 {
		t.Fatal(r.Code, r.Body)
	}
	if r := run("HY2", "PUT", pack(gen-1)); r.Code != 409 {
		t.Fatal(r.Code, r.Body)
	}
	s := run("HY2", "GET", "")
	var doc struct {
		Generation uint64 `json:"generation"`
		Samples    []any  `json:"samples"`
		States     []any  `json:"states"`
	}
	if s.Code != 200 || json.Unmarshal(s.Body.Bytes(), &doc) != nil || doc.Generation != gen || doc.Samples == nil || doc.States == nil {
		t.Fatal(s.Code, s.Body)
	}
	drain := fmt.Sprintf(`{"generation":%d,"drain":true,"choices":[]}`, gen)
	for i := 0; i < 2; i++ {
		resp := run("HY2", "PUT", drain)
		var receipt struct {
			Generation uint64
			Revoked    []any
		}
		if resp.Code != 200 || json.Unmarshal(resp.Body.Bytes(), &receipt) != nil || receipt.Generation != gen-1 || receipt.Revoked == nil {
			t.Fatal("missing drain acknowledgement", resp.Code, resp.Body)
		}
	}
}
