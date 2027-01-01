#Requires -Version 7.0
[CmdletBinding()]
param(
    [switch] $SkipNative,
    [switch] $PrepareOnly,
    [switch] $Unsigned,
    [string] $KeyDirectory = (Join-Path $env:USERPROFILE '.android/Roxi'),
    [string] $Sdk = $env:ANDROID_HOME,
    [string] $NdkVersion = '27.0.12077973',
    [string] $BuildToolsVersion = '36.0.0',
    [string] $Gradle,
    [string[]] $GradleArgs = @()
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/core-source.ps1"
$root = Split-Path -Parent $PSScriptRoot
$android = Join-Path $root 'android'
$main = Join-Path $android 'app/src/main'
$assets = Join-Path $main 'assets'
$gradleConfig = Get-Content -Raw -LiteralPath (Join-Path $android 'app/build.gradle')
$manifest = Get-Content -Raw -LiteralPath "$root/Cargo.toml"
$version = [regex]::Match($manifest, '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)"\s*$').Groups[1].Value
$versionCode = [regex]::Match($gradleConfig, '(?m)^\s*versionCode\s*=\s*(\d+)').Groups[1].Value
if (!$version -or !$versionCode) { throw 'Missing Android version name or code.' }
$abi = 'arm64-v8a'
$native = @('libroxi.so')

# Match the desktop snapshot without building or replacing the Windows runtime.
$revision = '8b7549438a0fcd7d7c925b1d7fc0351402774eb6'
$licenseRevision = '1c2632157e3aa3e80c66d0ac74a9bc620a61e18d'
$gpl = '3972dc9744f6499f0f9b2dbf76696f2ae7ad8af9b23dde66d6af86c9dfb36986'
$rules = [ordered]@{
    'google.mrs'       = @('geosite/google',       'bbe551351d6cc3e134d461dc50293f636a32c843b3324d2da30745e1eda661a3')
    'cn-domain.mrs'    = @('geosite/cn',           '85e0713db039749e60644a20be14c02aef650b97178bde7a0625be16c324822e')
    'microsoft-cn.mrs' = @('geosite/microsoft@cn', 'ba61438136448454859e2eda5e1c0500a2415e6f794c4b0cdc35d2353b0bc009')
    'apple-cn.mrs'     = @('geosite/apple-cn',     'ec2428b5d5b56b235631305d605b4007bf7532d67fe264391587826b89f0de19')
    'gfw.mrs'          = @('geosite/gfw',          '67681102bc1d58a702289eea4ca7e5ca1e1b5b82d6a7098d3f292cd32bb26cea')
    'openai.mrs'       = @('geosite/openai',       'a37e5622d1d596981aadb799b2b20e9eccce02779b7fadb23f6a3574c58be7aa')
    'github.mrs'       = @('geosite/github',       'a0e1ab9018ff089483694748dba30d37a54954c855fe330d7e0965b77cb4a546')
    'cn-ip.mrs'        = @('geoip/cn',             '4eb1cd9f0d95c3fafd0dedf9f4b8b8307b4c4a965d332ad72217f4ad2778c247')
}
function Test-AssetDigest([string] $File, [string] $Digest) {
    (Test-Path -LiteralPath $File -PathType Leaf) -and
        (Get-FileHash -Algorithm SHA256 -LiteralPath $File).Hash -eq $Digest
}

function Initialize-AndroidAssets {
    $null = New-Item -ItemType Directory -Force -Path "$assets/rules", "$assets/licenses"
    foreach ($name in $rules.Keys) {
        $remote, $digest = $rules[$name]
        $dest = Join-Path $assets "rules/$name"
        if (Test-AssetDigest $dest $digest) { continue }
        $existing = Join-Path $root "runtime/$name"
        if (Test-AssetDigest $existing $digest) {
            Copy-Item -LiteralPath $existing -Destination $dest -Force
        } else {
            $temp = [IO.Path]::GetTempFileName()
            try {
                $url = "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/$revision/geo/$remote.mrs"
                Invoke-WebRequest -Uri $url -OutFile $temp -TimeoutSec 180
                if (!(Test-AssetDigest $temp $digest)) { throw "Digest mismatch for $name" }
                Copy-Item -LiteralPath $temp -Destination $dest -Force
            } finally { Remove-Item -LiteralPath $temp -Force -ErrorAction SilentlyContinue }
        }
    }
    # The pinned upstream licenses have identical SHA-256 digests.
    $license = Join-Path $root 'core/LICENSE'
    if (!(Test-AssetDigest $license $gpl)) { throw 'Unexpected upstream GPL text in core/LICENSE.' }
    foreach ($component in 'Mihomo', 'Rules') {
        Copy-Item -LiteralPath $license -Destination "$assets/licenses/$component-LICENSE.txt" -Force
    }
    @"
Roxi Android $version, arm64-v8a.
https://github.com/Zsnd/Roxi/tree/v$version
Mihomo $RoxiCoreVersion, modified for Android on $RoxiCoreModified.
Changes include VpnService integration, per-exit accounting, adaptive routing,
uplink-aware DIRECT address selection, fast failure for unreachable IPv6,
and validation of Google alongside the other bundled rule sets.
Build from the matching Roxi source tree using scripts/build-android-core.ps1,
the core/ and android/native/go/ overlays, and android/BUILD.md.
https://github.com/MetaCubeX/mihomo/tree/v1.19.36
https://github.com/MetaCubeX/mihomo/blob/v1.19.36/LICENSE
See Mihomo-LICENSE.txt.

MetaCubeX meta-rules-dat, $($rules.Count) bundled MRS rule sets.
https://github.com/MetaCubeX/meta-rules-dat/tree/$revision
https://github.com/MetaCubeX/meta-rules-dat/blob/$licenseRevision/LICENSE
See Rules-LICENSE.txt.
"@ | Set-Content -LiteralPath "$assets/licenses/SOURCES.txt" -Encoding utf8NoBOM
}

function Set-AndroidReleaseSignature([string] $InputApk, [string] $OutputApk) {
    # Keep credentials out of Gradle, process arguments, logs and build caches.
    $keystore = Join-Path $KeyDirectory 'release.p12'
    $protected = Join-Path $KeyDirectory 'release-password.dpapi'
    foreach ($file in $keystore, $protected) {
        if (!(Test-Path -LiteralPath $file -PathType Leaf)) {
            throw 'Release identity unavailable. Use -Unsigned for local builds.'
        }
    }
    $java = (Get-Command java.exe -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
    $process = [Diagnostics.Process]::new()
    $process.StartInfo.FileName = $java
    $process.StartInfo.UseShellExecute = $false
    $process.StartInfo.RedirectStandardInput = $true
    $process.StartInfo.CreateNoWindow = $true
    foreach ($argument in @('-jar', "$tools/lib/apksigner.jar", 'sign', '--ks', $keystore,
        '--ks-key-alias', 'roxi-release', '--ks-pass', 'stdin', '--v4-signing-enabled', 'false',
        '--out', $OutputApk, $InputApk)) {
        $process.StartInfo.ArgumentList.Add($argument)
    }
    $secret = [Security.Cryptography.ProtectedData]::Unprotect(
        [IO.File]::ReadAllBytes($protected), $null, [Security.Cryptography.DataProtectionScope]::CurrentUser)
    try {
        if (!$process.Start()) { throw 'Cannot start apksigner.' }
        $inputStream = $process.StandardInput.BaseStream
        $inputStream.Write($secret, 0, $secret.Length)
        $inputStream.WriteByte(10)
        $inputStream.Flush()
        $process.StandardInput.Close()
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) { throw 'Release signing failed.' }
    } finally {
        [Array]::Clear($secret, 0, $secret.Length)
        $process.Dispose()
    }
}

function Assert-AndroidPackage([string] $Apk) {
    $signatures = & "$tools/apksigner.bat" verify --verbose --print-certs $Apk
    if ($LASTEXITCODE -ne 0 -or !($signatures -match '^Verified using v[23].*: true\s*$')) {
        throw 'Release APK signature verification failed.'
    }
    $expectedSigner = (Get-Content -Raw -LiteralPath "$android/release-cert.sha256").Trim()
    $digests = @($signatures | Where-Object { $_ -match '^Signer #\d+ certificate SHA-256 digest:' })
    if ($expectedSigner -notmatch '^[0-9a-f]{64}$' -or $digests.Count -ne 1 -or
        $digests[0] -ine "Signer #1 certificate SHA-256 digest: $expectedSigner") {
        throw 'Unexpected APK signing identity. No APK will be published.'
    }
    Write-Host $digests[0]
    & "$tools/zipalign.exe" -c -P 16 4 $Apk
    if ($LASTEXITCODE -ne 0) { throw 'APK alignment check failed.' }
    $badging = & "$tools/aapt2.exe" dump badging $Apk
    $manifest = $badging -match '^package: '
    if ($LASTEXITCODE -ne 0 -or !$manifest -or !($manifest -match "name='dev\.roxi\.app'") -or
        !($manifest -match "versionName='$([regex]::Escape($version))'") -or
        !($manifest -match "versionCode='$versionCode'") -or ($badging -match '^application-debuggable')) {
        throw "Expected a non-debuggable dev.roxi.app $version ($versionCode) APK."
    }

    $zip = [IO.Compression.ZipFile]::OpenRead($Apk)
    try {
        $expected = @($rules.Keys | ForEach-Object { "rules/$_" }) +
            @('licenses/Mihomo-LICENSE.txt', 'licenses/Rules-LICENSE.txt', 'licenses/SOURCES.txt')
        foreach ($path in $expected) {
            $entry = $zip.GetEntry("assets/$path")
            if (!$entry) { throw "Missing APK asset $path" }
            $stream = $entry.Open()
            try { $hash = (Get-FileHash -InputStream $stream -Algorithm SHA256).Hash }
            finally { $stream.Dispose() }
            if (!(Test-AssetDigest (Join-Path $assets $path) $hash)) { throw "Stale APK asset $path" }
        }
        foreach ($lib in $native) {
            if (!$zip.GetEntry("lib/$abi/$lib")) { throw "Missing $lib in APK." }
        }
        if ($zip.GetEntry("lib/$abi/libroxi_adaptive.so")) { throw 'Unexpected legacy adaptive JNI library.' }
        # Check the libraries inside the final APK, including AndroidX dependencies.
        foreach ($entry in ($zip.Entries | Where-Object { $_.FullName -clike 'lib/*/*.so' })) {
            if ($entry.FullName -cnotmatch '^lib/arm64-v8a/[^/]+\.so$') {
                throw "Unexpected APK ABI: $($entry.FullName)"
            }
            $temp = [IO.Path]::GetTempFileName()
            try {
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $temp, $true)
                $headers = & $readelf -hlW $temp
                $loads = @($headers | Where-Object { $_ -match '^\s*LOAD\s' })
                if ($LASTEXITCODE -ne 0 -or !($headers -match 'Machine:\s+AArch64') -or
                    !$loads.Count -or ($loads -notmatch '\s0x(4000|10000)\s*$')) {
                    throw "Unexpected ELF architecture or page alignment in $($entry.Name)"
                }
            } finally { Remove-Item -LiteralPath $temp -Force -ErrorAction SilentlyContinue }
        }
    } finally { $zip.Dispose() }
}

