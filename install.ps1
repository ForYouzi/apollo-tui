[CmdletBinding()]
param(
    [string]$InstallRoot = (Join-Path $env:LOCALAPPDATA 'Apollo\releases'),
    [string]$BinaryDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Use install.sh on macOS and Linux.' }
$root = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($InstallRoot)
if (-not $BinaryDir) {
    if (-not (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'Cargo.lock') -PathType Leaf)) {
        throw 'Run install.ps1 from a trusted Apollo source checkout, or supply -BinaryDir with a trusted matching build.'
    }
    Push-Location -LiteralPath $PSScriptRoot
    try {
        $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
        $target = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($target)
        & cargo build --release --locked --features apollo --bin apollo --bin apollo-server --target x86_64-pc-windows-msvc --target-dir $target
        if ($LASTEXITCODE -ne 0) { throw 'Apollo build failed. Check the Rust MSVC toolchain, Windows SDK and Zig 0.16.0.' }
        $BinaryDir = Join-Path $target 'x86_64-pc-windows-msvc\release'
    } finally { Pop-Location }
}
$roles = @('apollo', 'apollo-server')
$source = (Resolve-Path -LiteralPath $BinaryDir).ProviderPath
[IO.Directory]::CreateDirectory($root) | Out-Null
$stage = Join-Path $root ('.apollo-install-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $stage -ErrorAction Stop | Out-Null
try {
    $versions = foreach ($role in $roles) {
        $path = Join-Path $stage "$role.exe"
        [IO.File]::Copy((Join-Path $source "$role.exe"), $path, $false)
        $line = @(& $path --version)
        if ($LASTEXITCODE -ne 0 -or $line.Count -ne 1) { throw "Cannot verify $role.exe." }
        $line[0]
    }
    if ($versions[0] -cnotmatch '^apollo ([0-9]+\.[0-9]+\.[0-9]+) \(herdr 0\.9\.5 ([0-9a-f]{7,12})\)$') { throw 'Invalid Apollo client version or build.' }
    $dest = Join-Path $root "apollo-$($Matches[1])-$($Matches[2])"
    if ($versions[1] -cne ('apollo-server ' + $versions[0].Substring(7))) { throw 'Client and companion versions or builds do not match.' }
    if (Test-Path -LiteralPath $dest) {
        $dir = Get-Item -LiteralPath $dest -Force
        if (-not $dir.PSIsContainer -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            @(Get-ChildItem -LiteralPath $dest -Force).Count -ne 2) {
            throw "Refusing to replace $dest."
        }
        foreach ($role in $roles) {
            $old = Get-Item -LiteralPath (Join-Path $dest "$role.exe") -Force
            if ($old.PSIsContainer -or ($old.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                (Get-FileHash -LiteralPath $old.FullName).Hash -ne (Get-FileHash -LiteralPath (Join-Path $stage "$role.exe")).Hash) {
                throw "Conflicting installation at $dest."
            }
        }
    } else { [IO.Directory]::Move($stage, $dest) }
    $quoted = $dest.Replace("'", "''")
    Write-Output $versions[0], "Run: & '$quoted\apollo.exe'", "For this shell: `$env:Path = '$quoted;' + `$env:Path"
} finally {
    if ([IO.Directory]::Exists($stage)) { [IO.Directory]::Delete($stage, $true) }
}
