# What plugins.sh does, on a computer with Windows: the same jobs with the same answers.
# The name of the folders of Apollo, the job and its arguments come as arguments, or as JSON in
# APOLLO_ARGS, where every text is safe.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$utf8 = New-Object System.Text.UTF8Encoding $false
$OutputEncoding = $utf8
try { [Console]::OutputEncoding = $utf8 } catch {}

$app, $job, $rest = if ($args.Count) { $args } else { @(ConvertFrom-Json $env:APOLLO_ARGS) }
$rest = @($rest)
$script = $env:APOLLO_SCRIPT
Remove-Item Env:APOLLO_SCRIPT, Env:APOLLO_ARGS -ErrorAction SilentlyContinue
$local = if ($env:XDG_STATE_HOME) { $env:XDG_STATE_HOME } else { $env:LOCALAPPDATA }
$state = Join-Path $local $app
$here = $state
if ($env:APC_SESSION -and $env:APC_SESSION -ne 'default') {
    $here = Join-Path (Join-Path $state 'sessions') $env:APC_SESSION
}
$runs = Join-Path $here 'plugin-runs'
$table = Join-Path $here 'plugin-hooks'
$bin = Join-Path $state 'plugin-bin'
$MOST = 32
$KEPT = 200
$OUTPUT = 65537
# Core puts itself there on other machines, and not every PATH has that folder.
$env:PATH += ";$env:USERPROFILE\.local\bin"
$core = if (Get-Command apollo-core -ErrorAction SilentlyContinue) { 'apollo-core' } else { 'apc' }

