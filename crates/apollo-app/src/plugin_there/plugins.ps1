# What plugins.sh does, on a computer with Windows: the same jobs with the same answers.
# The name of the folders of Apollo, the job and its arguments come as arguments, or as JSON in
# APOLLO_ARGS, where every text is safe. The number is that of plugins.sh.
$VERSION = 1
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$utf8 = New-Object System.Text.UTF8Encoding $false
$OutputEncoding = $utf8
try { [Console]::OutputEncoding = $utf8 } catch {}

$app, $job, $rest = if ($args.Count) { $args } else { ConvertFrom-Json $env:APOLLO_ARGS | ForEach-Object { $_ } }
$rest = @($rest)
$script = $env:APOLLO_SCRIPT
Remove-Item Env:APOLLO_SCRIPT, Env:APOLLO_ARGS -ErrorAction SilentlyContinue
$local = if ($env:XDG_STATE_HOME) { $env:XDG_STATE_HOME } else { $env:LOCALAPPDATA }
$state = Join-Path $local $app
$base = Join-Path $local 'apollo.plugins'
$session = if ($env:APC_SESSION) { $env:APC_SESSION } else { 'default' }
$here = Join-Path (Join-Path $base 'sessions') $session
$runs = Join-Path $here 'runs'
# A file for each hook that began, with the number of its run: so none begins twice.
$marks = Join-Path $here 'once'
$table = Join-Path $here 'hooks'
$MOST = 32
$KEPT = 200
$OUTPUT = 65537
# Windows would take a program from the folder that is open before one from PATH, and that folder
# can be a project of anybody. This is for what the programs start, and `Find` for what this starts.
$env:NoDefaultCurrentDirectoryInExePath = '1'
# The whole path of a program. A folder of PATH that does not begin with a drive or a computer is
# one in the folder that is open.
function Find($name) {
    $ends = @("$env:PATHEXT".Split(';') | Where-Object { $_ })
    if ($ends -contains [System.IO.Path]::GetExtension($name)) { $ends = @('') + $ends }
    foreach ($folder in "$env:PATH".Split(';')) {
        $folder = $folder.Trim().Trim('"')
        if ($folder -notmatch '^([a-z]:[\\/]|\\\\)') { continue }
        foreach ($end in $ends) {
            $file = $folder.TrimEnd('\', '/') + '\' + $name + $end
            if ([System.IO.File]::Exists($file)) { return $file }
        }
    }
}
$cmd = Join-Path ([Environment]::SystemDirectory) 'cmd.exe'
$powershell = Join-Path $PSHOME 'powershell.exe'

# Core puts itself there on other machines, and not every PATH has that folder. Another program can
# be called `apc`, so that name is the last, and it has to say who it is.
$env:PATH += ";$env:LOCALAPPDATA\Programs\apollo-core"
$core = Find 'apollo-core'
if (-not $core -and ($found = Find 'apc')) {
    $said = try { & $found --version 2>$null | Select-Object -First 1 } catch {}
    if ("$said" -like 'apollo-core *') { $core = $found }
}
# Without it, what asks core says so.
if (-not $core) { $core = "$env:LOCALAPPDATA\Programs\apollo-core\apollo-core.exe" }

function Fail($why) { [Console]::Error.WriteLine($why); exit 1 }
function Folder($path) { [void][System.IO.Directory]::CreateDirectory($path) }
function Put($path, $text) { [System.IO.File]::WriteAllText($path, $text, $utf8) }
# The lines of a file that somebody else can write or remove at this moment.
function Lines($path) {
    try { $file = New-Object System.IO.FileStream $path, 'Open', 'Read', 'ReadWrite, Delete' } catch { return }
    $reader = New-Object System.IO.StreamReader $file, $utf8
    try { while ($null -ne ($line = $reader.ReadLine())) { $line } } finally { $reader.Dispose() }
}
function Line($path) {
    $line = @(Lines $path)[0]
    if ($line) { $line } else { '-' }
}
function Now { [DateTimeOffset]::UtcNow.ToUnixTimeSeconds() }

$stdout = [Console]::OpenStandardOutput()
function Say($text) { Raw $utf8.GetBytes("$text`n") }
function Raw([byte[]]$bytes) { $stdout.Write($bytes, 0, $bytes.Length); $stdout.Flush() }
# The first bytes of a file that somebody can still write to, or the last ones.
function Bytes($path, [switch]$last) {
    if (-not [System.IO.File]::Exists($path)) { return , [byte[]]@() }
    $file = New-Object System.IO.FileStream $path, 'Open', 'Read', 'ReadWrite, Delete'
    try {
        $size = [int][Math]::Min($file.Length, $OUTPUT)
        if ($last) { [void]$file.Seek(-$size, 'End') }
        $bytes = New-Object byte[] $size
        $at = 0
        while ($at -lt $size) {
            $read = $file.Read($bytes, $at, $size - $at)
            if ($read -le 0) { break }
            $at += $read
        }
        return , $bytes
    } finally { $file.Dispose() }
}

# The version of the newest script that a client put here.
function Newest {
    if (-not [System.IO.Directory]::Exists($base)) { return 0 }
    $all = Get-ChildItem $base -File | ForEach-Object { if ($_.Name -match '^plugins-(\d+)\.ps1$') { [int]$Matches[1] } }
    [int](@($all) + 0 | Measure-Object -Maximum).Maximum
}
function Script-File { Join-Path $base "plugins-$(Newest).ps1" }
function Settle {
    if (-not $script -or (Newest) -ge $VERSION) { return }
    Folder $base
    $stand = "@echo apollo is not on this computer: plugins here use apc (wiki: Plugins) 1>&2`r`n@exit /b 127`r`n"
    foreach ($file in @('apollo.cmd', $stand), @("plugins-$VERSION.ps1", $script)) {
        $to = Join-Path $base $file[0]
        $lines = ($file[1] -replace "`r").TrimEnd("`n")
        if ((@(Lines $to) -join "`n") -eq $lines) { continue }
        Put "$base\new.$PID" $file[1]
        # Another process can put the same there at this moment.
        try {
            if ([System.IO.File]::Exists($to)) {
                [System.IO.File]::Replace("$base\new.$PID", $to, [NullString]::Value)
            } else { [System.IO.File]::Move("$base\new.$PID", $to) }
        } catch {
            Remove-Item "$base\new.$PID" -ErrorAction SilentlyContinue
            if (-not [System.IO.File]::Exists($to)) { throw }
        }
    }
    Get-ChildItem $base -File | Where-Object Name -Match '^plugins-(\d+)\.ps1$' |
        Where-Object { [int]($_.BaseName -replace '\D') -lt $VERSION } |
        Remove-Item -ErrorAction SilentlyContinue
}

function Began-At($process) { "$($process.StartTime.ToUniversalTime().Ticks)" }
function GoesOn($run) {
    if ([System.IO.File]::Exists("$run\code")) { return $false }
    $id, $since = Lines "$run\pid"
    if ($since) {
        $process = Get-Process -Id $id -ErrorAction SilentlyContinue
        return $process -and (Began-At $process) -eq $since
    }
    # It is just starting, which can take long when many do.
    $since = Line "$run\started"
    $since -ne '-' -and (Now) - [long]$since -lt 60
}
function Numbers {
    if (-not [System.IO.Directory]::Exists($runs)) { return }
    Get-ChildItem $runs -Directory | Where-Object Name -Match '^\d+$' |
        ForEach-Object { [long]$_.Name } | Sort-Object -Descending
}

# A word as Windows programs read it from their command line.
function Quoted($word) {
    if ($word -and $word -notmatch '[\s"]') { return $word }
    '"' + (($word -replace '(\\*)"', '$1$1\"') -replace '(\\+)$', '$1$1') + '"'
}
# The same for a script of cmd, which reads its line as code: every word is in quotes, and a
# percent sign can't begin a variable.
function Quoted-For-Cmd($word) {
    if ($word -match '[\r\n\0]') { throw 'a script can not get an argument with several lines' }
    $word = ($word -replace '(\\*)"', '$1$1""') -replace '(\\+)$', '$1$1'
    '"' + $word.Replace('%', '%%cd:~,%') + '"'
}
# Starts a program of a plugin, with what it prints until `Drain`.
function Begin($root, [string[]]$argv) {
    $program = $argv[0]
    if ($program -match '[\\/]' -and -not [System.IO.Path]::IsPathRooted($program)) {
        $program = [System.IO.Path]::GetFullPath((Join-Path $root $program))
    } elseif ([System.IO.File]::Exists((Join-Path $root $program))) {
        $program = Join-Path $root $program
    } else {
        $found = Find $program
        if (-not $found) { throw "there is no program $program" }
        $program = $found
    }
    $words = @($argv | Select-Object -Skip 1)
    $info = New-Object System.Diagnostics.ProcessStartInfo
    if ($program -match '\.(cmd|bat)$') {
        $info.FileName = $cmd
        $line = @($program) + $words | ForEach-Object { Quoted-For-Cmd $_ }
        $info.Arguments = '/e:ON /v:OFF /d /c "' + ($line -join ' ') + '"'
    } else {
        $info.FileName = $program
        $info.Arguments = ($words | ForEach-Object { Quoted $_ }) -join ' '
    }
    $info.WorkingDirectory = $root
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $info.RedirectStandardOutput = $info.RedirectStandardError = $true
    $process = [System.Diagnostics.Process]::Start($info)
    $process.StandardInput.Close()
    foreach ($from in $process.StandardOutput.BaseStream, $process.StandardError.BaseStream) {
        $buffer = New-Object byte[] 8192
        @{ from = $from; buffer = $buffer; task = $from.ReadAsync($buffer, 0, 8192) }
    }
    $process
}
# Reads both outputs until the program ended, and up to a second longer. The first bytes go to the
# files. Without a program it reads on until all is closed, and keeps nothing.
function Drain($outputs, $process, $files) {
    $left = $OUTPUT, $OUTPUT; $until = $null
    while ($true) {
        $open = @(0, 1 | Where-Object { $outputs[$_].task })
        if (-not $open.Count) { if ($process) { $process.WaitForExit() }; return }
        if ($process -and $process.HasExited) {
            if (-not $until) { $until = (Get-Date).AddSeconds(1) }
            if ((Get-Date) -ge $until) { return }
        }
        $tasks = [System.Threading.Tasks.Task[]]@($open | ForEach-Object { $outputs[$_].task })
        $at = [System.Threading.Tasks.Task]::WaitAny($tasks, 100)
        if ($at -lt 0) { continue }
        $at = $open[$at]; $one = $outputs[$at]
        $read = if ($one.task.IsFaulted) { 0 } else { $one.task.Result }
        if ($read -le 0) { $one.task = $null; continue }
        $keep = [Math]::Min($read, $left[$at])
        if ($process -and $keep) { $files[$at].Write($one.buffer, 0, $keep); $left[$at] -= $keep }
        $one.task = $one.from.ReadAsync($one.buffer, 0, 8192)
    }
}
# Runs a program of a plugin. Gives its exit code and its outputs, which can still be open.
function Run($root, [string[]]$argv, $out, $err) {
    $files = @($out, $err) | ForEach-Object {
        New-Object System.IO.FileStream $_, 'Create', 'Write', 'ReadWrite, Delete', 1
    }
    try {
        try { $begun = @(Begin $root $argv) } catch {
            $why = $utf8.GetBytes("$($_.Exception.Message)`n")
            $files[1].Write($why, 0, $why.Length)
            return @{ code = 127; outputs = @() }
        }
        Drain $begun[0, 1] $begun[2] $files
        @{ code = $begun[2].ExitCode; outputs = $begun[0, 1] }
    } finally { $files | ForEach-Object Dispose }
}

# This file as a process that goes on alone, with these arguments and more variables. Started
# through the shell of Windows it does not hold the output of this one, whose reader waits for the
# end of all that do. It takes the variables from this process.
function Apart($arguments, $variables) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $powershell
    $file = Quoted (Script-File)
    $info.Arguments = "-NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $file"
    $info.UseShellExecute = $true
    $info.WindowStyle = 'Hidden'
    $before = @{}
    try {
        foreach ($name in @($variables.Keys) + 'APOLLO_ARGS') {
            $before[$name] = [Environment]::GetEnvironmentVariable($name)
            $value = if ($name -eq 'APOLLO_ARGS') { ConvertTo-Json -Compress @($arguments) } else { "$($variables[$name])" }
            [Environment]::SetEnvironmentVariable($name, $value)
        }
        [System.Diagnostics.Process]::Start($info)
    } finally {
        foreach ($name in $before.Keys) {
            $value = if ($null -eq $before[$name]) { [NullString]::Value } else { $before[$name] }
            [Environment]::SetEnvironmentVariable($name, $value)
        }
    }
}

