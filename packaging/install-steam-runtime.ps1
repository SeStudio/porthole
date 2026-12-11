param([string]$SteamCmd = 'steamcmd.exe')
$ErrorActionPreference = 'Stop'
if (!(Test-Path -LiteralPath (Join-Path $PSScriptRoot 'porthole.exe'))) {
    throw 'Run this script from the extracted Porthole desktop package.'
}
$cache = Join-Path $env:LOCALAPPDATA 'Porthole Steam Runtime'
& $SteamCmd +force_install_dir $cache +login anonymous +app_update 1007 validate +quit
if ($LASTEXITCODE) { throw "SteamCMD exited with code $LASTEXITCODE" }
$files = 'steamclient64.dll', 'tier0_s64.dll', 'vstdlib_s64.dll', 'steamwebrtc64.dll'
foreach ($file in $files) {
    if (!(Test-Path -LiteralPath (Join-Path $cache $file) -PathType Leaf)) {
        throw "SteamCMD did not install $file"
    }
}
foreach ($file in $files) {
    $source = Join-Path $cache $file
    $dest = Join-Path $PSScriptRoot $file
    if ([IO.File]::Exists($dest)) {
        if ((Get-FileHash -LiteralPath $source).Hash -ne (Get-FileHash -LiteralPath $dest).Hash) {
            throw "Move the existing $dest aside before installing a different runtime."
        }
    }
}
foreach ($file in $files) {
    $dest = Join-Path $PSScriptRoot $file
    if (![IO.File]::Exists($dest)) { [IO.File]::Copy((Join-Path $cache $file), $dest) }
}