Initialize-AndroidAssets
if ($PrepareOnly) { Write-Host "Prepared Android rules and licenses under $assets"; return }

if (!$Sdk) { $Sdk = $env:ANDROID_SDK_ROOT }
if (!$Sdk) { $Sdk = Join-Path $env:LOCALAPPDATA 'Android/Sdk' }
$Sdk = (Get-Item -LiteralPath $Sdk).FullName
$tools = Join-Path $Sdk "build-tools/$BuildToolsVersion"
$readelf = Join-Path $Sdk "ndk/$NdkVersion/toolchains/llvm/prebuilt/windows-x86_64/bin/llvm-readelf.exe"
foreach ($tool in "$tools/apksigner.bat", "$tools/aapt2.exe", "$tools/zipalign.exe", $readelf) {
    if (!(Test-Path -LiteralPath $tool -PathType Leaf)) { throw "Android tool missing: $tool" }
}

if (!$SkipNative) {
    & pwsh.exe -NoProfile -File "$PSScriptRoot/build-android-core.ps1" -Sdk $Sdk -NdkVersion $NdkVersion
    if ($LASTEXITCODE -ne 0) { throw 'build-android-core.ps1 failed.' }
}
foreach ($lib in $native) {
    $library = "$main/jniLibs/$abi/$lib"
    if (!(Test-Path -LiteralPath $library -PathType Leaf)) {
        throw "Missing $lib. Run without -SkipNative to rebuild."
    }
    # An older library can load successfully and fail only on the first timer tick.
    if ($SkipNative) {
        $exports = & $readelf --wide --dyn-syms $library
        if ($LASTEXITCODE -ne 0) { throw "Cannot inspect $lib." }
        $required = 'Native_pollStats','Native_drainClosed','Native_adaptiveStep','Native_probeBackup','Native_cancelBackup'
        foreach ($method in $required) {
            if (!($exports -match "\sJava_dev_roxi_app_${method}$")) {
                throw "Stale $lib (missing $method). Run without -SkipNative to rebuild."
            }
        }
        # Controller routes do not change JNI symbols. Reject pre-health
        # libraries even when all previously required exports are present.
        # Go's -X value ends with NUL. Match the terminator so .70 cannot satisfy .7.
        if (![Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($library)).Contains($RoxiCoreVersion + [char]0)) {
            throw "Stale $lib (expected $RoxiCoreVersion). Run without -SkipNative to rebuild."
        }
    }
}