function Began($once, $since) {
    $first = Line (Join-Path $marks $once)
    if ($first -eq '-') { return }
    $at = Line "$runs\$first\started"
    if ($at -eq '-') { $at = $since }
    "started $first $at"
}
function Start-Run($once, $plugin, $root, $config, $about, [string[]]$argv, $more = @{}) {
    $since = Now
    $began = Began $once $since
    if ($began) { return $began }
    $own = Join-Path (Join-Path $state 'plugins') $plugin
    foreach ($folder in $runs, $marks, $config, $own) { Folder $folder }
    $variables = @{
        APOLLO_PLUGIN_ROOT = $root; APOLLO_PLUGIN_CONFIG_DIR = $config
        APOLLO_PLUGIN_STATE_DIR = $own; APOLLO_BIN_PATH = Join-Path $base 'apollo.cmd'
        APOLLO_ENV = '1'
    }
    foreach ($name in $more.Keys) { $variables[$name] = $more[$name] }
    $next = Line (Join-Path $runs '.next')
    $number = if ($next -match '^\d+$') { [long]$next } else { 1 }
    $last = Numbers | Select-Object -First 1
    if ($last -ge $number) { $number = $last + 1 }
    $new = Join-Path $runs ".new.$([guid]::NewGuid().ToString('N'))"
    Folder $new
    Put "$new\started" "$since`n"
    Put "$new\plugin" "$plugin`n"
    Put "$new\root" "$root`n"
    Put "$new\about" "$about`n"
    # Who moves the folder there has the number. Making it there would work for several.
    $tries = 0
    while ($true) {
        $run = Join-Path $runs $number
        try { [System.IO.Directory]::Move($new, $run); break } catch {
            if ([System.IO.Directory]::Exists($run)) { $number++; continue }
            if (++$tries -ge 20) { throw "cannot write to $runs" }
            Start-Sleep -Milliseconds 50
        }
    }
    # Another start can write it at this moment. That is enough.
    try { Put (Join-Path $runs '.next') "$($number + 1)`n" } catch {}
    # Those that begin at the same moment see each other by their numbers.
    $count = 0; $same = 1
    foreach ($other in Numbers) {
        if ($other -ge $number) { continue }
        $old = Join-Path $runs $other
        if (GoesOn $old) { $count++ }
        elseif ((Line "$old\plugin") -eq $plugin -and ++$same -gt $KEPT) {
            Remove-Item -Recurse -Force $old -ErrorAction SilentlyContinue
        }
    }
    if ($count -ge $MOST) {
        Put "$run\code" "limit`n"
        return "limit $number $since"
    }
    $process = Apart (@($app, 'carry', $once, $run, $root) + $argv) $variables
    # It says with `begun` that it runs the command, or ends.
    while (-not $process.HasExited -and -not [System.IO.File]::Exists("$run\begun")) { Start-Sleep -Milliseconds 20 }
    if ([System.IO.File]::Exists("$run\begun")) { return "started $number $since" }
    Remove-Item -Recurse -Force $run -ErrorAction SilentlyContinue
    $began = Began $once $since
    if (-not $began) { throw "cannot write to $marks" }
    $began
}

