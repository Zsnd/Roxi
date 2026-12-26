[CmdletBinding()]
param(
    [string] $Sdk = $env:ANDROID_HOME,
    [string] $NdkVersion = '27.0.12077973',
    [switch] $Offline
)
$ErrorActionPreference = 'Stop'
if (-not $Sdk) { $Sdk = $env:ANDROID_SDK_ROOT }
if (-not $Sdk) { $Sdk = Join-Path $env:LOCALAPPDATA 'Android\Sdk' }
$toolchain = Join-Path $Sdk "ndk\$NdkVersion\toolchains\llvm\prebuilt\windows-x86_64\bin"
$clang = Join-Path $toolchain 'clang.exe'
if (-not (Test-Path -LiteralPath $clang)) {
    throw "Android NDK $NdkVersion is missing from $Sdk"
}

$root = Split-Path -Parent $PSScriptRoot
$crate = Join-Path $root 'android\native\rust'
$target = 'aarch64-linux-android'
$targetDir = Join-Path $crate 'target'
$library = Join-Path $targetDir "$target\release\libroxi_adaptive.so"
$jniLibs = Join-Path $root 'android\app\src\main\jniLibs\arm64-v8a'

$previousLinker = $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER
$previousFlags = $env:CARGO_ENCODED_RUSTFLAGS
try {
    # Avoid the Windows length limit of the NDK's target-specific .cmd wrapper.
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $clang
    $env:CARGO_ENCODED_RUSTFLAGS = @(
        '-Clink-arg=--target=aarch64-linux-android29'
        '-Clink-arg=-Wl,-z,max-page-size=16384'
        "--remap-path-prefix=$env:USERPROFILE\.cargo=/cargo"
        "--remap-path-prefix=$env:USERPROFILE\.rustup=/rustup"
        "--remap-path-prefix=$root=/roxi"
    ) -join [char]31
    $arguments = @('build', '--release', '--locked', '--lib', '--target', $target,
        '--manifest-path', (Join-Path $crate 'Cargo.toml'), '--target-dir', $targetDir)
    if ($Offline) { $arguments += '--offline' }
    & cargo @arguments
    if ($LASTEXITCODE -ne 0) { throw 'Rust build failed. Ensure rustup target add aarch64-linux-android has been run.' }
} finally {
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $previousLinker
    $env:CARGO_ENCODED_RUSTFLAGS = $previousFlags
}

$headers = & (Join-Path $toolchain 'llvm-readelf.exe') -lW $library
$loads = @($headers | Where-Object { $_ -match '^\s*LOAD\s' })
if ($LASTEXITCODE -ne 0 -or !$loads.Count -or ($loads | Where-Object { $_ -notmatch '\s0x4000\s*$' })) {
    throw 'Rust ELF segments do not have the expected 16 KiB page alignment.'
}
$exports = & (Join-Path $toolchain 'llvm-nm.exe') -D --defined-only $library
if ($LASTEXITCODE -ne 0) { throw 'Could not read JNI exports.' }
foreach ($method in 'begin', 'tick', 'close') {
    if (-not ($exports -match " Java_dev_roxi_app_Adaptive_$method$")) {
        throw "Missing Adaptive.$method JNI export."
    }
}

$null = New-Item -ItemType Directory -Force -Path $jniLibs
Copy-Item -LiteralPath $library -Destination $jniLibs -Force
Write-Output "Built $jniLibs\libroxi_adaptive.so"