if (!$Gradle) { $Gradle = Join-Path $android 'gradlew.bat' }
$oldHome = $env:ANDROID_HOME
Push-Location -LiteralPath $android
try {
    $env:ANDROID_HOME = $Sdk
    & $Gradle @GradleArgs ':app:testDebugUnitTest' ':app:assembleRelease'
    if ($LASTEXITCODE -ne 0) { throw 'Android release build or unit tests failed.' }
} finally {
    $env:ANDROID_HOME = $oldHome
    Pop-Location
}

$unsignedApk = Join-Path $android 'app/build/outputs/apk/release/app-release-unsigned.apk'
if (!(Test-Path -LiteralPath $unsignedApk -PathType Leaf)) { throw 'Missing unsigned APK.' }
& "$tools/zipalign.exe" -c -P 16 4 $unsignedApk
if ($LASTEXITCODE -ne 0) { throw 'APK is not aligned for signing.' }
if ($Unsigned) { Write-Host "Unsigned local build: $unsignedApk"; return }
$apk = Join-Path $android 'app/build/outputs/apk/release/roxi-signed.apk'
Set-AndroidReleaseSignature $unsignedApk $apk
Assert-AndroidPackage $apk
$dist = (New-Item -ItemType Directory -Force -Path (Join-Path $root 'dist')).FullName
$name = "Roxi-$version-android-arm64.apk"
$dest = Join-Path $dist $name
$hash = (Get-FileHash -LiteralPath $apk -Algorithm SHA256).Hash
Copy-Item -LiteralPath $apk -Destination $dest -Force
if (!(Test-AssetDigest $dest $hash)) { throw 'APK copy verification failed.' }
"$hash  $name" | Set-Content -LiteralPath "$dest.sha256" -Encoding ascii
Write-Host "Verified Android release: $dest"
Write-Host "SHA256 $hash"
