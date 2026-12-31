package main

import (
	"encoding/json"

	"github.com/metacubex/mihomo/tunnel"
	"github.com/metacubex/mihomo/tunnel/statistic"
)

// Kotlin serializes polls and lifetime changes. Fail fast if another caller
// is replacing the engine. Never report cached totals after Serve has exited.
func readMobile[T any](read func() T) (value T, ok bool) {
	if !service.TryLock() {
		return
	}
	defer service.Unlock()
	defer func() {
		if recover() != nil {
			ok = false
		}
	}()
	if service.server == nil || service.listener == nil || service.serveDone == nil {
		return
	}
	select {
	case <-service.serveDone:
		return
	default:
		return read(), true
	}
}

func pollStats() ([7]int64, bool) {
	return readMobile(statistic.DefaultManager.MobileStats)
}

func drainClosed() []byte {
	value, ok := readMobile(statistic.DefaultManager.DrainRoxiClosed)
	if !ok {
		return nil
	}
	data, _ := json.Marshal(value)
	return data
}

// Observations and samples stay in the engine. Only the requested presentation
// and actions for the current generation cross the JNI boundary.
func adaptiveStep(data []byte) []byte {
	var input tunnel.RoxiStepInput
	if len(data) > 512<<10 || json.Unmarshal(data, &input) != nil || input.Generation == 0 {
		return nil
	}
	output, ok := readMobile(func() *tunnel.RoxiStepOutput {
		value, err := tunnel.RoxiStep(input)
		if err != nil {
			return nil
		}
		return &value
	})
	if !ok || output == nil {
		return nil
	}
	response, _ := json.Marshal(output)
	return response
}
