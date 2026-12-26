#Requires -Version 5.1
# Offline behavior checks. Pass the archive produced by build-core.ps1.
[CmdletBinding()]
param([string] $Source = (Join-Path (Split-Path $PSScriptRoot -Parent) 'runtime/mihomo-source.tar.gz'))
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/core-source.ps1"
$root = Split-Path $PSScriptRoot -Parent
$workspace = (New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) ('Roxi-source-' + [guid]::NewGuid().ToString('N')))).FullName
$overlay = Join-Path $workspace 'core'

function Assert-SourceRejected([string] $File, [string] $Reason) {
    try { Assert-RoxiCoreSource $File $overlay }
    catch { return }
    throw "Source validator accepted $Reason"
}

try {
    Copy-Item -LiteralPath "$root/core" -Destination $workspace -Recurse
    Assert-RoxiCoreSource $Source $overlay
    $broken = Join-Path $workspace 'damaged.tar.gz'
    Assert-SourceRejected $broken 'a missing archive'
    [IO.File]::WriteAllBytes($broken, [byte[]]@(31,139))
    Assert-SourceRejected $broken 'a truncated archive'
    $inputFile = [IO.File]::OpenRead((Get-Item -LiteralPath $Source).FullName)
    try {
        $gzip = New-Object IO.Compression.GZipStream($inputFile, [IO.Compression.CompressionMode]::Decompress)
        try {
            $outputFile = [IO.File]::Create($broken)
            try { $gzip.CopyTo($outputFile) } finally { $outputFile.Dispose() }
        } finally { $gzip.Dispose() }
    } finally { $inputFile.Dispose() }
    Assert-SourceRejected $broken 'an uncompressed file labeled .tar.gz'
    $doc = Join-Path $overlay 'README.md'
    $instructions = [IO.File]::ReadAllText($doc)
    [IO.File]::WriteAllText($doc, $instructions.Replace($RoxiCoreVersion,'old-build'))
    Assert-SourceRejected $Source 'another core version'
    Copy-Item -LiteralPath "$root/core/README.md" -Destination $doc -Force
    Add-Content -LiteralPath $doc -Encoding Ascii -Value 'stale documentation'
    Assert-SourceRejected $Source 'outdated ROXI.md'
    Copy-Item -LiteralPath "$root/core/README.md" -Destination $doc -Force
    $new = Join-Path $overlay 'tunnel/roxi_missing_test.go'
    [IO.File]::WriteAllText($new, "package tunnel")
    Assert-SourceRejected $Source 'a missing Go overlay'
    Remove-Item -LiteralPath $new
    Add-Content -LiteralPath "$overlay/tunnel/tunnel.go" -Encoding Ascii -Value '// changed'
    Assert-SourceRejected $Source 'mismatched Go source'
    Write-Host 'Verified source archive and rejected missing, truncated or stale sources.'
} finally {
    $actual = (Resolve-Path -LiteralPath $workspace).Path
    if ($actual -ceq $workspace -and [IO.Path]::GetDirectoryName($actual) -eq [IO.Path]::GetTempPath().TrimEnd('\') -and
        [IO.Path]::GetFileName($actual) -match '^Roxi-source-[0-9a-f]{32}$') {
        Remove-Item -LiteralPath $actual -Force -Recurse
    }
}
