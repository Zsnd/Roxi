#Requires -Version 7.0
[CmdletBinding()]
param(
    [Parameter(Mandatory)][ValidatePattern('^\d+\.\d+\.\d+$')][string]$PreviousVersion,
    [Parameter(Mandatory)][ValidatePattern('^[0-9a-fA-F]{64}$')][string]$PreviousSha256
)
$ErrorActionPreference = 'Stop'
Push-Location -LiteralPath (Split-Path $PSScriptRoot -Parent)
$original = $env:ROXI_TEST_UPGRADE,$env:ROXI_PREVIOUS_VERSION,$env:ROXI_PREVIOUS_SHA256
try {
    $env:ROXI_TEST_UPGRADE = '1'
    $env:ROXI_PREVIOUS_VERSION = $PreviousVersion
    $env:ROXI_PREVIOUS_SHA256 = $PreviousSha256
    cargo test -p roxi --bin Roxi --release --locked 'packaged_' -- --ignored --test-threads=1
    if ($LASTEXITCODE) { throw 'Signed package or rollback verification failed.' }
} finally {
    $env:ROXI_TEST_UPGRADE,$env:ROXI_PREVIOUS_VERSION,$env:ROXI_PREVIOUS_SHA256 = $original
    Pop-Location
}
