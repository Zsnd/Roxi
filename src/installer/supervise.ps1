# The parent copied its own EXE to a private temporary directory. Wait for it
# to exit before launching that copy. Only remove the copy and the empty folder.
$ErrorActionPreference = 'Stop'
$helper = [IO.Path]::GetFullPath($env:ROXI_HELPER)
$dir = [IO.Path]::GetDirectoryName($helper)
$parent = [IO.Path]::GetDirectoryName($dir)
if ([IO.Path]::GetFileName($helper) -cne 'Roxi.exe' -or
    [IO.Path]::GetFileName($dir) -cnotmatch '^Roxi-uninstall-[A-Za-z0-9_-]+$' -or
    $parent.TrimEnd('\') -ne [IO.Path]::GetFullPath([IO.Path]::GetTempPath()).TrimEnd('\')) { exit 1 }
foreach ($path in @($dir, $helper)) {
    if ((Get-Item -LiteralPath $path -Force).Attributes -band [IO.FileAttributes]::ReparsePoint) { exit 1 }
}
try {
    $process = Get-Process -Id ([int]$env:ROXI_PARENT) -ErrorAction SilentlyContinue
    if ($process -and !$process.WaitForExit(15000)) { exit 1 }
    $child = Start-Process -FilePath $helper -ArgumentList '--remove-installed' -PassThru -WindowStyle Hidden -WorkingDirectory $parent -Wait
    exit $child.ExitCode
} finally {
    Remove-Item -LiteralPath $helper
    [IO.Directory]::Delete($dir, $false)
}
