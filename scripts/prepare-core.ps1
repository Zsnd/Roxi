#Requires -Version 5.1
<#
    Fetch the pinned upstream artifacts without installing a driver or running the core.
    Re-running after a successful fetch works offline. Prepare on the build machine,
    then ship the entire runtime/ directory beside Roxi.exe.
#>
[CmdletBinding()]
param([string] $Destination = (Join-Path (Split-Path $PSScriptRoot -Parent) 'runtime'))

$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/core-source.ps1"
Add-Type -AssemblyName System.IO.Compression.FileSystem
$Destination = (New-Item -ItemType Directory -Path $Destination -Force).FullName
$snapshot = '8b7549438a0fcd7d7c925b1d7fc0351402774eb6'
# The generated geo branch has no LICENSE file. Pin the matching file
# independently on the source branch so clean builds never follow master.
$rulesLicenseRevision = '1c2632157e3aa3e80c66d0ac74a9bc620a61e18d'
$rules = "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/$snapshot/geo"

function Test-ArtifactHash([string]$File, [string]$Digest) {
    (Test-Path -LiteralPath $File -PathType Leaf) -and
        ((Get-FileHash -LiteralPath $File -Algorithm SHA256).Hash -eq $Digest)
}

function Save-Artifact([string]$Url, [string]$Digest, [array]$Entries) {
    $missing = @($Entries | Where-Object {
        -not (Test-ArtifactHash (Join-Path $Destination $_.Name) $_.Sha256)
    })
    if ($missing.Count -eq 0) { return }
    Write-Host "Downloading $Url"
    $temp = Join-Path $Destination ([guid]::NewGuid().ToString('N') + '.part')
    $zip = $null
    try {
        Invoke-WebRequest -Uri $Url -UseBasicParsing -OutFile $temp -TimeoutSec 180
        if (-not (Test-ArtifactHash $temp $Digest)) { throw "SHA-256 mismatch for $Url" }
        foreach ($item in $missing) {
            $file = Join-Path $Destination $item.Name
            $stage = $temp + '.verified'
            if ($item.Member) {
                if (-not $zip) { $zip = [IO.Compression.ZipFile]::OpenRead($temp) }
                $entry = $zip.GetEntry($item.Member)
                if (-not $entry) { throw "Missing archive entry: $($item.Member)" }
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, $stage)
            } else {
                Copy-Item -LiteralPath $temp -Destination $stage
            }
            if (-not (Test-ArtifactHash $stage $item.Sha256)) { throw "Invalid file: $file" }
            Move-Item -LiteralPath $stage -Destination $file -Force
        }
    } finally {
        if ($zip) { $zip.Dispose() }
        Remove-Item -LiteralPath $temp, ($temp + '.verified') -Force -ErrorAction SilentlyContinue
    }
}

function Save-PlainFile([string]$Url, [string]$Digest, [string]$Name) {
    Save-Artifact $Url $Digest @(@{ Name = $Name; Sha256 = $Digest })
}