function Carry($once, $run, $root, [string[]]$argv) {
    $me = Get-Process -Id $PID
    Put "$run\pid" "$PID`n$(Began-At $me)`n"
    # Whoever makes the file is the one that runs it. If this process dies before, somebody else
    # does; if it dies after, the command has begun.
    Put "$run\mark" "$(Split-Path -Leaf $run)`n"
    try { [System.IO.File]::Move("$run\mark", (Join-Path $marks $once)) } catch { return }
    Put "$run\begun" ''
    $ran = Run $root $argv "$run\writing-out" "$run\writing-err"
    Put "$run\ended" "$(Now)`n"
    foreach ($file in 'out', 'err') { Move-Item "$run\writing-$file" "$run\$file" }
    Put "$run\code.new" "$($ran.code)`n"
    Move-Item "$run\code.new" "$run\code"
    # What it left behind can still print.
    if ($ran.outputs.Count) { Drain $ran.outputs }
}

function Logs($before, $most, $plugin) {
    foreach ($number in Numbers) {
        if ($most -le 0) { break }
        $run = Join-Path $runs $number
        if ($number -ge [long]$before -or -not [System.IO.File]::Exists("$run\about")) { continue }
        if ($plugin -and (Line "$run\plugin") -ne $plugin) { continue }
        $most = [int]$most - 1
        $goes = GoesOn $run
        $code = Line "$run\code"
        if ($code -eq '-' -and -not $goes) { $code = 'lost' }
        $out = Bytes "$run\out"; $err = Bytes "$run\err"
        Say "$number $(Line "$run\started") $(Line "$run\ended") $code $($out.Length) $($err.Length)"
        Say (Line "$run\about")
        Raw $out; Raw $err
    }
}

