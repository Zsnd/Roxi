# Mihomo for Roxi

Roxi uses a modified build of [MetaCubeX/mihomo v1.19.36](https://github.com/MetaCubeX/mihomo/tree/v1.19.36).
The changes in `v1.19.36-roxi.7` are dated 2027-01-01. The upstream [license](LICENSE) applies.

## Changes

- `tunnel/roxi_step.go`, `roxi_learning.go` and `roxi_assess.go` run a single
  decision engine for both platforms. Android calls it through JNI and Windows
  uses authenticated `POST /proxies/HY2/route-step`. Only local snapshots supply
  evidence. The platform owns consent, network changes and encrypted storage.
  The core checks each proposal against the live slot and generation before use.

- The local controller supports a domain-only rule preview and bounded
  in-memory history of completed connections and connection failures. No
  payloads or raw network error messages are retained in that history.
- `tunnel/roxi_targets.csv` holds the routing regression cases. The scripts
  copy the repository's `tests/fixtures/loopback.json` to
  `tunnel/testdata/roxi_loopback.json` for the same transfer replay on both platforms.

- `adapter/outbound/direct.go` applies the current network's IPv4-only hint
  after a DIRECT decision. It skips public IPv6 literals and uses IPv4 for
  public names. Windows updates the hint via the authenticated local
  `PUT /proxies/DIRECT/ip-stack?ipv4-only=true|false` endpoint. Android sets
  it per session. Neither changes the HY2 relay or its target addresses.
  Automatic direct dials still require all answers to pass the rule checks.
  Windows also stops retrying an unreachable literal IPv6 route.
- `tunnel/statistic/` counts TCP and UDP bytes by actual exit, including
  short-lived connections. TUN and SOCKS5 UDP mappings distinguish destinations
  even when one socket uses multiple exits. The memory and connection endpoints
  share an atomic RSS measurement.
- `hub/route/proxies.go` adds the authenticated local endpoint
  `POST /proxies/HY2/handshake`. It opens and closes a stream on the authenticated
  Hysteria 2 session without sending a request or a target address. It may reuse
  an existing session. Startup checks still use this endpoint.
- `POST /proxies/HY2/health` runs an independent HY2 authentication on both
  platforms. `adapter/outbound/hysteria2.go` delegates TCP and UDP session
  selection to `roxi_hy2.go`. A FIN on an empty stream solicits a response on
  the original path. The check waits up to four seconds for a peer FIN or
  RESET_STREAM on that specific stream. Unrelated inbound traffic cannot
  mask a broken uplink. New authentication has up to seven seconds. The
  candidate uses the same dialer and trust settings. It takes over only
  when the old path is silent or closed and the check is still current.
  Healthy sessions stay in use. No application data is replayed.
- `tunnel/roxi_adaptive.go` limits automatic learning to eligible TCP connections
  that reach the final `MATCH,HY2` in rule mode. User rules and remote lists take
  priority. HTTPS can use independent TLS probes. HTTP and IP literals rely on
  application traffic. DNS-based direct routing requires every public answer to
  match a direct rule.
- `tunnel/roxi_memory.go` keeps up to 64 confirmed preferences separately from
  128 observation slots. The controller scopes them to a network and node.
  Address changes and repeated failures invalidate direct choices. The core
  returns pending withdrawals to the controller when a session closes.
- `tunnel/roxi_budget.go` bounds address checks and direct setup together.
  A slow attempt can prewarm the HY2 session without sending a target or
  application data. A failed initial application write is never replayed.
- `tunnel/statistic/roxi_delivery.go` includes setup in early response times,
  and restarts throughput sampling after an idle gap.
- `tunnel/roxi_health.go` and `tunnel/roxi_recheck.go` compare sustained
  delivery and response degradation on future natural connections. A short
  response can be retried after 15 seconds with at most three opportunities
  in ten minutes. Existing connections stay on their original routes.

## Build from source

In the Roxi repository, run `pwsh -File scripts/build-core.ps1`. This downloads
the pinned upstream archive and Go toolchain into the workspace if absent, copies
the listed Go overlay files into the unpacked source tree, and verifies the build.
The Roxi runtime includes the resulting source tree as `mihomo-source.tar.gz`,
including LICENSE, go.mod, go.sum and this file as ROXI.md.

To rebuild the bundled source directly, unpack the archive and run the commands
below from the directory containing go.mod using Go 1.26.12 for Windows amd64.

```powershell
$env:CGO_ENABLED='0'
$env:GOOS='windows'
$env:GOARCH='amd64'
$env:GOAMD64='v1'
$env:GOTOOLCHAIN='local'
$env:GOWORK='off'
$env:GOMAXPROCS='3'
go test -tags with_gvisor -trimpath -mod=readonly ./tunnel/statistic
go test -tags with_gvisor -trimpath -mod=readonly ./tunnel ./hub/route ./adapter/outbound -run '^TestRoxi'
$env:ROXI_DOWNLOAD_TEST='1'
go test -v -count=1 -tags with_gvisor -trimpath -mod=readonly ./tunnel -run '^TestRoxiDownload$'
go build -tags with_gvisor -mod=readonly -buildvcs=false -trimpath -ldflags '-X github.com/metacubex/mihomo/constant.Version=v1.19.36-roxi.7 -w -s -buildid=' -o mihomo.exe .
```

For a new revision, recheck the Hysteria 2 lazy first-write contract and rerun
the Rust authenticated loopback tests before updating pinned checksums.
