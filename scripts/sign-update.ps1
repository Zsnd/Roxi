#Requires -Version 7.0
# This is deliberately separate from ordinary builds. Never create a
# replacement private key when a maintainer's key is missing.
[CmdletBinding(DefaultParameterSetName='Sign')]
param(
    [Parameter(Mandatory,ParameterSetName='Init')][switch] $Initialize,
    [Parameter(Mandatory,ParameterSetName='Sign')][string] $Archive,
    [Parameter(ParameterSetName='Sign')][ValidateRange(1,365)][int] $ValidDays = 180,
    [string] $KeyDirectory = (Join-Path $env:USERPROFILE '.roxi-signing')
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
$pub = Join-Path $root 'assets/update-publisher.pub'
$keyPath = Join-Path ([IO.Path]::GetFullPath($KeyDirectory)) 'windows-p256.dpapi'
if ($keyPath.StartsWith("$root\",[StringComparison]::OrdinalIgnoreCase)) { throw 'Choose a private key directory outside the repository.' }
$scope = [Security.Cryptography.DataProtectionScope]::CurrentUser
$key = [Security.Cryptography.ECDsa]::Create([Security.Cryptography.ECCurve+NamedCurves]::nistP256)
$secret = $null
try {
    if ($Initialize) {
        if ((Test-Path -LiteralPath $pub) -or (Test-Path -LiteralPath $keyPath)) { throw 'Refusing to replace an existing signing identity.' }
        [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($keyPath)) | Out-Null
        $secret = $key.ExportPkcs8PrivateKey()
        $wrapped = [Security.Cryptography.ProtectedData]::Protect($secret,$null,$scope)
        $file = [IO.File]::Open($keyPath,'CreateNew','Write','None')
        try { $file.Write($wrapped,0,$wrapped.Length) } finally { $file.Dispose() }
        $point = $key.ExportParameters($false).Q
        $public = [Convert]::ToBase64String([byte[]](@(4) + $point.X + $point.Y))
        $file = [IO.File]::Open($pub,'CreateNew','Write','None')
        try { $bytes=[Text.Encoding]::ASCII.GetBytes("$public`n"); $file.Write($bytes,0,$bytes.Length) } finally { $file.Dispose() }
        Write-Host 'Created the Windows update signing identity. Back up the signing account and key securely.'
        return
    }

    $zip = Get-Item -LiteralPath $Archive
    if ($zip.Name -cnotmatch '^Roxi-((?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*))-windows-x64\.zip$') { throw 'Unexpected archive name.' }
    $version = $Matches[1]
    $parts = [uint16[]]$version.Split('.')
    $sequence = [long]$parts[0]*4294967296L + [long]$parts[1]*65536L + $parts[2]
    $hash = (Get-FileHash -LiteralPath $zip.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
    $checksum = [IO.File]::ReadAllText("$($zip.FullName).sha256").Trim()
    if ($checksum -ne "$hash  $($zip.Name)") { throw 'Review the archive digest before signing.' }
    $secret = [Security.Cryptography.ProtectedData]::Unprotect([IO.File]::ReadAllBytes($keyPath),$null,$scope)
    $read = 0
    $key.ImportPkcs8PrivateKey($secret,[ref]$read)
    $pt = $key.ExportParameters($false).Q
    if ($read -ne $secret.Length -or [Convert]::ToBase64String([byte[]](@(4) + $pt.X + $pt.Y)) -cne [IO.File]::ReadAllText($pub).Trim()) {
        throw 'Key does not match the pinned Windows publisher.'
    }
    $issued = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()
    $expires = $issued + $ValidDays*86400L
    $message = @('Roxi-Update-1','windows-x64',$zip.Name,$zip.Length,$hash,$sequence,$issued,$expires,'') -join [char]10
    $payload = [Text.Encoding]::ASCII.GetBytes($message)
    $format = [Security.Cryptography.DSASignatureFormat]::IeeeP1363FixedFieldConcatenation
    $sha = [Security.Cryptography.HashAlgorithmName]::SHA256
    $sig = $key.SignData($payload,$sha,$format)
    if (!$key.VerifyData($payload,$sig,$sha,$format)) { throw 'Signature verification failed.' }
    $metadata = [ordered]@{ sequence=$sequence; issued=$issued; expires=$expires; signature=[Convert]::ToBase64String($sig) }
    $output = "$($zip.FullName).sig"
    [IO.File]::WriteAllText($output,($metadata | ConvertTo-Json -Compress))
    Write-Host "Signed $output"
} finally {
    if ($null -ne $secret) { [Array]::Clear($secret,0,$secret.Length) }
    $key.Dispose()
}