function Manifests($paths) {
    Say $state; Say $base; Say $here; Say (Script-File); Say (Newest)
    foreach ($path in $paths) {
        $file = if ([System.IO.Directory]::Exists($path)) { Join-Path $path 'apollo-plugin.toml' } else { $path }
        try {
            $bytes = [System.IO.File]::ReadAllBytes($file)
            Say ([System.IO.Path]::GetFullPath($file)); Say $bytes.Length; Raw $bytes
        } catch { Say $path; Say '-' }
    }
}

function Git-Said([string[]]$argv) {
    $ErrorActionPreference = 'Continue'
    $said = & $git @argv 2>&1 | Out-String
    if ($LASTEXITCODE) { throw $said.Trim() }
    $said.Trim()
}
function Get-Repository($plugins, $url, $reference) {
    $script:git = Find 'git'
    if (-not $git) { Fail 'there is no program git' }
    $env:GIT_TERMINAL_PROMPT = '0'
    $new = Join-Path (Join-Path $plugins '.new') ([guid]::NewGuid().ToString('N'))
    Folder $new
    try {
        [void](Git-Said 'init', $new)
        [void](Git-Said '-C', $new, 'remote', 'add', 'origin', $url)
        [void](Git-Said '-C', $new, 'fetch', '--depth', '1', 'origin', $reference)
        [void](Git-Said '-C', $new, 'checkout', '--detach', 'FETCH_HEAD')
        $commit = Git-Said '-C', $new, 'rev-parse', 'HEAD'
    } catch {
        Remove-Item -Recurse -Force $new
        Fail $_.Exception.Message
    }
    Say $new; Say $commit
}

