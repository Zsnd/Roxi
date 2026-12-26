#Requires -Version 5.1
# The installed app is the byte-identical portable build. The setup executable
# is a separate copy with the ZIP, its length and a digest of the full prefix.
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Archive,
    [Parameter(Mandatory)] [string] $Executable
)
$ErrorActionPreference = 'Stop'
$zip = Get-Item -LiteralPath $Archive
$exe = Get-Item -LiteralPath $Executable
$version = $exe.VersionInfo.ProductVersion
if ($exe.Name -cne 'Roxi.exe' -or $zip.Name -cne "Roxi-$version-windows-x64.zip") {
    throw 'The setup executable and portable archive must match.'
}
$file = Join-Path $zip.DirectoryName "$($zip.BaseName)-setup.exe"
$stage = Join-Path $zip.DirectoryName "Roxi-$([guid]::NewGuid().ToString('N'))-setup.exe"
try {
    $output = [IO.File]::Open($stage, 'CreateNew', 'ReadWrite', 'None')
    try {
        foreach ($item in @($exe,$zip)) {
            $inputStream = $item.OpenRead()
            try { $inputStream.CopyTo($output) } finally { $inputStream.Dispose() }
        }
        $output.Write([BitConverter]::GetBytes([uint64]$zip.Length), 0, 8)
        $output.Position = 0
        $hasher = [Security.Cryptography.SHA256]::Create()
        try { $digest = $hasher.ComputeHash($output) } finally { $hasher.Dispose() }
        $output.Write($digest, 0, $digest.Length)
        $output.Write([Text.Encoding]::ASCII.GetBytes('RoxiSetup1'), 0, 10)
    } finally { $output.Dispose() }

    $verify = Start-Process -FilePath $stage -ArgumentList '--verify-setup' -PassThru -WindowStyle Hidden -WorkingDirectory $zip.DirectoryName
    if (!$verify.WaitForExit(60000)) { $verify.Kill(); throw 'Setup verification timed out.' }
    if ($verify.ExitCode) { throw "Setup verification failed ($($verify.ExitCode))." }
    if ([IO.File]::Exists($file)) {
        [IO.File]::Replace($stage, $file, [NullString]::Value)
    } else {
        [IO.File]::Move($stage, $file)
    }
    $hash = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
    "$hash  $([IO.Path]::GetFileName($file))" | Set-Content -LiteralPath "$file.sha256" -Encoding ASCII
    Write-Host "$file   SHA256 $hash"
} finally {
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage }
}
