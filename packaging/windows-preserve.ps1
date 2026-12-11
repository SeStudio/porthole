param(
    [Parameter(Mandatory)][string]$Destination,
    [Parameter(Mandatory)][string]$Incoming,
    [Parameter(Mandatory)][string]$Report
)
$ErrorActionPreference = 'Stop'
try {
    $root = [IO.Path]::GetFullPath($Destination).TrimEnd('\')
    $manifestName = '.porthole-files.json'
    function Read-Manifest($path) {
        $json = [IO.File]::ReadAllText($path) | ConvertFrom-Json
        if ($json -isnot [pscustomobject]) { throw "Invalid manifest: $path" }
        $map = @{}
        foreach ($entry in $json.PSObject.Properties) {
            $name = $entry.Name
            if ($name -match '[\\:*?"<>|\x00-\x1f]' -or $name.Split('/') -match '^(|\.|\.\.)$|[ .]$' -or
                $name -ieq $manifestName -or $entry.Value -isnot [string] -or $entry.Value -notmatch '^[a-fA-F0-9]{64}$') {
                throw "Invalid manifest entry: $name"
            }
            $map.Add($name, $entry.Value)
        }
        if (!$map.ContainsKey('porthole.exe')) { throw "Missing porthole.exe in $path" }
        return $map
    }
    function Check-Path($path, $directory) {
        try { $attr = [IO.File]::GetAttributes($path) }
        catch [IO.FileNotFoundException] { return $false }
        catch [IO.DirectoryNotFoundException] { return $false }
        if (($attr -band [IO.FileAttributes]::ReparsePoint) -or
            [bool]($attr -band [IO.FileAttributes]::Directory) -ne $directory) {
            throw "Move this conflicting file, folder or link and retry: $path"
        }
        return $true
    }
    function Get-Digest($path) {
        $sha = [Security.Cryptography.SHA256]::Create()
        try {
            $stream = [IO.File]::OpenRead($path)
            try { return [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '') }
            finally { $stream.Dispose() }
        } finally { $sha.Dispose() }
    }

    $next = Read-Manifest $Incoming
    if (!(Check-Path $root $true)) { exit 0 }
    $previous = @{}
    $preserve = @{}
    $manifest = Join-Path $root $manifestName
    if (Check-Path $manifest $false) {
        try { $previous = Read-Manifest $manifest }
        catch { $preserve[$manifestName] = Get-Digest $manifest }
    }
    $checked = @{}
    foreach ($name in $next.Keys) {
        $path = Join-Path $root $name
        $dir = [IO.Path]::GetDirectoryName($path)
        while ($dir -ne $root -and !$checked.ContainsKey($dir)) {
            $null = Check-Path $dir $true
            $checked[$dir] = $true
            $dir = [IO.Path]::GetDirectoryName($dir)
        }
        if (Check-Path $path $false) {
            $digest = Get-Digest $path
            if ($digest -ne $next[$name] -and $digest -ne $previous[$name]) { $preserve[$name] = $digest }
        }
    }
    if ($preserve.Count) {
        $backup = Join-Path $root ('Porthole backup ' + (Get-Date -Format 'yyyy-MM-dd HHmmss') + ' ' + [guid]::NewGuid().ToString('N').Substring(0,8))
        $null = New-Item -ItemType Directory -Path $backup
        foreach ($name in $preserve.Keys) {
            $copy = Join-Path $backup $name
            $null = [IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($copy))
            [IO.File]::Copy((Join-Path $root $name), $copy, $false)
            if ((Get-Digest $copy) -ne $preserve[$name]) { throw "Could not verify the backup of $name" }
        }
        [IO.File]::WriteAllText($Report, "Saved existing files in $backup")
    }
} catch {
    [IO.File]::WriteAllText($Report, $_.Exception.Message)
    exit 1
}