function Within($folder, $parent) {
    $folder -and "$([System.IO.Path]::GetFullPath($folder))\".StartsWith("$parent\", 'OrdinalIgnoreCase')
}
# What any session uses: the list of plugins, and the lists and folders of the cores that run.
function In-Use($plugins) {
    $registry = Join-Path $plugins 'registry.json'
    if ([System.IO.File]::Exists($registry)) {
        (ConvertFrom-Json ([System.IO.File]::ReadAllText($registry, $utf8))).plugins.plugin_root
    }
    $sessions = & $core --json server ls | ConvertFrom-Json
    if (-not $sessions) { throw 'core does not say which sessions run' }
    $mine = $env:APC_SESSION, $env:APC_SOCKET
    try {
        $env:APC_SOCKET = $null
        foreach ($one in $sessions.sessions | Where-Object running) {
            $env:APC_SESSION = $one.session
            $list, $known = Ask @((Question 1 'terminal.list' @{}), (Question 2 'doc.get' @{ name = 'tui.plugins' }))
            if (-not $list.result -or -not $known.result) { throw "session $($one.session) does not answer" }
            $list.result.terminals.cwd
            $list.result.terminals.foreground.cwd
            $known.result.value.plugins.plugin_root
        }
    } finally { $env:APC_SESSION, $env:APC_SOCKET = $mine }
}
function Clean($plugins, $folders) {
    $every = Join-Path $base 'sessions'
    if ([System.IO.Directory]::Exists($every)) {
        $all = @(Get-ChildItem $every -Directory | ForEach-Object { Join-Path $_.FullName 'runs' } |
                Where-Object { [System.IO.Directory]::Exists($_) } | Get-ChildItem -Directory)
    } else { $all = @() }
    $all | Where-Object { $_.LastWriteTime -lt (Get-Date).AddDays(-30) -and -not (GoesOn $_.FullName) } |
        Remove-Item -Recurse -Force -ErrorAction SilentlyContinue
    $installed = Join-Path $plugins 'installations'
    if (-not [System.IO.Directory]::Exists($installed)) { return }
    try { $used = @($folders) + @(In-Use $plugins) } catch { return }
    $used += @($all | Where-Object { GoesOn $_.FullName } | ForEach-Object { Line "$($_.FullName)\root" })
    foreach ($old in Get-ChildItem $installed -Directory | Get-ChildItem -Directory) {
        $building = Get-Item (Join-Path $old.FullName '.building') -ErrorAction SilentlyContinue
        if ($building -and $building.LastWriteTime -gt (Get-Date).AddDays(-1)) { continue }
        if (-not [System.IO.Directory]::Exists((Join-Path $old.FullName 'checkout'))) { continue }
        if (-not ($used | Where-Object { Within $_ $old.FullName })) {
            Remove-Item -Recurse -Force $old.FullName -ErrorAction SilentlyContinue
        }
    }
}

function Ask([string[]]$asks) { @($asks | & $core connect | ForEach-Object { ConvertFrom-Json $_ }) }
function Question($id, $method, $params) {
    ConvertTo-Json -Compress -Depth 20 @{ jsonrpc = '2.0'; id = $id; method = $method; params = $params }
}
function Label($terminal, $name) {
    if ($terminal.labels -and $terminal.labels.PSObject.Properties[$name]) { $terminal.labels.$name } else { '' }
}
$held = $null; $since = 0; $known = @{}; $quiet = $true; $waits = @{}; $over = @(); $counted = 0

# An object of JSON as a table that keeps its order.
function As-Table($value) {
    $all = [ordered]@{}
    if ($value) { foreach ($entry in $value.PSObject.Properties) { $all[$entry.Name] = $entry.Value } }
    , $all
}

