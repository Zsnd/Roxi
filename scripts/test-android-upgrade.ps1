#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidatePattern('^[A-Za-z0-9_][A-Za-z0-9_.:-]{0,190}$')]
    [string] $Serial,
    [string] $Apk,
    [ValidatePattern('^[0-9a-fA-F]{64}$')]
    [string] $ExpectedSha256,
    [switch] $Install,
    [string] $Sdk = $env:ANDROID_HOME,
    [string] $BuildToolsVersion = '36.0.0'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$cargo = Get-Content -Raw -LiteralPath "$root/Cargo.toml"
$gradle = Get-Content -Raw -LiteralPath "$root/android/app/build.gradle"
$version = [regex]::Match($cargo, '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)"\s*$').Groups[1].Value
$versionCode = [regex]::Match($gradle, '(?m)^\s*versionCode\s*=\s*(\d+)').Groups[1].Value
$signer = (Get-Content -Raw -LiteralPath "$root/android/release-cert.sha256").Trim()
if (!$version -or !$versionCode -or $signer -notmatch '^[0-9a-f]{64}$') {
    throw 'Invalid project version or release signing certificate digest.'
}
if (!$Apk) { $Apk = "$root/dist/Roxi-$version-android-arm64.apk" }
$Apk = (Get-Item -LiteralPath $Apk).FullName
if (!$ExpectedSha256) {
    $checksum = (Get-Content -Raw -LiteralPath "$Apk.sha256").Trim()
    $name = [regex]::Escape([IO.Path]::GetFileName($Apk))
    if ($checksum -cnotmatch "^([0-9a-fA-F]{64})[ \t]+\*?$name$") {
        throw 'Invalid APK checksum file or mismatched file name.'
    }
    $ExpectedSha256 = $Matches[1]
}
if (!$Sdk) { $Sdk = $env:ANDROID_SDK_ROOT }
if (!$Sdk) { $Sdk = Join-Path $env:LOCALAPPDATA 'Android/Sdk' }
$adb = Join-Path $Sdk 'platform-tools/adb.exe'
$tools = Join-Path $Sdk "build-tools/$BuildToolsVersion"
$java = (Get-Command java.exe -CommandType Application | Select-Object -First 1).Source
foreach ($file in $adb, "$tools/aapt2.exe", "$tools/lib/apksigner.jar") {
    if (!(Test-Path -LiteralPath $file -PathType Leaf)) { throw 'Android SDK tools missing.' }
}

# Never echo adb, dumpsys, or certificate output. It can include device and profile identifiers.
function Invoke-Checked([string] $Program, [string[]] $ToolArgs, [string] $Action) {
    $PSNativeCommandUseErrorActionPreference = $false
    $output = & $Program @ToolArgs 2>&1
    if ($LASTEXITCODE -ne 0) { throw "$Action failed (exit $LASTEXITCODE)." }
    return ($output -join [Environment]::NewLine).Trim()
}

function Invoke-Device([string[]] $DeviceArgs) {
    Invoke-Checked $adb (@('-s', $Serial) + $DeviceArgs) 'Device query'
}

function Assert-SingleDevice {
    $listing = Invoke-Checked $adb @('devices') 'Device enumeration'
    $devices = @($listing -split '\r?\n' | Where-Object {
        $_.Trim() -and $_ -notmatch '^(List of devices attached|\* daemon )'
    })
    if ($devices.Count -ne 1 -or $devices[0] -cnotmatch '^(\S+)\s+device\s*$' -or
        $Matches[1] -cne $Serial) {
        throw 'Connect exactly one authorized device matching -Serial.'
    }
    if ((Invoke-Device @('shell', 'am', 'get-current-user')) -cne '0') {
        throw 'Only the primary Android user (0) is supported.'
    }
}

function Get-ApkIdentity([string] $File) {
    $signature = Invoke-Checked $java @('-jar', "$tools/lib/apksigner.jar", 'verify',
        '--verbose', '--print-certs', $File) 'APK signature verification'
    $certs = [regex]::Matches($signature, '(?m)^Signer #\d+ certificate SHA-256 digest: (\w+)\s*$')
    if ($signature -notmatch '(?m)^Verified using v[23].*: true\s*$' -or
        $certs.Count -ne 1 -or $certs[0].Groups[1].Value -ine $signer) {
        throw 'Expected the unique Roxi release certificate and APK Signature Scheme v2 or v3.'
    }
    $badging = Invoke-Checked "$tools/aapt2.exe" @('dump', 'badging', $File) 'APK manifest check'
    if ($badging -match '(?m)^application-debuggable' -or
        $badging -cnotmatch "(?m)^package: name='dev\.roxi\.app' versionCode='(\d+)' versionName='([0-9A-Za-z.-]+)'") {
        throw 'Expected a non-debuggable dev.roxi.app APK.'
    }
    return [pscustomobject]@{ Code = [long]$Matches[1]; Version = $Matches[2] }
}