function Fail($why) { [Console]::Error.WriteLine($why); exit 1 }
function Folder($path) { [void][System.IO.Directory]::CreateDirectory($path) }
function Put($path, $text) { [System.IO.File]::WriteAllText($path, $text, $utf8) }
function Line($path) {
    if (-not [System.IO.File]::Exists($path)) { return '-' }
    $line = @([System.IO.File]::ReadAllLines($path, $utf8))[0]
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

function Settle {
    if (-not $script) { return }
    Folder $bin
    $file = Join-Path $bin 'plugins.ps1'
    if (-not [System.IO.File]::Exists($file) -or [System.IO.File]::ReadAllText($file, $utf8) -ne $script) {
        Put "$file.new" $script
        Move-Item -Force "$file.new" $file
    }
    $stand = Join-Path $bin 'apollo.cmd'
    if (-not [System.IO.File]::Exists($stand)) {
        Put $stand ("@echo apollo is not on this computer: plugins here use apc (wiki: Plugins) 1>&2`r`n" +
            "@exit /b 127`r`n")
    }
}

function GoesOn($run) {
    if ([System.IO.File]::Exists("$run\code")) { return $false }
    if ([System.IO.File]::Exists("$run\pid")) {
        $id, $since = [System.IO.File]::ReadAllLines("$run\pid")
        $process = Get-Process -Id $id -ErrorAction SilentlyContinue
        return $process -and "$($process.StartTime.Ticks)" -eq $since
    }
    $since = Line "$run\started"
    $since -ne '-' -and (Now) - [long]$since -lt 10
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
# Runs a program of a plugin. Gives its exit code.
function Run($root, [string[]]$argv, $out, $err) {
    $program = $argv[0]
    if ($program -match '[\\/]' -and -not [System.IO.Path]::IsPathRooted($program)) {
        $program = [System.IO.Path]::GetFullPath((Join-Path $root $program))
    } elseif ([System.IO.File]::Exists((Join-Path $root $program))) {
        $program = Join-Path $root $program
    } else {
        $found = Get-Command $program -CommandType Application -ErrorAction SilentlyContinue |
            Select-Object -First 1
        if ($found) { $program = $found.Source }
    }
    $words = @($argv | Select-Object -Skip 1 | ForEach-Object { Quoted $_ })
    $info = New-Object System.Diagnostics.ProcessStartInfo
    if ($program -match '\.(cmd|bat)$') {
        $info.FileName = $env:ComSpec
        $words = @('/d', '/c', (Quoted $program)) + $words
    } else { $info.FileName = $program }
    $info.Arguments = $words -join ' '
    $info.WorkingDirectory = $root
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $info.RedirectStandardOutput = $info.RedirectStandardError = $true
    $files = @($out, $err) | ForEach-Object {
        New-Object System.IO.FileStream $_, 'Create', 'Write', 'ReadWrite, Delete', 1
    }
    try {
        $process = [System.Diagnostics.Process]::Start($info)
    } catch {
        $why = $utf8.GetBytes("$($_.Exception.Message)`n")
        $files[1].Write($why, 0, $why.Length)
        $files | ForEach-Object Dispose
        return 127
    }
    $process.StandardInput.Close()
    $copies = @($process.StandardOutput.BaseStream.CopyToAsync($files[0]),
        $process.StandardError.BaseStream.CopyToAsync($files[1]))
    $process.WaitForExit()
    # What it left behind can keep them open.
    [void][System.Threading.Tasks.Task]::WaitAll($copies, 1000)
    $files | ForEach-Object Flush
    $process.ExitCode
}

# This file as a process that goes on alone, with these arguments and more variables.
function Apart($arguments, $variables) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = 'powershell.exe'
    $file = Quoted (Join-Path $bin 'plugins.ps1')
    $info.Arguments = "-NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $file"
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    foreach ($name in $variables.Keys) { $info.EnvironmentVariables[$name] = $variables[$name] }
    $info.EnvironmentVariables['APOLLO_ARGS'] = ConvertTo-Json -Compress @($arguments)
    [System.Diagnostics.Process]::Start($info)
}

function Start-Run($plugin, $root, $config, $about, [string[]]$argv, $more = @{}) {
    $own = Join-Path (Join-Path $state 'plugins') $plugin
    foreach ($folder in $runs, $config, $own) { Folder $folder }
    $variables = @{
        APOLLO_PLUGIN_ROOT = $root; APOLLO_PLUGIN_CONFIG_DIR = $config
        APOLLO_PLUGIN_STATE_DIR = $own; APOLLO_BIN_PATH = Join-Path $bin 'apollo.cmd'
        APOLLO_ENV = '1'
    }
    foreach ($name in $more.Keys) { $variables[$name] = $more[$name] }
    $count = 0; $same = 1
    foreach ($number in Numbers) {
        $run = Join-Path $runs $number
        if (GoesOn $run) { $count++ }
        elseif ((Line "$run\plugin") -eq $plugin -and ++$same -gt $KEPT) {
            Remove-Item -Recurse -Force $run -ErrorAction SilentlyContinue
        }
    }
    $next = Line (Join-Path $runs '.next')
    $number = if ($next -match '^\d+$') { [long]$next } else { 1 }
    # Who makes the folder has the number.
    while ($true) {
        $run = Join-Path $runs $number
        try { [void](New-Item -ItemType Directory $run); break } catch {
            if (-not [System.IO.Directory]::Exists($run)) { Fail "cannot write to $runs" }
            $number++
        }
    }
    Put (Join-Path $runs '.next') "$($number + 1)`n"
    $since = Now
    Put "$run\started" "$since`n"
    Put "$run\plugin" "$plugin`n"
    Put "$run\root" "$root`n"
    Put "$run\about" "$about`n"
    if ($count -ge $MOST) {
        Put "$run\code" "limit`n"
        return "limit $number $since"
    }
    $process = Apart (@($app, 'carry', $run, $root) + $argv) $variables
    Put "$run\pid" "$($process.Id)`n$($process.StartTime.Ticks)`n"
    "started $number $since"
}

function Carry($run, $root, [string[]]$argv) {
    $code = Run $root $argv "$run\writing-out" "$run\writing-err"
    Put "$run\ended" "$(Now)`n"
    foreach ($file in 'out', 'err') {
        [System.IO.File]::WriteAllBytes("$run\$file", (Bytes "$run\writing-$file"))
        Remove-Item "$run\writing-$file" -ErrorAction SilentlyContinue
    }
    Put "$run\code.new" "$code`n"
    Move-Item "$run\code.new" "$run\code"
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
    Say $state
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
    $said = & git @argv 2>&1 | Out-String
    if ($LASTEXITCODE) { throw $said.Trim() }
    $said.Trim()
}
function Get-Repository($plugins, $url, $reference) {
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
function Clean($plugins, $folders) {
    $all = Join-Path $plugins 'installations'
    if (-not [System.IO.Directory]::Exists($all)) { return }
    $used = @($folders) + @(Numbers | ForEach-Object { Join-Path $runs $_ } |
            Where-Object { GoesOn $_ } | ForEach-Object { Line "$_\root" })
    foreach ($old in Get-ChildItem $all -Directory | Get-ChildItem -Directory) {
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
$held = $null; $since = 0; $known = @{}; $quiet = $true; $waits = @{}; $over = @()

# The same as LOOK in plugins.sh.
function Look($event) {
    for ($try = 0; $try -lt 10; $try++) {
        $list, $heard, $lease, $layout = Ask @(
            (Question 1 'terminal.list' @{}), (Question 2 'doc.get' @{ name = 'tui.hooks.agents' }),
            (Question 3 'doc.get' @{ name = 'tui.lease.hooks' }), (Question 4 'doc.get' @{ name = 'apollo.layout' }))
        if (-not $layout.result) { return }
        $before = $script:known
        $live = @{}
        foreach ($one in $list.result.terminals) {
            if ($one.address -notmatch '/') { $live[$one.address] = $one }
        }
        $script:known = $live
        $lease = $lease.result
        if ($lease.version -ne $script:held) { $script:held = $lease.version; $script:since = $lease.now_ms }
        $script:quiet = $lease.value.expires_ms -gt 0 -and $lease.now_ms - $script:since -lt 20000
        if ($script:quiet) { return }
        $agents = @{}
        if ($heard.result.value) {
            foreach ($entry in $heard.result.value.PSObject.Properties) { $agents[$entry.Name] = $entry.Value }
        }
        $hooks = @(); $labels = @(); $changed = $false
        $of = $event.params
        foreach ($id in @($agents.Keys)) {
            if ($id -notlike 'exit *' -and -not $live[$id]) { $agents.Remove($id); $changed = $true }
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
        $ended = if ($of.type -eq 'finished' -and $of.data.reason -ne 'killed') { $before[$of.terminal] }
        $pane = if ($ended) { Label $ended 'apollo.pane' }
        if ($pane -and -not $agents["exit $pane"]) {
            $hooks += , @('pane.exited', $ended, @{}, $null)
            $agents["exit $pane"] = @{ by = 'script' }; $changed = $true
        }
        if (-not $heard.result.value) { $hooks = @(); $changed = $true }
        if (-not $changed) { return }
        $write = @{ name = 'tui.hooks.agents'; ephemeral = $true; version = $heard.result.version; value = $agents }
        if (-not (Ask (Question 1 'doc.set' $write))[0].result) { continue }
        foreach ($label in $labels) { & $core label $label[0] $label[1] | Out-Null }
        foreach ($hook in $hooks) { Tell $hook[0] $hook[1] $hook[2] $hook[3] $layout.result.value }
        return
    }
}

function Tell($name, $terminal, $data, $told, $layout) {
    $pane = Label $terminal 'apollo.pane'
    $space = $pane -replace ':.*'
    $kind = $name -replace '\.', '_'
    $data.type = $kind; $data.pane_id = $pane; $data.workspace_id = $space
    $cwd = if ($terminal.foreground.cwd) { $terminal.foreground.cwd } else { $terminal.cwd }
    $context = [ordered]@{ workspace_id = $space }
    $label = Label $terminal 'apollo.space-name'
    if ($label) { $context.workspace_label = $label }
    $context.workspace_cwd = $cwd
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
    $context.focused_pane_id = $pane; $context.focused_pane_cwd = $cwd
    if ($told) { $context.focused_pane_agent = $told.agent; $context.focused_pane_status = $told.status }
    $context.invocation_source = 'api'; $context.correlation_id = $name
    $more = @{
        APOLLO_PLUGIN_EVENT = $name; APC_TERMINAL_ID = $terminal.address
        APOLLO_WORKSPACE_ID = $space; APOLLO_PANE_ID = $pane
        APOLLO_PLUGIN_EVENT_JSON = ConvertTo-Json -Compress -Depth 20 ([ordered]@{ event = $kind; data = $data })
        APOLLO_PLUGIN_CONTEXT_JSON = ConvertTo-Json -Compress -Depth 20 $context
    }
    if ($tab) { $more.APOLLO_TAB_ID = $tab.id }
    Run-Hooks $name $more
}

function Run-Hooks($name, $more) {
    if (-not [System.IO.File]::Exists($table)) { return }
    $hooks = ConvertFrom-Json ([System.IO.File]::ReadAllText($table, $utf8))
    foreach ($hook in @($hooks.$name)) {
        if (-not $hook) { continue }
        $more.APOLLO_PLUGIN_ID = $hook.id
        [void](Start-Run $hook.plugin $hook.root $hook.config $hook.about $hook.argv $more)
    }
}

# The same as LEFT in plugins.sh: runs the hooks that wait for nobody.
function Left {
    for ($try = 0; $try -lt 10; $try++) {
        $hooks, $layout = Ask @(
            (Question 1 'doc.get' @{ name = 'tui.hooks' }), (Question 2 'doc.get' @{ name = 'apollo.layout' }))
        if (-not $hooks.result -or -not $layout.result) { return }
        $now = $hooks.result.now_ms
        $waiting = [ordered]@{}; $mine = [ordered]@{}; $waits = @{}; $changed = $false
        if (-not $hooks.result.value.started) {
            $id = '{0:D13}-000001-script' -f [long]$now
            $mine[$id] = $waiting[$id] = @{ owner = 'script'; teller = 'script'; since_ms = $now }
            $changed = $true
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
            $value = @{ started = $true; waiting = $waiting }
            $write = @{ name = 'tui.hooks'; ephemeral = $true; version = $hooks.result.version; value = $value }
            if (-not (Ask (Question 1 'doc.set' $write))[0].result) { continue }
        }
        # They are noted as over next time, which has to work before they are looked at again.
        $script:over = @($mine.Keys)
        foreach ($hook in $mine.Values) {
            if (-not $hook.event) {
                $context = '{"invocation_source":"startup","correlation_id":"plugin.startup"}'
                Run-Hooks 'startup' @{ APOLLO_PLUGIN_EVENT = 'startup'; APOLLO_PLUGIN_CONTEXT_JSON = $context }
            # Without its change of the layout, nothing happened.
            } elseif (-not $hook.layout -or $hook.layout -le $layout.result.version) {
                Tell-Left $hook.event $layout.result.value
            }
        }
        if (-not $script:over.Count) { return }
    }
}

function Tell-Left($event, $layout) {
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
    Run-Hooks $name $more
}

function Follow {
    while ([System.IO.File]::Exists($table)) {
        $info = New-Object System.Diagnostics.ProcessStartInfo $core, 'events'
        $info.UseShellExecute = $false
        $info.RedirectStandardOutput = $true
        $info.StandardOutputEncoding = $utf8
        $events = [System.Diagnostics.Process]::Start($info)
        $line = $events.StandardOutput.ReadLineAsync()
        while ([System.IO.File]::Exists($table)) {
            # From time to time, as nobody tells when a lease runs out.
            if (-not $line.Wait(5000)) { Look $null; if (-not $script:quiet) { Left }; continue }
            if ($null -eq $line.Result) { break }
            $event = ConvertFrom-Json $line.Result
            $line = $events.StandardOutput.ReadLineAsync()
            $of = $event.params
            if ($event.terminals -or $of.terminals -or $of.type -in 'status', 'finished', 'labels' -or
                $of.data.name -eq 'tui.lease.hooks') { Look $event }
            if ($event.terminals -and -not $script:quiet) { Left }
        }
        if (-not $events.HasExited) { $events.Kill() }
        Start-Sleep 1
    }
}

Settle
switch ($job) {
    'start' { Say (Start-Run $rest[0] $rest[1] $rest[2] $rest[3] @($rest | Select-Object -Skip 4)) }
    'carry' { Carry $rest[0] $rest[1] @($rest | Select-Object -Skip 2) }
    'logs' { Logs $rest[0] $rest[1] $rest[2] }
    'manifests' { Manifests $rest }
    'get' { Get-Repository $rest[0] $rest[1] $rest[2] }
    'build' {
        $said = Join-Path $env:TEMP ([guid]::NewGuid().ToString('N'))
        Folder $said
        Remove-Item Env:APC_SESSION, Env:APC_SOCKET, Env:APC_TERMINAL_ID -ErrorAction SilentlyContinue
        $code = Run $rest[0] @($rest | Select-Object -Skip 1) "$said\out" "$said\err"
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
    'hooks' {
        Folder $here
        $input = New-Object System.IO.StreamReader ([Console]::OpenStandardInput()), $utf8
        Put "$table.new" $input.ReadToEnd()
        Move-Item -Force "$table.new" $table
        Say (Join-Path $bin 'plugins.ps1')
    }
    'no-hooks' { Remove-Item $table -ErrorAction SilentlyContinue }
    'follow' { Follow }
    default { Fail "no job $job" }
}
