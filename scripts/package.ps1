#Requires -Version 5.1
[CmdletBinding()]
param([switch] $SkipSmoke, [switch] $SignUpdate)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot/core-source.ps1"
$root = Split-Path $PSScriptRoot -Parent
Push-Location -LiteralPath $root
try {
    & "$PSScriptRoot\prepare-core.ps1"
    # Cargo emits the actual artifact path even with custom target directories,
    # target triples or a cached (fresh) build.
    $artifacts = @(cargo build --bin Roxi --release --locked --message-format=json-render-diagnostics |
        ForEach-Object {
            $msg = $_ | ConvertFrom-Json
            if ($msg.reason -eq 'compiler-artifact' -and $msg.target.name -ceq 'Roxi' -and
                $msg.target.kind -contains 'bin' -and $msg.executable) {
                $msg.executable
            }
        })
    if ($LASTEXITCODE -ne 0) { throw 'Build failed.' }
    if ($artifacts.Count -ne 1) { throw 'Expected one Roxi binary from Cargo.' }
    $artifact = Get-Item -LiteralPath $artifacts[0] -ErrorAction Stop
    $metadata = cargo metadata --no-deps --format-version 1 --locked | ConvertFrom-Json
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read workspace metadata.' }
    $desktop = @($metadata.packages | Where-Object { $_.name -ceq 'roxi' })
    if ($desktop.Count -ne 1 -or !$desktop[0].version) { throw 'Cannot identify the Roxi desktop package.' }
    $version = $desktop[0].version
    if ($artifact.VersionInfo.ProductVersion -cne $version) {
        throw 'Built executable version does not match the package version.'
    }
    if ($artifact.VersionInfo.FileDescription -cne 'Roxi' -or $artifact.VersionInfo.ProductName -cne 'Roxi') {
        throw 'Unexpected Roxi application name.'
    }
    $name = "Roxi-$version-windows-x64"
    $dir = (New-Item -ItemType Directory -Force -Path "dist\$name").FullName
    $runtime = (New-Item -ItemType Directory -Force -Path "$dir\runtime").FullName
    # Older updaters require this exact manifest. Google is embedded in Roxi.exe.
    $files = @(
        'mihomo.exe','mihomo-source.tar.gz','wintun.dll',
        'cn-domain.mrs','microsoft-cn.mrs','apple-cn.mrs','gfw.mrs','openai.mrs','github.mrs','cn-ip.mrs',
        'Mihomo-LICENSE.txt','Rules-LICENSE.txt','Wintun-LICENSE.txt','SOURCES.txt'
    )
    $files | ForEach-Object {Copy-Item -LiteralPath "runtime\$_" -Destination $runtime -Force}
    $exe = Join-Path $dir 'Roxi.exe'
    Copy-Item -LiteralPath $artifact.FullName -Destination $exe -Force
    Copy-Item -LiteralPath 'docs\USAGE.md' -Destination "$dir\USAGE.md" -Force
    if (!$SkipSmoke) {
        # Only packaging exercises visible tray transitions. Installers and
        # updaters use the silent --self-test path, including older versions.
        $p = Start-Process -FilePath $exe -WorkingDirectory $dir -ArgumentList '--self-test','--test-tray' -WindowStyle Hidden -PassThru
        if (!$p.WaitForExit(25000)) {
            $p.Kill()
            throw 'Application self-test timed out.'
        }
        if ($p.ExitCode -ne 0) { throw "Application self-test failed ($($p.ExitCode))." }
        Write-Host 'Core, rule snapshot, desktop window, tray and shutdown passed.'
    }
    Assert-RoxiCoreSource (Join-Path $runtime 'mihomo-source.tar.gz') "$root/core"
    # Package an explicit allowlist, even when reusing a developer's dist directory.
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $archive = "$dir.zip"
    $stream = [IO.File]::Open($archive,[IO.FileMode]::OpenOrCreate)
    try {
        # A same-version rebuild must never leave a previous detached
        # signature beside a new ZIP, even if installation or signing fails.
        if (Test-Path -LiteralPath "$archive.sig" -PathType Leaf) {
            Remove-Item -LiteralPath "$archive.sig" -Force
        }
        $stream.SetLength(0)
        $zip = [IO.Compression.ZipArchive]::new($stream,[IO.Compression.ZipArchiveMode]::Create,$true)
        try {
            $ship = @('Roxi.exe','USAGE.md') + @($files | ForEach-Object { "runtime/$_" })
            foreach ($file in $ship) {
                [IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip,(Join-Path $dir $file),"$name/$file") | Out-Null
            }
        } finally { $zip.Dispose() }
    } finally { $stream.Dispose() }
    $hash = (Get-FileHash -LiteralPath $archive -Algorithm SHA256).Hash
    "$hash  $name.zip" | Set-Content -Encoding ASCII -LiteralPath "$archive.sha256"
    Write-Host "$archive   SHA256 $hash"
    & "$PSScriptRoot/package-installer.ps1" -Archive $archive -Executable $exe
    if ($SignUpdate) {
        & "$PSScriptRoot/sign-update.ps1" -Archive $archive
    }
} finally {
    Pop-Location
}
