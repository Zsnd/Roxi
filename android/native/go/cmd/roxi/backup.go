package main

import (
	"context"
	"encoding/json"
	"io"
	"strings"
	"time"

	"github.com/metacubex/mihomo/adapter/outbound"
)

// Only the app-generated HY2 fields are accepted. No file references,
// alternate dialers, TLS overrides or arbitrary Mihomo config are parsed.
type backupRequest struct {
	ID           int64  `json:"id"`
	Token        string `json:"token"`
	Name         string `json:"name"`
	Type         string `json:"type"`
	Server       string `json:"server"`
	Port         int    `json:"port"`
	Password     string `json:"password"`
	UDP          bool   `json:"udp"`
	SkipVerify   bool   `json:"skip-cert-verify"`
	SNI          string `json:"sni"`
	Fingerprint  string `json:"fingerprint"`
	CA           string `json:"ca"`
	Obfs         string `json:"obfs"`
	ObfsPassword string `json:"obfs-password"`
	Up           string `json:"up"`
	Down         string `json:"down"`
}

type backupDial struct {
	cancel context.CancelFunc
	done   chan struct{}
}

func probeBackup(payload string) (ok bool) {
	if len(payload) > 512<<10 {
		return false
	}
	var r backupRequest
	decoder := json.NewDecoder(strings.NewReader(payload))
	decoder.DisallowUnknownFields()
	if decoder.Decode(&r) != nil || decoder.Decode(nil) != io.EOF ||
		r.ID <= 0 || r.Name != "HY2" || r.Type != "hysteria2" || !r.UDP || r.SkipVerify ||
		r.Server == "" || r.Port < 1 || r.Port > 65535 || strings.TrimSpace(r.Password) == "" ||
		len(r.CA) > 131072 || strings.Contains(r.CA, "PRIVATE KEY") ||
		r.Obfs != "" && r.Obfs != "salamander" || (r.Obfs == "") != (r.ObfsPassword == "") {
		return false
	}

	service.Lock()
	if service.server == nil || r.Token != service.token || r.ID <= service.backupID {
		service.Unlock()
		return false
	}
	stopBackupLocked()
	service.backupID = r.ID
	ctx, cancel := context.WithTimeout(context.Background(), 7*time.Second)
	dial := &backupDial{cancel: cancel, done: make(chan struct{})}
	service.backup = dial
	service.Unlock()

	defer func() {
		if recover() != nil {
			ok = false
		}
		// Shutdown may hold service.Lock while draining socket callbacks.
		// Signal that all I/O has stopped before reacquiring the lock.
		close(dial.done)
		service.Lock()
		ok = ok && service.backup == dial && ctx.Err() == nil
		if service.backup == dial {
			service.backup = nil
		}
		service.Unlock()
		cancel()
	}()
	return outbound.ProbeRoxiBackup(ctx, outbound.Hysteria2Option{
		Name: "HY2", Server: r.Server, Port: r.Port, Password: r.Password,
		SNI: r.SNI, Fingerprint: r.Fingerprint, Up: r.Up, Down: r.Down,
		Obfs: r.Obfs, ObfsPassword: r.ObfsPassword,
	}, r.CA)
}

// IDs increase across VPN restarts. A cancel may precede dispatch on the
// worker, and a late cancel must not interrupt a newer candidate.
func cancelBackup(id int64) {
	service.Lock()
	defer service.Unlock()
	if id > 0 && id >= service.backupID {
		service.backupID = id
		if service.backup != nil {
			service.backup.cancel()
		}
	}
}

func stopBackupLocked() {
	if dial := service.backup; dial != nil {
		dial.cancel()
		<-dial.done
		service.backup = nil
	}
}
