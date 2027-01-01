#Requires -Version 5.1
# Shared by the build, offline preparation and final staging checks.
$RoxiCoreVersion = 'v1.19.36-roxi.7'
$RoxiCoreModified = '2027-01-01'
$RoxiCoreHash = '03917a8bd1841813cb6ab4a1ef32a9c3e2cbb457db1d2338a47bc0a6f1c135ab'

function Get-RoxiCoreOverlay([string] $Directory) {
    $base = (Get-Item -LiteralPath $Directory -ErrorAction Stop).FullName
    $files = @{ 'ROXI.md' = (Join-Path $base 'README.md') }
    $fixtures = Join-Path $base 'tunnel/roxi_targets.csv'
    if (Test-Path -LiteralPath $fixtures -PathType Leaf) {
        $files.Add('tunnel/roxi_targets.csv', $fixtures)
    }
    # Use exactly the same sanitized transfers as the pre-migration Rust tests.
    $replay = Join-Path (Split-Path $PSScriptRoot -Parent) 'tests/fixtures/loopback.json'
    $files.Add('tunnel/testdata/roxi_loopback.json', $replay)
    foreach ($entry in Get-ChildItem -LiteralPath $base -Recurse -File -Filter '*.go') {
        $name = $entry.FullName.Substring($base.Length + 1).Replace('\','/')
        $files.Add($name, $entry.FullName)
    }
    if (!$files.ContainsKey('tunnel/tunnel.go')) { throw 'Missing Roxi Go overlay.' }
    return $files
}

function Get-RoxiMemberHash([string] $File, [string] $Member) {
    # Do not extract cached archives. Reading the raw stdout stream also avoids
    # Windows PowerShell's text transcoding of binary output from native tools.
    $reader = New-Object System.Diagnostics.Process
    try {
        $reader.StartInfo.FileName = 'tar.exe'
        $reader.StartInfo.Arguments = '-xOzf "' + $File + '" -- "' + $Member + '"'
        $reader.StartInfo.UseShellExecute = $false
        $reader.StartInfo.CreateNoWindow = $true
        $reader.StartInfo.RedirectStandardOutput = $true
        if (!$reader.Start()) { throw 'Cannot start tar.exe' }
        $hash = (Get-FileHash -Algorithm SHA256 -InputStream $reader.StandardOutput.BaseStream).Hash
        $reader.WaitForExit()
        if ($reader.ExitCode -ne 0) { throw "Cannot read source member $Member" }
        return $hash
    } finally { $reader.Dispose() }
}

function Assert-RoxiCoreSource([string] $File, [string] $Directory) {
    $path = (Get-Item -LiteralPath $File -ErrorAction Stop).FullName
    # Windows tar autodetects uncompressed input even when given -z.
    $inputFile = [IO.File]::OpenRead($path)
    try {
        if ($inputFile.ReadByte() -ne 0x1f -or $inputFile.ReadByte() -ne 0x8b -or $inputFile.ReadByte() -ne 8) {
            throw 'Expected a gzip-compressed Mihomo source archive.'
        }
    } finally { $inputFile.Dispose() }
    $prefix = 'mihomo-1.19.36/'
    $overlay = Get-RoxiCoreOverlay $Directory
    if (![IO.File]::ReadAllText($overlay['ROXI.md']).Contains("Version=$RoxiCoreVersion ")) {
        throw "Core build instructions do not match $RoxiCoreVersion"
    }
    $entries = @(tar.exe -tzf $path)
    if ($LASTEXITCODE -ne 0) { throw 'Cannot read Mihomo source archive.' }
    $names = New-Object 'System.Collections.Generic.HashSet[string]'
    foreach ($name in $entries) {
        if (!$name.StartsWith($prefix, [StringComparison]::Ordinal) -or
            $name -match '(^|/)\.\.?(/|$)|[\\:]|//' -or !$names.Add($name)) {
            throw "Invalid or duplicate archive member: $name"
        }
    }
    foreach ($name in @('go.mod','go.sum','main.go','LICENSE') + @($overlay.Keys)) {
        if (!$names.Contains($prefix + $name)) { throw "Missing source member: $name" }
    }
    foreach ($name in $overlay.Keys) {
        $expected = (Get-FileHash -LiteralPath $overlay[$name] -Algorithm SHA256).Hash
        if ((Get-RoxiMemberHash $path ($prefix + $name)) -ne $expected) {
            throw "Source content mismatch: $name"
        }
    }
}