# The same as `look` in plugins.sh. False when it has to be done again.
function Look($event) {
    for ($try = 0; $try -lt 10; $try++) {
        if ($try) { Start-Sleep -Milliseconds 100 }
        $list, $noted, $lease, $layout = Ask @(
            (Question 1 'terminal.list' @{}), (Question 2 'doc.get' @{ name = 'apollo.hooks' }),
            (Question 3 'doc.get' @{ name = 'apollo.lease.hooks' }), (Question 4 'doc.get' @{ name = 'apollo.layout' }))
        if (-not $layout.result) { return $false }
        $before = $script:known
        $live = @{}
        foreach ($one in $list.result.terminals) {
            if ($one.address -notmatch '/') { $live[$one.address] = $one }
        }
        $lease = $lease.result
        if ($lease.version -ne $script:held) { $script:held = $lease.version; $script:since = $lease.now_ms }
        $script:quiet = $lease.value.expires_ms -gt 0 -and $lease.now_ms - $script:since -lt 20000
        if ($script:quiet) { $script:known = $live; return $true }
        $document = As-Table $noted.result.value
        $first = -not $document.agents
        $agents = As-Table $document.agents; $exits = As-Table $document.exits
        $hooks = @(); $labels = @(); $changed = $false
        $of = $event.params
        foreach ($id in @($agents.Keys)) {
            if (-not $live[$id]) { $agents.Remove($id); $changed = $true }
        }
        foreach ($id in $live.Keys) {
            $one = $live[$id]
            $pane = Label $one 'apollo.pane'
            if (-not $pane -or (Label $one 'apollo.detached') -or (Label $one 'tui.popup')) { continue }
            $status = if ($of.type -eq 'status' -and $of.terminal -eq $id) { $of.data.status } else { $one.status }
            $had = $agents[$id]
            if (-not $status) {
                if (-not $had -or $had.status -eq 'unknown') { continue }
                $hooks += , @('pane.agent_detected', $one, @{ released = $true }, $null)
                $agents.Remove($id); $changed = $true
                continue
            }
            $agent = if ($status.app) { $status.app } elseif ($one.status.app) { $one.status.app } else { $had.agent }
            if (-not $agent) { continue }
            $seen = Label $one 'apollo.seen'
            $word = switch ($status.state) {
                'working' { 'working' } { $_ -in 'blocked', 'error' } { 'blocked' }
                default {
                    if ($seen -eq '' -and $had.status -in 'working', 'blocked' -and $one.turn -gt 0) {
                        $labels += , @($id, "apollo.seen=$($one.turn - 1)"); 'done'
                    } elseif ($seen -ne '' -and $one.turn -gt [long]$seen) { 'done' } else { 'idle' }
                }
            }
            if ($had -and $had.agent -eq $agent -and $had.status -eq $word) { continue }
            $told = @{ agent = $agent; status = $word }
            if ($had.agent -ne $agent) { $hooks += , @('pane.agent_detected', $one, @{ agent = $agent }, $told) }
            if ($had.status -ne $word) {
                $hooks += , @('pane.agent_status_changed', $one, @{ agent = $agent; agent_status = $word }, $told)
            }
            $agents[$id] = @{ agent = $agent; status = $word; by = 'script' }
            $changed = $true
        }
        # Nobody told anything about agents yet: this is how it begins, and no news.
        if ($first) { $hooks = @(); $changed = $true }
        $panes = @{}
        foreach ($one in $layout.result.value.workspaces.tabs) {
            foreach ($pane in $one.panes.PSObject.Properties) { $panes[$pane.Name] = $pane.Value.terminal }
        }
        # A pane whose program runs again can end again.
        $running = @($live.Values | ForEach-Object { Label $_ 'apollo.pane' })
        foreach ($pane in @($exits.Keys)) {
            if ($pane -in $running -or -not $panes.ContainsKey($pane)) { $exits.Remove($pane); $changed = $true }
        }
        if ($of.type -eq 'finished' -and $of.data.reason -ne 'killed' -and -not $live[$of.terminal]) {
            $ended = $before[$of.terminal]
            $pane = if ($ended) { Label $ended 'apollo.pane' }
            # It ended before it was seen with this pane.
            if (-not $pane) { $pane = $panes.Keys | Where-Object { $panes[$_] -eq $of.terminal } | Select-Object -First 1 }
            if ($pane -and -not $exits.Contains($pane)) {
                if (-not $ended) { $ended = @{ address = $of.terminal } }
                $hooks += , @('pane.exited', $ended, @{}, $null, $pane)
                $exits[$pane] = $true; $changed = $true
            }
        }
        if (-not $changed) { $script:known = $live; return $true }
        $waiting = As-Table $document.waiting
        $all = @(foreach ($hook in $hooks) {
                $told = Told $hook[0] $hook[1] $hook[2] $hook[3] $layout.result.value $hook[4]
                $told.id = '{0:D13}-{1:D6}-script' -f [long]$lease.now_ms, (++$script:counted)
                $waiting[$told.id] = @{ owner = 'script'; teller = 'script'; since_ms = $lease.now_ms; event = $told.event }
                $told
            })
        $document.waiting = $waiting; $document.agents = $agents; $document.exits = $exits
        $write = @{ name = 'apollo.hooks'; ephemeral = $true; version = $noted.result.version; value = $document }
        if (-not (Ask (Question 1 'doc.set' $write))[0].result) { continue }
        $script:known = $live
        foreach ($label in $labels) { & $core label $label[0] $label[1] | Out-Null }
        foreach ($told in $all) { Run-Hooks $told.id $told.name $told.more; $script:over += $told.id }
        return $true
    }
    $false
}

# What a hook gets to hear about a terminal.
function Told($name, $terminal, $data, $told, $layout, $pane) {
    if (-not $pane) { $pane = Label $terminal 'apollo.pane' }
    $space = $pane -replace ':.*'
    $kind = $name -replace '\.', '_'
    $data.type = $kind; $data.pane_id = $pane; $data.workspace_id = $space
    $cwd = if ($terminal.foreground.cwd) { $terminal.foreground.cwd } else { $terminal.cwd }
    $context = [ordered]@{ workspace_id = $space }
    $its = $layout.workspaces | Where-Object { $_.id -eq $space } | Select-Object -First 1
    $label = Label $terminal 'apollo.space-name'
    if (-not $label) { $label = $its.name }
    if ($label) { $context.workspace_label = $label }
    if ($cwd) { $context.workspace_cwd = $cwd } elseif ($its) { $context.workspace_cwd = $its.cwd }
    $tab = $null
    foreach ($one in $layout.workspaces) {
        for ($at = 0; $at -lt $one.tabs.Count; $at++) {
            if ($one.tabs[$at].panes.PSObject.Properties[$pane]) {
                $tab = $one.tabs[$at]
                $context.tab_id = $tab.id
                $context.tab_label = if ($tab.name) { $tab.name } else { "$($at + 1)" }
            }
        }
    }
    $context.focused_pane_id = $pane
    if ($cwd) { $context.focused_pane_cwd = $cwd }
    if ($told) { $context.focused_pane_agent = $told.agent; $context.focused_pane_status = $told.status }
    $context.invocation_source = 'api'; $context.correlation_id = $name
    $event = [ordered]@{ event = $kind; data = $data }
    $more = @{
        APOLLO_PLUGIN_EVENT = $name; APC_TERMINAL_ID = $terminal.address
        APOLLO_WORKSPACE_ID = $space; APOLLO_PANE_ID = $pane
        APOLLO_PLUGIN_EVENT_JSON = ConvertTo-Json -Compress -Depth 20 $event
        APOLLO_PLUGIN_CONTEXT_JSON = ConvertTo-Json -Compress -Depth 20 $context
    }
    if ($tab) { $more.APOLLO_TAB_ID = $tab.id }
    @{ name = $name; more = $more; event = $event }
}

