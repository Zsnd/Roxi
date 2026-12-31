package route

import (
	"bytes"
	"encoding/json"
	"io"

	"github.com/metacubex/chi/render"
	"github.com/metacubex/http"
	C "github.com/metacubex/mihomo/constant"
	"github.com/metacubex/mihomo/tunnel"
)

func hasRoxiFlowProxy(r *http.Request) bool {
	p, ok := r.Context().Value(CtxKeyProxy).(C.Proxy)
	return ok && p.Name() == "HY2" && p.Type() == C.Hysteria2
}

func previewRoxiDomain(w http.ResponseWriter, r *http.Request) {
	if !hasRoxiFlowProxy(r) {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	var payload struct {
		Host string `json:"host"`
	}
	const limit = 1024
	data, err := io.ReadAll(io.LimitReader(r.Body, limit+1))
	if err != nil || len(data) > limit {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if decoder.Decode(&payload) != nil || decoder.Decode(new(any)) != io.EOF {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	result, ok := tunnel.PreviewRoxiDomain(payload.Host)
	if !ok {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	w.Header().Set("Cache-Control", "no-store")
	render.JSON(w, r, result)
}

func updateRoxiChoices(w http.ResponseWriter, r *http.Request) {
	if !hasRoxiFlowProxy(r) {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	var payload struct {
		Generation uint64              `json:"generation"`
		Automatic  bool                `json:"automatic"`
		Drain      bool                `json:"drain"`
		Choices    []tunnel.RoxiChoice `json:"choices"`
		Remembered []tunnel.RoxiSeed   `json:"remembered"`
	}
	const limit = 512 << 10
	data, err := io.ReadAll(io.LimitReader(r.Body, limit+1))
	if err != nil || len(data) > limit {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if decoder.Decode(&payload) != nil || decoder.Decode(new(any)) != io.EOF || payload.Generation == 0 || payload.Choices == nil {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	if payload.Drain {
		if payload.Automatic || len(payload.Remembered) > 0 || len(payload.Choices) > 0 || !tunnel.ApplyRoxiChoices(payload.Generation, nil) {
			w.WriteHeader(http.StatusConflict)
			return
		}
		closed := tunnel.RoxiSnapshot()
		if closed.Generation != payload.Generation {
			w.WriteHeader(http.StatusConflict)
			return
		}
		w.Header().Set("Cache-Control", "no-store")
		render.JSON(w, r, struct {
			Generation uint64                  `json:"generation"`
			Revoked    []tunnel.RoxiWithdrawal `json:"revoked"`
		}{payload.Generation - 1, append([]tunnel.RoxiWithdrawal{}, closed.Revoked...)})
		return
	}
	if len(payload.Remembered) > 0 {
		if !payload.Automatic || len(payload.Choices) != 0 || !tunnel.ApplyRoxiRemembered(payload.Generation, payload.Remembered) {
			w.WriteHeader(http.StatusConflict)
			return
		}
		w.WriteHeader(http.StatusNoContent)
		return
	}
	apply := tunnel.ApplyRoxiChoices
	if payload.Automatic {
		apply = tunnel.ApplyRoxiAutomatic
	}
	if !apply(payload.Generation, payload.Choices) {
		w.WriteHeader(http.StatusConflict)
		return
	}
	w.WriteHeader(http.StatusNoContent)
}

func stepRoxi(w http.ResponseWriter, r *http.Request) {
	if !hasRoxiFlowProxy(r) {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	const limit = 512 << 10
	data, err := io.ReadAll(io.LimitReader(r.Body, limit+1))
	var input tunnel.RoxiStepInput
	decoder := json.NewDecoder(bytes.NewReader(data))
	decoder.DisallowUnknownFields()
	if err != nil || len(data) > limit || decoder.Decode(&input) != nil || decoder.Decode(new(any)) != io.EOF || (!input.Begin && input.Sequence == 0) {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	output, err := tunnel.RoxiStep(input)
	if err == tunnel.ErrRoxiStepInput {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	if err != nil {
		w.WriteHeader(http.StatusConflict)
		return
	}
	w.Header().Set("Cache-Control", "no-store")
	render.JSON(w, r, output)
}

func getRoxiObservations(w http.ResponseWriter, r *http.Request) {
	if !hasRoxiFlowProxy(r) {
		w.WriteHeader(http.StatusBadRequest)
		return
	}
	w.Header().Set("Cache-Control", "no-store")
	render.JSON(w, r, tunnel.RoxiSnapshot())
}
