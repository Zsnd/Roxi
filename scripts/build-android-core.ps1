#Requires -Version 7.0
# Run via pwsh -File so the cross-compiler environment is process-local.
[CmdletBinding()]
param(
    [string]$Sdk = $(if ($env:ANDROID_HOME) { $env:ANDROID_HOME } elseif ($env:ANDROID_SDK_ROOT) { $env:ANDROID_SDK_ROOT } else { Join-Path $env:LOCALAPPDATA 'Android\Sdk' }),
    [string]$NdkVersion = '27.0.12077973',
    [switch]$TestOnly,
    [switch]$SkipTests
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/core-source.ps1"
$root = Split-Path $PSScriptRoot -Parent
$cache = (New-Item -ItemType Directory -Force -Path (Join-Path $root '.tools')).FullName
$mobile = Join-Path $root 'android/native/go'
$llvm = Join-Path $Sdk "ndk/$NdkVersion/toolchains/llvm/prebuilt/windows-x86_64/bin"

function Get-PinnedAndroidSource([string]$Name, [string]$Url, [string]$Hash) {
    $file = Join-Path $cache $Name
    if ((Test-Path -LiteralPath $file -PathType Leaf) -and
        (Get-FileHash -LiteralPath $file).Hash -eq $Hash) { return $file }
    $partial = "$file.$([guid]::NewGuid().ToString('N')).partial"
    try {
        Invoke-WebRequest -Uri $Url -OutFile $partial -TimeoutSec 300
        if ((Get-FileHash -LiteralPath $partial).Hash -ne $Hash) { throw "Checksum mismatch for $Name" }
        [IO.File]::Move($partial, $file, $true)
    } finally {
        if (Test-Path -LiteralPath $partial -PathType Leaf) { Remove-Item -LiteralPath $partial -Force }
    }
    return $file
}

$source = Get-PinnedAndroidSource 'mihomo-v1.19.36.tar.gz' 'https://codeload.github.com/MetaCubeX/mihomo/tar.gz/refs/tags/v1.19.36' '5aa7833cb1aa17b39131f6423da2c87180d7a7e18a556634b3339b809b00122a'
$env:GOROOT = Join-Path $cache 'go'
$go = Join-Path $env:GOROOT 'bin/go.exe'
if (!(Test-Path -LiteralPath $go)) {
    $toolchain = Get-PinnedAndroidSource 'go1.26.12.windows-amd64.zip' 'https://dl.google.com/go/go1.26.12.windows-amd64.zip' '9c7ccefaccc9865cc5493fb02f6eddc053d45acbc6e86f30ab6c400613d7fcf4'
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
$env:CGO_ENABLED = '0'
$env:GOMAXPROCS = '4'
if ((& $go version) -ne 'go version go1.26.12 windows/amd64') { throw 'Unexpected Go toolchain version' }
$name = 'android-go-' + [guid]::NewGuid().ToString('N')
$work = (New-Item -ItemType Directory -Path (Join-Path $cache $name)).FullName
try {
    tar.exe -xzf $source -C $work
    if ($LASTEXITCODE -ne 0) { throw 'Source extraction failed' }
    $tree = Join-Path $work 'mihomo-1.19.36'
    $overlay = Get-RoxiCoreOverlay "$root/core"
    foreach ($file in (Get-ChildItem -LiteralPath $mobile -File -Recurse)) {
        $overlay[[IO.Path]::GetRelativePath($mobile, $file.FullName)] = $file.FullName
    }
    foreach ($file in $overlay.Keys) {
        $target = Join-Path $tree $file
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($target)) | Out-Null
        Copy-Item -LiteralPath $overlay[$file] -Destination $target -Force
    }
    Push-Location -LiteralPath $tree
    try {
        $options = @('-tags', 'with_gvisor,cmfa', '-mod=readonly', '-buildvcs=false', '-trimpath')
        if (!$SkipTests -or $TestOnly) {
            $env:ROXI_TEST_RULES = Join-Path $root 'android/app/src/main/assets/rules'
            if (!(Test-Path -LiteralPath "$env:ROXI_TEST_RULES/cn-domain.mrs") -or
                !(Test-Path -LiteralPath "$env:ROXI_TEST_RULES/google.mrs")) {
                $env:ROXI_TEST_RULES = Join-Path $root 'runtime'
            }
            & $go test @options -count=1 -run '^TestRoxi' ./tunnel ./tunnel/statistic ./adapter/outbound
            if ($LASTEXITCODE -ne 0) { throw 'Shared routing tests failed' }
            & $go test @options -count=1 ./cmd/roxi
            if ($LASTEXITCODE -ne 0) { throw 'Embedded engine tests failed' }
        }
        if ($TestOnly) { return }
        $env:GOOS = 'android'
        $env:GOARCH = 'arm64'
        $env:CGO_ENABLED = '1'
        $env:CC = Join-Path $llvm 'aarch64-linux-android29-clang.cmd'
        $env:CXX = Join-Path $llvm 'aarch64-linux-android29-clang++.cmd'
        if (!(Test-Path -LiteralPath $env:CC)) { throw "Android NDK $NdkVersion is required in $Sdk" }
        $entry = Join-Path $work 'libroxi.so'
        $link = "-X github.com/metacubex/mihomo/constant.Version=$RoxiCoreVersion -w -s -buildid= -extldflags=-Wl,-z,max-page-size=16384"
        & $go build @options -buildmode=c-shared -ldflags $link -o $entry ./cmd/roxi
        if ($LASTEXITCODE -ne 0) { throw 'Android core build failed' }
        $elf = & "$llvm/llvm-readelf.exe" --wide --program-headers --file-header --dyn-syms $entry
        $segments = @($elf | Where-Object { $_ -match '^\s*LOAD\s' })
        if ($LASTEXITCODE -ne 0 -or !($elf -match 'Machine:\s+AArch64') -or !$segments.Count -or ($segments -notmatch '0x4000\s*$')) {
            throw 'Expected 16 KiB-aligned AArch64 library'
        }
        foreach ($method in @('start', 'stop', 'pauseForReload', 'resetNetwork', 'validateRules', 'updateRules', 'updateDNS', 'suspendAdaptive',
                              'pollStats', 'drainClosed', 'adaptiveStep', 'probeBackup', 'cancelBackup')) {
            if (!($elf -match "Java_dev_roxi_app_Native_$method$")) { throw "Missing JNI function $method" }
        }
        $dest = (New-Item -ItemType Directory -Force -Path (Join-Path $root 'android/app/src/main/jniLibs/arm64-v8a')).FullName
        Copy-Item -LiteralPath $entry -Destination $dest -Force
        Get-FileHash -LiteralPath "$dest/libroxi.so"
    } finally {
        Pop-Location
    }
} finally {
    $created = Get-Item -LiteralPath $work
    if ($created.Parent.FullName -ne $cache -or $created.Name -ne $name -or
        $created.Attributes.HasFlag([IO.FileAttributes]::ReparsePoint) -or
        (Resolve-Path -LiteralPath $work).Path -ne (Join-Path $cache $name)) {
        throw 'Unexpected Android temporary directory.'
    }
    Remove-Item -LiteralPath $created.FullName -Recurse -Force
}