function Run-Hooks($once, $name, $more) {
    if (-not [System.IO.File]::Exists($table)) { return }
    $text = [System.IO.File]::ReadAllText($table, $utf8)
    if (-not $text) { return }
    foreach ($hook in @((ConvertFrom-Json $text).$name)) {
        if (-not $hook) { continue }
        $more.APOLLO_PLUGIN_ID = $hook.id
        # One that can not start does not keep the others from it.
        try {
            [void](Start-Run "$once-$($hook.name)" $hook.plugin $hook.root $hook.config $hook.about $hook.argv $more)
        } catch { [Console]::Error.WriteLine($_) }
    }
}

# Whether a session begins: no terminal has a program that ran before this core did. $null: core
# does not say.
function Begins {
    # The time first: with it after, core would look younger than it is.
    $clock, $status, $list = Ask @((Question 1 'doc.get' @{ name = 'apollo.clock' }),
        (Question 2 'server.status' @{}), (Question 3 'terminal.list' @{}))
    if (-not $status.result -or -not $list.result) { return $null }
    $start = $clock.result.now_ms - $status.result.uptime_ms
    foreach ($one in $list.result.terminals) {
        if (-not $one.pid -or $one.address -match '/' -or $one.created_ms -ge $start) { continue }
        $all = (Ask (Question 1 'terminal.processes' @{ terminal = $one.address }))[0].result.processes
        if ($all | Where-Object { $_.pid -eq $one.pid -and $_.started_ms -lt $start }) { return $false }
    }
    $true
}

# The same as LEFT in plugins.sh: runs the hooks that wait for nobody.
function Left {
    for ($try = 0; $try -lt 10; $try++) {
        $hooks, $layout = Ask @(
            (Question 1 'doc.get' @{ name = 'apollo.hooks' }), (Question 2 'doc.get' @{ name = 'apollo.layout' }))
        if (-not $hooks.result -or -not $layout.result) { return }
        $document = As-Table $hooks.result.value
        $now = $hooks.result.now_ms
        $waiting = [ordered]@{}; $mine = [ordered]@{}; $waits = @{}; $changed = $false
        if (-not $document.started) {
            $begins = Begins
            if ($null -eq $begins) { return }
            if ($begins) {
                $id = '{0:D13}-000000-script' -f [long]$now
                $mine[$id] = $waiting[$id] = @{ owner = 'script'; teller = 'script'; since_ms = $now }
            }
            $document.started = $true; $changed = $true
        }
        $all = if ($hooks.result.value.waiting) { @($hooks.result.value.waiting.PSObject.Properties) } else { @() }
        foreach ($entry in $all) {
            $id = $entry.Name; $hook = $entry.Value
            if ($id -in $script:over) { $changed = $true; continue }
            $key = "$id/$($hook.owner)"
            $first = if ($script:waits[$key]) { $script:waits[$key] } else { $now }
            # Clocks of computers differ, so what counts is how long this was seen.
            if ($hook.owner -eq 'script') { $mine[$id] = $hook
            } elseif ($now - $first -ge 60000) { $hook.owner = 'script'; $mine[$id] = $hook; $changed = $true
            } else { $waits[$key] = $first }
            $waiting[$id] = $hook
        }
        $script:waits = $waits
        if ($changed) {
            $document.waiting = $waiting
            $write = @{ name = 'apollo.hooks'; ephemeral = $true; version = $hooks.result.version; value = $document }
            if (-not (Ask (Question 1 'doc.set' $write))[0].result) { continue }
        }
        # They are noted as over next time, which has to work before they are looked at again.
        $script:over = @($mine.Keys)
        foreach ($id in $mine.Keys) {
            $hook = $mine[$id]
            if (-not $hook.event) {
                $context = '{"invocation_source":"startup","correlation_id":"plugin.startup"}'
                Run-Hooks $id 'startup' @{ APOLLO_PLUGIN_EVENT = 'startup'; APOLLO_PLUGIN_CONTEXT_JSON = $context }
            # Without its change of the layout, nothing happened.
            } elseif (-not $hook.layout -or $hook.layout -le $layout.result.version) {
                Tell-Left $id $hook.event $layout.result.value
            }
        }
        if (-not $script:over.Count) {
            # Nobody can begin these again.
            if (-not $waiting.Count -and [System.IO.Directory]::Exists($marks)) {
                Get-ChildItem $marks -File | Where-Object LastWriteTime -lt (Get-Date).AddHours(-1) |
                    Remove-Item -ErrorAction SilentlyContinue
            }
            return
        }
    }
}