Save-Artifact 'https://www.wintun.net/builds/wintun-0.14.1.zip' '07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51' @(
    @{ Name = 'wintun.dll'; Member = 'wintun/bin/amd64/wintun.dll'; Sha256 = 'e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce' },
    @{ Name = 'Wintun-LICENSE.txt'; Member = 'wintun/LICENSE.txt'; Sha256 = '183adac21e7d96c508c8fd34d394b7b6708bc81564ad1bad61ab66143a008cd2' }
)
Save-PlainFile "$rules/geosite/google.mrs" 'bbe551351d6cc3e134d461dc50293f636a32c843b3324d2da30745e1eda661a3' 'google.mrs'
Save-PlainFile "$rules/geosite/cn.mrs" '85e0713db039749e60644a20be14c02aef650b97178bde7a0625be16c324822e' 'cn-domain.mrs'
Save-PlainFile "$rules/geosite/microsoft@cn.mrs" 'ba61438136448454859e2eda5e1c0500a2415e6f794c4b0cdc35d2353b0bc009' 'microsoft-cn.mrs'
Save-PlainFile "$rules/geosite/apple-cn.mrs" 'ec2428b5d5b56b235631305d605b4007bf7532d67fe264391587826b89f0de19' 'apple-cn.mrs'
Save-PlainFile "$rules/geosite/gfw.mrs" '67681102bc1d58a702289eea4ca7e5ca1e1b5b82d6a7098d3f292cd32bb26cea' 'gfw.mrs'
Save-PlainFile "$rules/geosite/openai.mrs" 'a37e5622d1d596981aadb799b2b20e9eccce02779b7fadb23f6a3574c58be7aa' 'openai.mrs'
Save-PlainFile "$rules/geosite/github.mrs" 'a0e1ab9018ff089483694748dba30d37a54954c855fe330d7e0965b77cb4a546' 'github.mrs'
Save-PlainFile "$rules/geoip/cn.mrs" '4eb1cd9f0d95c3fafd0dedf9f4b8b8307b4c4a965d332ad72217f4ad2778c247' 'cn-ip.mrs'

# Verify or repair the snapshot before the build runs the MRS routing tests.
$coreFile = Join-Path $Destination 'mihomo.exe'
$coreSource = Join-Path $Destination 'mihomo-source.tar.gz'
$overlayDir = Join-Path (Split-Path $PSScriptRoot -Parent) 'core'
$ready = Test-ArtifactHash $coreFile $RoxiCoreHash
if ($ready) {
    try { Assert-RoxiCoreSource $coreSource $overlayDir }
    catch {
        Write-Warning "Rebuilding invalid Mihomo source cache. $_"
        $ready = $false
    }
}
if (!$ready) {
    & pwsh.exe -NoProfile -File (Join-Path $PSScriptRoot 'build-core.ps1') -Destination $Destination
    if ($LASTEXITCODE -ne 0 -or !(Test-ArtifactHash $coreFile $RoxiCoreHash)) { throw 'Roxi core build failed.' }
    Assert-RoxiCoreSource $coreSource $overlayDir
}

$gpl = '3972dc9744f6499f0f9b2dbf76696f2ae7ad8af9b23dde66d6af86c9dfb36986'
Save-PlainFile 'https://raw.githubusercontent.com/MetaCubeX/mihomo/v1.19.36/LICENSE' $gpl 'Mihomo-LICENSE.txt'
Save-PlainFile "https://raw.githubusercontent.com/MetaCubeX/meta-rules-dat/$rulesLicenseRevision/LICENSE" $gpl 'Rules-LICENSE.txt'
@"
Mihomo $RoxiCoreVersion, modified on $RoxiCoreModified for Windows amd64 v1
Roxi adds per-exit byte accounting, HY2 handshake checks and adaptive routing.
The modified source tree is in mihomo-source.tar.gz.
See mihomo-1.19.36/ROXI.md for build instructions and Mihomo-LICENSE.txt for terms.
Upstream Mihomo
https://github.com/MetaCubeX/mihomo/tree/v1.19.36
https://github.com/MetaCubeX/mihomo/archive/refs/tags/v1.19.36.tar.gz

MetaCubeX meta-rules-dat at $snapshot
geo/geosite: google (embedded in Roxi.exe), cn, microsoft@cn, apple-cn, gfw, openai, github
geo/geoip: cn
https://github.com/MetaCubeX/meta-rules-dat/tree/$snapshot
https://github.com/MetaCubeX/meta-rules-dat/blob/$rulesLicenseRevision/LICENSE

Wintun 0.14.1, unmodified amd64 driver DLL
https://www.wintun.net/builds/wintun-0.14.1.zip
See the accompanying upstream license files.
"@ | Set-Content -LiteralPath (Join-Path $Destination 'SOURCES.txt') -Encoding Ascii
Write-Host "Verified Roxi runtime: $Destination"
