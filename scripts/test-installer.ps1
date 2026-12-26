#Requires -Version 5.1
# All profile, shortcut and program-file mutations are confined to test folders.
# Registration success and failure are injected in the file transaction tests.
[CmdletBinding()]
param([string] $Setup)
$ErrorActionPreference = 'Stop'

function Assert-RoxiSetupVerification([string] $File, [int] $Expected) {
    $p = Start-Process -FilePath $File -ArgumentList '--verify-setup' -WindowStyle Hidden -PassThru -WorkingDirectory ([IO.Path]::GetDirectoryName($File))
    if (!$p.WaitForExit(60000)) { $p.Kill(); throw 'Setup verification timed out.' }
    if ($p.ExitCode -ne $Expected) { throw "Unexpected setup verification result $($p.ExitCode), expected $Expected." }
}

if ($Setup) { $Setup = (Get-Item -LiteralPath $Setup).FullName }
Push-Location -LiteralPath (Split-Path $PSScriptRoot -Parent)
try {
    cargo test --release --locked --offline -- installer:: --test-threads=1
    if ($LASTEXITCODE) { throw 'Installer transaction tests failed.' }
    if ($Setup) {
        $digest = (Get-FileHash -LiteralPath $Setup -Algorithm SHA256).Hash
        $expected = (Get-Content -LiteralPath "$Setup.sha256" -Raw).Trim()
        if ($expected -cne "$digest  $([IO.Path]::GetFileName($Setup))") { throw 'Setup SHA256 mismatch.' }
        Assert-RoxiSetupVerification $Setup 0
        # Corrupt a byte in the embedded ZIP, leaving the test executable intact.
        $sample = Join-Path ([IO.Path]::GetTempPath()) "Roxi-$([guid]::NewGuid().ToString('N'))-setup.exe"
        [IO.File]::Copy($Setup, $sample, $false)
        try {
            $stream = [IO.File]::Open($sample, 'Open', 'ReadWrite', 'None')
            try {
                $stream.Position = $stream.Length - 128
                $value = $stream.ReadByte()
                $stream.Position -= 1
                $stream.WriteByte($value -bxor 1)
            } finally { $stream.Dispose() }
            Assert-RoxiSetupVerification $sample 1
        } finally { Remove-Item -LiteralPath $sample }
        Write-Host 'Setup verified, damaged payload rejected. No program installed.'
    }
} finally { Pop-Location }