function Tell-Left($once, $event, $layout) {
    $name = ([regex]'_').Replace($event.event, '.', 1)
    $ids = @{}
    foreach ($what in 'workspace', 'tab', 'pane') {
        foreach ($at in $event.data, $event.data.workspace, $event.data.tab, $event.data.pane) {
            if (-not $ids[$what] -and $at."${what}_id" -is [string]) { $ids[$what] = $at."${what}_id" }
        }
    }
    if (-not $ids.workspace) { $ids.workspace = @($event.data.workspace_ids)[0] }
    $context = [ordered]@{}
    $more = @{ APOLLO_PLUGIN_EVENT = $name; APOLLO_PLUGIN_EVENT_JSON = ConvertTo-Json -Compress -Depth 20 $event }
    if ($ids.workspace) {
        $more.APOLLO_WORKSPACE_ID = $context.workspace_id = $ids.workspace
        $space = $layout.workspaces | Where-Object { $_.id -eq $ids.workspace } | Select-Object -First 1
        if ($space.name) { $context.workspace_label = $space.name }
        if ($space) { $context.workspace_cwd = $space.cwd }
    }
    if ($ids.tab) { $more.APOLLO_TAB_ID = $context.tab_id = $ids.tab }
    if ($ids.pane) { $more.APOLLO_PANE_ID = $context.focused_pane_id = $ids.pane }
    $context.invocation_source = 'api'; $context.correlation_id = $name
    $more.APOLLO_PLUGIN_CONTEXT_JSON = ConvertTo-Json -Compress -Depth 20 $context
    Run-Hooks $once $name $more
}

# Looks after an event, and first after those that it could not yet.
$later = New-Object System.Collections.Generic.Queue[object]
$failed = 0
function Hear($event) {
    $later.Enqueue($event)
    while ($later.Count) {
        $done = try { Look $later.Peek() } catch { [Console]::Error.WriteLine($_); $false }
        if (-not $done -and ++$script:failed -lt 20) { return }
        $script:failed = 0
        $event = $later.Dequeue()
        try { if (-not $script:quiet -and (-not $event -or $event.terminals -or $script:over.Count)) { Left } }
        catch { [Console]::Error.WriteLine($_) }
    }
}
function Has-Hooks { [System.IO.File]::Exists($table) -and (Get-Item $table).Length }

# Runs hooks while no helper of a client does. It ends when no plugin has any.
function Follow {
    while (Has-Hooks) {
        $info = New-Object System.Diagnostics.ProcessStartInfo $core, 'events'
        $info.UseShellExecute = $false
        $info.RedirectStandardOutput = $true
        $info.StandardOutputEncoding = $utf8
        $events = [System.Diagnostics.Process]::Start($info)
        $line = $events.StandardOutput.ReadLineAsync()
        while (Has-Hooks) {
            # From time to time, as nobody tells when a lease runs out.
            if (-not $line.Wait(5000)) { Hear $null; continue }
            if ($null -eq $line.Result) { break }
            $event = ConvertFrom-Json $line.Result
            $line = $events.StandardOutput.ReadLineAsync()
            $of = $event.params
            if ($event.terminals -or $of.terminals -or $of.type -in 'status', 'finished', 'labels' -or
                $of.data.name -eq 'apollo.lease.hooks') { Hear $event }
        }
        if (-not $events.HasExited) { $events.Kill() }
        Start-Sleep 1
    }
}

Settle
switch ($job) {
    'start' {
        try { Say (Start-Run $rest[0] $rest[1] $rest[2] $rest[3] $rest[4] @($rest | Select-Object -Skip 5)) }
        catch { Fail $_ }
    }
    'carry' { Carry $rest[0] $rest[1] $rest[2] @($rest | Select-Object -Skip 3) }
    'logs' { Logs $rest[0] $rest[1] $rest[2] }
    'manifests' { Manifests $rest }
    'get' { Get-Repository $rest[0] $rest[1] $rest[2] }
    'build' {
        $said = Join-Path $env:TEMP ([guid]::NewGuid().ToString('N'))
        Folder $said
        Remove-Item Env:APC_SESSION, Env:APC_SOCKET, Env:APC_TERMINAL_ID -ErrorAction SilentlyContinue
        $code = (Run $rest[0] @($rest | Select-Object -Skip 1) "$said\out" "$said\err").code
        Raw (Bytes "$said\out" -last)
        $bytes = Bytes "$said\err" -last
        [Console]::OpenStandardError().Write($bytes, 0, $bytes.Length)
        Remove-Item -Recurse -Force $said -ErrorAction SilentlyContinue
        exit $code
    }
    'place' {
        $all = Join-Path (Join-Path $rest[0] 'installations') $rest[1]
        $to = Join-Path $all ([guid]::NewGuid().ToString('N'))
        Folder $to
        Put (Join-Path $to '.building') ''
        Move-Item $rest[2] (Join-Path $to 'checkout')
        Say $to
    }
    'built' { Remove-Item (Join-Path $rest[0] '.building') -ErrorAction SilentlyContinue }
    'drop' {
        foreach ($folder in $rest) {
            if ($folder -match '[\\/](\.new|installations[\\/][^\\/]+)[\\/][^\\/]+$' -and
                [System.IO.Directory]::Exists($folder)) { Remove-Item -Recurse -Force $folder }
        }
    }
    'clean' { Clean $rest[0] @($rest | Select-Object -Skip 1) }
    'follow' { Follow }
    default { Fail "no job $job" }
}
