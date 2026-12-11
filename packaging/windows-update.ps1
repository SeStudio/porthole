$ErrorActionPreference = 'Stop'
$app = $env:PORTHOLE_UPDATE_APP
$dir = [IO.Path]::GetDirectoryName($app)
$setup = $env:PORTHOLE_UPDATE_SETUP
$ready = $false
try {
    $parent = [Diagnostics.Process]::GetProcessById([int]$env:PORTHOLE_UPDATE_PARENT)
    $null = $parent.Handle
    $mutex = [Threading.Mutex]::new($false, 'Local\SeStudio.Porthole.Update')
    try { $locked = $mutex.WaitOne(0) }
    catch [Threading.AbandonedMutexException] { $locked = $true }
    if (!$locked) { throw 'Another Porthole update is running.' }
    $work = [IO.Path]::GetDirectoryName($setup)
    $source = Join-Path $work 'release'
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [IO.Compression.ZipFile]::ExtractToDirectory($setup, $source)
    $manifest = '.porthole-files.json'
    $incoming = Join-Path $source $manifest
    $info = [Diagnostics.FileVersionInfo]::GetVersionInfo((Join-Path $source 'porthole.exe'))
    if ($info.ProductVersion.Trim() -ne $env:PORTHOLE_UPDATE_VERSION) {
        throw 'The downloaded application has a different product version.'
    }
    $files = @(([IO.File]::ReadAllText($incoming) | ConvertFrom-Json).PSObject.Properties.Name) + $manifest
    [void][IO.Directory]::CreateDirectory($dir)
    $report = Join-Path $work 'report.txt'
    & (Join-Path $work 'preserve.ps1') -Destination $dir -Incoming $incoming -Report $report
    if ($LASTEXITCODE) { throw ([IO.File]::ReadAllText($report)) }
    [Console]::WriteLine('ready')
    $ready = $true
    $parent.WaitForExit()
    $journal = [Collections.Stack]::new()
    $backup = Join-Path $dir ('.porthole-update-' + [guid]::NewGuid().ToString('N'))
    [void][IO.Directory]::CreateDirectory($backup)
    try {
        foreach ($name in $files) {
            $dest = Join-Path $dir $name
            [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($dest))
            $temp = Join-Path $backup 'incoming'
            [IO.File]::Copy((Join-Path $source $name), $temp)
            $old = $null
            if ([IO.File]::Exists($dest)) {
                $old = Join-Path $backup ($journal.Count.ToString())
                [IO.File]::Replace($temp, $dest, $old)
            } else {
                [IO.File]::Move($temp, $dest)
            }
            $journal.Push(@{ Path = $dest; Original = $old })
        }
    } catch {
        while ($journal.Count) {
            $entry = $journal.Pop()
            if ($entry.Original) { [IO.File]::Replace($entry.Original, $entry.Path, (Join-Path $backup ('discard-' + [guid]::NewGuid().ToString()))) }
            else { [IO.File]::Delete($entry.Path) }
        }
        [IO.Directory]::Delete($backup, $true)
        throw
    }
    [IO.Directory]::Delete($backup, $true)
} catch {
    $problem = $_.Exception.Message
    if (!$ready) { [Console]::WriteLine($problem) }
} finally {
    if ($locked) { $mutex.ReleaseMutex() }
    if ($mutex) { $mutex.Dispose() }
    if ($ready) {
        Remove-Item -LiteralPath $work -Recurse -Force -ErrorAction SilentlyContinue
    }
}
if ($ready) {
    try {
        if ($problem) { $app = $env:PORTHOLE_UPDATE_ORIGINAL }
        $restart = [Diagnostics.ProcessStartInfo]::new($app)
        $restart.UseShellExecute = $false
        $restart.WorkingDirectory = if ([IO.Directory]::Exists($env:PORTHOLE_UPDATE_CWD)) { $env:PORTHOLE_UPDATE_CWD } else { $dir }
        $restart.Arguments = $env:PORTHOLE_UPDATE_ARGS
        $restarted = [Diagnostics.Process]::Start($restart)
        [Console]::WriteLine('restarted ' + $restarted.Id)
    }
    catch { $problem = $_.Exception.Message }
    if ($problem) {
        Add-Type -AssemblyName System.Windows.Forms
        [void][Windows.Forms.MessageBox]::Show($problem, 'Porthole Update')
    }
}
