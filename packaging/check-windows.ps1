param(
    [Parameter(Mandatory)][string]$Version,
    [Parameter(Mandatory)][string]$DefaultAppId
)
$ErrorActionPreference = 'Stop'
$config = Join-Path ([System.IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString() + '.toml')
$output = [System.IO.Path]::GetTempFileName()
$env:PORTHOLE_CONFIG = $config

function Check-Output($binary, $arguments, $expected) {
    $result = Start-Process $binary -ArgumentList $arguments -Wait -PassThru -RedirectStandardOutput $output
    if ($result.ExitCode -ne 0) { throw "$binary $arguments exited with $($result.ExitCode)" }
    $actual = ([string](Get-Content -Raw $output)).Trim()
    if ($actual -ne $expected) { throw "$binary $arguments returned '$actual'; expected '$expected'" }
}

try {
    foreach ($binary in @('app/porthole.exe', 'app/porthole-gnu.exe')) {
        Check-Output $binary '--version' "porthole $Version"
        Set-Content -Encoding ascii $config 'app_id = 4963920'
        Check-Output $binary 'config get standalone_app_id' $DefaultAppId
        Set-Content -Encoding ascii $config 'standalone_app_id = 123456'
        Check-Output $binary 'config get standalone_app_id' '123456'
    }
} finally {
    Remove-Item -ErrorAction SilentlyContinue $output, $config
}

# Exercise the same post-exit helper that the desktop app launches.
$work = Join-Path ([IO.Path]::GetTempPath()) ([guid]::NewGuid().ToString())
$stage = Join-Path $work 'stage'
$dir = Join-Path $work 'Porthole test'
$null = New-Item $stage, $dir -ItemType Directory
try {
    $package = "dist/porthole-$Version-windows-x86_64.zip"
    Expand-Archive $package $dir
    Set-Content "$dir/LICENSE" 'edited'
    Set-Content "$dir/own-addon.txt" 'keep'
    Copy-Item $package "$stage/release.zip"
    Copy-Item "$PSScriptRoot/windows-preserve.ps1" "$stage/preserve.ps1"
    $env:PORTHOLE_UPDATE_APP = "$dir/porthole.exe"
    $env:PORTHOLE_UPDATE_ARGS = '--version'
    $env:PORTHOLE_UPDATE_CWD = $dir
    $env:PORTHOLE_UPDATE_VERSION = $Version
    $env:PORTHOLE_UPDATE_SETUP = "$stage/release.zip"
    $parent = Start-Process ping.exe -WindowStyle Hidden -PassThru -ArgumentList '-n 60 127.0.0.1'
    $env:PORTHOLE_UPDATE_PARENT = [string]$parent.Id
    $log = "$work/update.log"
    $helper = Start-Process powershell.exe -WindowStyle Hidden -PassThru -RedirectStandardOutput $log -ArgumentList "-NoProfile -NonInteractive -ExecutionPolicy RemoteSigned -File `"$PSScriptRoot/windows-update.ps1`""
    for ($i = 0; $i -lt 100 -and !$helper.HasExited; $i++) {
        if ((Get-Content $log -ErrorAction SilentlyContinue) -contains 'ready') { break }
        Start-Sleep -Milliseconds 200
    }
    if ((Get-Content $log) -notcontains 'ready') { throw "Update helper failed to stage: $(Get-Content $log)" }
    $parent.Kill()
    if (!$helper.WaitForExit(60000)) { throw 'Timed out applying the desktop ZIP' }
    $restartLine = @(Get-Content $log | Where-Object { $_ -match '^restarted [0-9]+$' })
    if ($restartLine.Count -ne 1) { throw "Update did not restart Porthole: $(Get-Content $log)" }
    $restarted = Get-Process -Id ([int]($restartLine[0] -replace '^restarted ', '')) -ErrorAction SilentlyContinue
    if ($restarted -and !$restarted.WaitForExit(30000)) { throw 'Restarted version check did not exit' }
    $backup = @(Get-ChildItem $dir -Directory -Filter 'Porthole backup *')
    if ($backup.Count -ne 1 -or (Get-Content (Join-Path $backup[0].FullName 'LICENSE')) -ne 'edited') { throw 'Edited file was not preserved' }
    if ((Get-Content "$dir/own-addon.txt") -ne 'keep') { throw 'Lost user file' }
    if ((Get-FileHash "$dir/LICENSE").Hash -ne (Get-FileHash 'app/LICENSE').Hash) { throw 'Update did not install the new file' }
    if (Test-Path $stage) { throw 'Update staging was not cleaned up' }
} finally {
    if ($parent -and !$parent.HasExited) { $parent.Kill() }
    if ($helper -and !$helper.HasExited) { $helper.Kill() }
    if ($restarted -and !$restarted.HasExited) { $restarted.Kill(); $restarted.WaitForExit() }
    Remove-Item $work -Recurse -Force
}
