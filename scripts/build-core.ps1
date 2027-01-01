#Requires -Version 7.0
# Run as a child PowerShell process. The per-build environment stays local.
[CmdletBinding()]
param([string] $Destination = (Join-Path (Split-Path $PSScriptRoot -Parent) 'runtime'))
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/core-source.ps1"
$root = Split-Path $PSScriptRoot -Parent
$cache = (New-Item -ItemType Directory -Force -Path (Join-Path $root '.tools')).FullName
$dest = (New-Item -ItemType Directory -Force -Path $Destination).FullName

function Get-PinnedArchive([string]$Name, [string]$Url, [string]$Sha256) {
    $file = Join-Path $cache $Name
    if (!(Test-Path -LiteralPath $file) -or (Get-FileHash -LiteralPath $file).Hash -ne $Sha256) {
        Invoke-WebRequest -Uri $Url -OutFile $file -TimeoutSec 300
        if ((Get-FileHash -LiteralPath $file).Hash -ne $Sha256) { throw "Checksum mismatch for $Name" }
    }
    return $file
}

$source = Get-PinnedArchive 'mihomo-v1.19.36.tar.gz' 'https://codeload.github.com/MetaCubeX/mihomo/tar.gz/refs/tags/v1.19.36' '5aa7833cb1aa17b39131f6423da2c87180d7a7e18a556634b3339b809b00122a'
$toolchain = Get-PinnedArchive 'go1.26.12.windows-amd64.zip' 'https://dl.google.com/go/go1.26.12.windows-amd64.zip' '9c7ccefaccc9865cc5493fb02f6eddc053d45acbc6e86f30ab6c400613d7fcf4'
$env:GOROOT = Join-Path $cache 'go'
$go = Join-Path $env:GOROOT 'bin\go.exe'
if (!(Test-Path -LiteralPath $go)) {
    tar.exe -xf $toolchain -C $cache
    if ($LASTEXITCODE -ne 0) { throw 'Go extraction failed' }
}
$env:GOPATH = Join-Path $cache 'go-path'
$env:GOCACHE = Join-Path $cache 'go-cache'
$env:GOTOOLCHAIN = 'local'
$env:GOENV = 'off'
$env:GOWORK = 'off'
$env:GOOS = 'windows'
$env:GOARCH = 'amd64'
$env:GOAMD64 = 'v1'
$env:CGO_ENABLED = '0'
$env:GOMAXPROCS = '3'
if ((& $go version) -ne 'go version go1.26.12 windows/amd64') { throw 'Unexpected Go toolchain version' }

# Always start with a freshly extracted copy. Never package the working tree.
$work = (New-Item -ItemType Directory -Path (Join-Path $cache ('core-' + [guid]::NewGuid().ToString('N')))).FullName
tar.exe -xzf $source -C $work
if ($LASTEXITCODE -ne 0) { throw 'Source extraction failed' }
$tree = Join-Path $work 'mihomo-1.19.36'
$overlay = Get-RoxiCoreOverlay "$root/core"
foreach ($file in $overlay.Keys) {
    $target = Join-Path $tree $file
    [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target)) | Out-Null
    Copy-Item -LiteralPath $overlay[$file] -Destination $target -Force
}
Push-Location -LiteralPath $tree
try {
    # prepare-core verifies these files first. A standalone core build may
    # target an empty directory and must not inherit another tree's fixtures.
    $env:ROXI_TEST_RULES = $null
    $rules = 'google', 'cn-domain', 'microsoft-cn', 'apple-cn', 'gfw', 'openai', 'github', 'cn-ip'
    $missing = @($rules | Where-Object { !(Test-Path -LiteralPath "$dest/$_.mrs" -PathType Leaf) })
    if ($missing.Count -eq 0) {
        $env:ROXI_TEST_RULES = $dest
    } else {
        Write-Warning 'No complete rule snapshot in the core destination. Skipping the bundled MRS integration test.'
    }
    & $go test -count=1 -tags with_gvisor -trimpath -mod=readonly ./tunnel/statistic
    if ($LASTEXITCODE -ne 0) { throw 'Mihomo accounting tests failed' }
    & $go test -count=1 -tags with_gvisor -trimpath -mod=readonly ./tunnel ./hub/route ./adapter/outbound -run '^TestRoxi'
    if ($LASTEXITCODE -ne 0) { throw 'Roxi routing tests failed' }
    $exe = Join-Path $work 'mihomo.exe'
    & $go build -tags with_gvisor -mod=readonly -buildvcs=false -trimpath -ldflags "-X github.com/metacubex/mihomo/constant.Version=$RoxiCoreVersion -w -s -buildid=" -o $exe .
    if ($LASTEXITCODE -ne 0) { throw 'Mihomo build failed' }
    $actual = (Get-FileHash -LiteralPath $exe).Hash
    if ($actual -ne $RoxiCoreHash) {
        throw "Unexpected core SHA256 $actual"
    }
    $archive = Join-Path $work 'mihomo-source.tar.gz'
    tar.exe -czf $archive -C $work 'mihomo-1.19.36'
    if ($LASTEXITCODE -ne 0) { throw 'Source packaging failed' }
    Assert-RoxiCoreSource $archive "$root/core"
    Copy-Item -LiteralPath $archive,$exe -Destination $dest -Force
    Write-Host "Verified Roxi core SHA256 $actual"
} finally {
    Pop-Location
}
