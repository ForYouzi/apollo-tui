[CmdletBinding()]
param(
    [string]$InstallRoot = (Join-Path $env:LOCALAPPDATA 'Apollo\releases'),
    [string]$BinaryDir,
    [string]$Version,
    [string]$FromDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
if ($env:OS -ne 'Windows_NT') { throw 'Use install.sh on macOS and Linux.' }
if ($BinaryDir -and ($Version -or $FromDir)) { throw 'Use -BinaryDir on its own.' }
if ($FromDir -and -not $Version) { throw '-FromDir requires -Version.' }
$root = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($InstallRoot)
$repo = 'ForYouzi/apollo-tui'
$number = '(?:0|[1-9][0-9]*)(?:\.(?:0|[1-9][0-9]*)){2}'
$web = @{ UseBasicParsing = $true; TimeoutSec = 300 }
# Not Get-FileHash: Windows PowerShell cannot load it when PowerShell 7 is a parent process.
function Get-Sha256([string]$Path) {
    $sha = [Security.Cryptography.SHA256]::Create()
    $stream = [IO.File]::OpenRead($Path)
    try { return [BitConverter]::ToString($sha.ComputeHash($stream)).Replace('-', '') } finally { $stream.Dispose(); $sha.Dispose() }
}
function Get-LatestVersion {
    $release = Invoke-RestMethod @web -Uri "https://api.github.com/repos/$repo/releases/latest"
    if ($release.draft -or $release.prerelease -or $release.tag_name -cnotmatch "^v($number)$") { throw 'No supported stable Apollo release found.' }
    return $Matches[1]
}
# Downloads, or takes from -FromDir, one release zip; returns the directory with its verified files.
function Get-Release([string]$Work) {
    # The progress bar makes Windows PowerShell downloads much slower.
    $ProgressPreference = 'SilentlyContinue'
    $archive = "apollo-$Version-windows-x86_64.zip"
    foreach ($name in 'SHA256SUMS', $archive) {
        $file = Join-Path $Work $name
        if ($FromDir) { Copy-Item -LiteralPath (Join-Path $FromDir $name) -Destination $file } else {
            Invoke-WebRequest @web -Uri "https://github.com/$repo/releases/download/v$Version/$name" -OutFile $file
        }
    }
    $entry = '^([0-9A-Fa-f]{64}) [ *]' + [regex]::Escape($archive) + '$'
    $expected = @([IO.File]::ReadAllLines((Join-Path $Work 'SHA256SUMS')) | ForEach-Object { if ($_ -cmatch $entry) { $Matches[1] } })
    $zip = Join-Path $Work $archive
    if ($expected.Count -ne 1 -or (Get-Sha256 $zip) -ne $expected[0]) {
        throw "Missing, duplicate or incorrect SHA256SUMS entry for $archive."
    }
    $files = Join-Path $Work 'files'
    [IO.Directory]::CreateDirectory($files) | Out-Null
    Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem
    $open = [IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $names = @($open.Entries | ForEach-Object { $_.FullName })
        if ((($names | Sort-Object -CaseSensitive) -join '/') -cne 'apollo.exe/LICENSE/NOTICE') {
            throw 'Archive must contain exactly apollo.exe, LICENSE and NOTICE.'
        }
        foreach ($item in $open.Entries) {
            if ($item.Length -gt 512MB) { throw "Invalid file in archive: $($item.FullName)" }
            [IO.Compression.ZipFileExtensions]::ExtractToFile($item, (Join-Path $files $item.FullName), $false)
        }
    } finally { $open.Dispose() }
    return $files
}
# A recently executed image can briefly prevent a directory move or cleanup.
function Invoke-StageOperation([scriptblock]$Operation) {
    for ($attempt = 0; ; $attempt++) {
        try { & $Operation; return } catch {
            # Access denied or sharing violation. Never retry destination conflicts.
            $code = $_.Exception.GetBaseException().HResult
            if ($code -notin 0x80070005, 0x80070020 -or $attempt -ge 10) { throw }
            Start-Sleep -Milliseconds 100
        }
    }
}

$scratch = $null
$stage = $null
$verified = $false
try {
    # Piped into PowerShell there is no script directory, so there is no checkout to build.
    if (-not $BinaryDir -and ($Version -or -not $PSScriptRoot)) {
        if (-not [Environment]::Is64BitOperatingSystem) { throw 'Apollo requires 64-bit Windows.' }
        # Windows PowerShell may default to older TLS.
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        if (-not $Version) { $Version = Get-LatestVersion }
        if ($Version -cnotmatch "^$number$" -or $Version.StartsWith('0.')) { throw '-Version must be a stable numeric triplet from 1.0.0 on.' }
        $scratch = Join-Path ([IO.Path]::GetTempPath()) ('apollo-download-' + [guid]::NewGuid().ToString('N'))
        [IO.Directory]::CreateDirectory($scratch) | Out-Null
        $BinaryDir = Get-Release $scratch
    }
    if (-not $BinaryDir) {
        if (-not (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'Cargo.lock') -PathType Leaf)) {
            throw 'Run install.ps1 from a trusted Apollo source checkout, or supply -Version to download a release or -BinaryDir with a trusted build.'
        }
        Push-Location -LiteralPath $PSScriptRoot
        try {
            $target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
            $target = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($target)
            & cargo build --release --locked --features apollo --bin apollo --target x86_64-pc-windows-msvc --target-dir $target
            if ($LASTEXITCODE -ne 0) { throw 'Apollo build failed. Check the Rust MSVC toolchain, Windows SDK and Zig 0.16.0.' }
            $BinaryDir = Join-Path $target 'x86_64-pc-windows-msvc\release'
        } finally { Pop-Location }
    }
    $source = (Resolve-Path -LiteralPath $BinaryDir).ProviderPath
    [IO.Directory]::CreateDirectory($root) | Out-Null
    $stage = Join-Path $root ('.apollo-install-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $stage -ErrorAction Stop | Out-Null
    foreach ($name in 'apollo.exe', 'LICENSE', 'NOTICE') {
        $file = Join-Path $source $name
        # A build of your own has only the program.
        if ($name -ceq 'apollo.exe' -or [IO.File]::Exists($file)) { [IO.File]::Copy($file, (Join-Path $stage $name), $false) }
    }
    $program = Join-Path $stage 'apollo.exe'
    $client = @(& $program --version)
    if ($LASTEXITCODE -ne 0 -or $client.Count -ne 1) { throw 'Cannot verify apollo.exe.' }
    if ($client[0] -cnotmatch '^apollo ([0-9]+\.[0-9]+\.[0-9]+) \(([0-9a-f]{7,12})\)$') { throw 'Invalid Apollo version or build.' }
    if ($Version -and $Matches[1] -cne $Version) { throw "The archive contains Apollo $($Matches[1]), not $Version." }
    $dest = Join-Path $root "apollo-$($Matches[1])-$($Matches[2])"
    if (Test-Path -LiteralPath $dest) {
        $dir = Get-Item -LiteralPath $dest -Force
        $new = @(Get-ChildItem -LiteralPath $stage -Force)
        if (-not $dir.PSIsContainer -or ($dir.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
            @(Get-ChildItem -LiteralPath $dest -Force).Count -ne $new.Count) {
            throw "Refusing to replace $dest."
        }
        foreach ($file in $new) {
            $old = Get-Item -LiteralPath (Join-Path $dest $file.Name) -Force
            if ($old.PSIsContainer -or ($old.Attributes -band [IO.FileAttributes]::ReparsePoint) -or
                (Get-Sha256 $old.FullName) -ne (Get-Sha256 $file.FullName)) {
                throw "Conflicting installation at $dest."
            }
        }
    } else { Invoke-StageOperation { [IO.Directory]::Move($stage, $dest) } }
    $verified = $true
} finally {
    if ($scratch -and [IO.Directory]::Exists($scratch)) {
        try { [IO.Directory]::Delete($scratch, $true) } catch { Write-Warning "Could not remove ${scratch}: $_" -WarningAction Continue }
    }
    if ($stage -and [IO.Directory]::Exists($stage)) {
        try { Invoke-StageOperation { [IO.Directory]::Delete($stage, $true) } } catch {
            # Keep the original verification or move error as the terminating error.
            Write-Warning "Could not remove staging directory ${stage}: $_" -WarningAction Continue
            if ($verified) { throw }
        }
    }
}
$quoted = $dest.Replace("'", "''")
Write-Output $client[0], "Run: & '$quoted\apollo.exe'", "For this shell: `$env:Path = '$quoted;' + `$env:Path"