function Get-InstalledState([string] $Copy) {
    Assert-SingleDevice
    $path = Invoke-Device @('shell', 'pm', 'path', '--user', '0', 'dev.roxi.app')
    if ($path -cnotmatch '^package:(/data/app/[A-Za-z0-9_./=+~-]+/base\.apk)$') {
        throw 'Expected one installed dev.roxi.app base APK for user 0.'
    }
    $null = Invoke-Device @('pull', $Matches[1], $Copy)
    $identity = Get-ApkIdentity $Copy
    $uidLine = Invoke-Device @('shell', 'pm', 'list', 'packages', '-U', '--user', '0', 'dev.roxi.app')
    $uid = [regex]::Matches($uidLine, '(?m)^package:dev\.roxi\.app\s+uid:(\d+)\s*$')
    $info = Invoke-Device @('shell', 'dumpsys', 'package', 'dev.roxi.app')
    $user = [regex]::Match($info, '(?ms)^[ \t]*User 0:[^\r\n]*\binstalled=true\b.*?(?=^[ \t]*User \d+:|\z)')
    $timePattern = '(?m)^[ \t]*firstInstallTime=(\d{4}-\d\d-\d\d \d\d:\d\d:\d\d(?:\.\d+)?)\s*$'
    $times = [regex]::Matches($user.Value, $timePattern)
    # Older releases put firstInstallTime at package level.
    if ($times.Count -eq 0) { $times = [regex]::Matches($info, $timePattern) }
    $escaped = [regex]::Escape($identity.Version)
    if (!$user.Success -or $uid.Count -ne 1 -or $times.Count -ne 1 -or
        $info -cnotmatch "(?m)^\s*versionCode=$($identity.Code)\b" -or
        $info -cnotmatch "(?m)^\s*versionName=$escaped\s*$") {
        throw 'Incomplete user, UID, install time or installed version evidence.'
    }
    $services = Invoke-Device @('shell', 'dumpsys', 'activity', 'services', 'dev.roxi.app')
    if ($services -notmatch 'ACTIVITY MANAGER SERVICES|No services match') {
        throw 'Cannot inspect the Roxi service record.'
    }
    return [pscustomobject]@{
        Version = $identity.Version
        Code = $identity.Code
        Uid = $uid[0].Groups[1].Value
        FirstInstall = $times[0].Groups[1].Value
        Tunnel = $services -cmatch 'ServiceRecord\{[^\r\n]*\bu0 dev\.roxi\.app/(?:dev\.roxi\.app)?\.Tunnel\b'
    }
}

$work = Join-Path ([IO.Path]::GetTempPath()) ("roxi-upgrade-" + [guid]::NewGuid().ToString('N'))
$beforeFile = Join-Path $work 'before.apk'
$afterFile = Join-Path $work 'after.apk'
$inputFile = $null
$null = New-Item -ItemType Directory -Path $work
try {
    # Keep the verified input stable until adb has consumed it.
    $inputFile = [IO.File]::Open($Apk, 'Open', 'Read', 'Read')
    try {
        if ((Get-FileHash -InputStream $inputFile -Algorithm SHA256).Hash -ine $ExpectedSha256) {
            throw 'Candidate APK SHA-256 mismatch.'
        }
        $candidate = Get-ApkIdentity $Apk
        if ($candidate.Version -cne $version -or $candidate.Code -ne [long]$versionCode) {
            throw "Expected dev.roxi.app $version ($versionCode)."
        }
        Write-Host "Verified dev.roxi.app $version ($versionCode), SHA-256 and release signature."
        $before = Get-InstalledState $beforeFile
        Write-Host "Before: $($before.Version) ($($before.Code)), Tunnel service record: $($before.Tunnel)."
        if ($before.Code -ge $candidate.Code) { throw 'Upgrade requires a strictly older installed version code.' }
        if (!$Install) {
            Write-Host 'Preflight passed. No installation requested.'
            return
        }
        Assert-SingleDevice
        $result = Invoke-Checked $adb @('-s', $Serial, 'install', '-r', '--user', '0', $Apk) 'APK upgrade'
        if ($result -cnotmatch '(?m)^Success\s*$') { throw 'Package manager did not confirm installation.' }
        $after = Get-InstalledState $afterFile
        Write-Host "After: $($after.Version) ($($after.Code)), Tunnel service record: $($after.Tunnel)."
        if ($after.Version -cne $candidate.Version -or $after.Code -ne $candidate.Code -or
            (Get-FileHash -Algorithm SHA256 -LiteralPath $afterFile).Hash -ine $ExpectedSha256) {
            throw 'Installed APK differs from the verified candidate.'
        }
        if ($before.Uid -cne $after.Uid -or $before.FirstInstall -cne $after.FirstInstall) {
            throw 'App UID or first install time changed.'
        }
        Write-Host 'Upgrade verified. Release signature, UID and first install time retained.'
    } finally {
        if ($null -ne $inputFile) { $inputFile.Dispose() }
    }
} finally {
    foreach ($file in $beforeFile, $afterFile) {
        if (Test-Path -LiteralPath $file -PathType Leaf) { Remove-Item -LiteralPath $file -Force }
    }
    [IO.Directory]::Delete($work, $false)
}
