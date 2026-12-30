# installed by apollo
# managed by apollo; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# APOLLO_INTEGRATION_ID=qwen
# APOLLO_INTEGRATION_VERSION=3

param([string]$Action = "")

if ($Action -ne "session") { exit 0 }
if ($env:APOLLO_ENV -ne "1") { exit 0 }
if ([string]::IsNullOrWhiteSpace($env:APOLLO_PANE_ID)) { exit 0 }

# Runs apollo without a window or output. After three seconds it is stopped, so the
# agent never waits longer.
function Invoke-Apollo {
    param([string[]]$Arguments)
    try {
        $quoted = foreach ($argument in $Arguments) {
            '"' + ($argument -replace '(\\*)"', '$1$1\"' -replace '(\\+)$', '$1$1') + '"'
        }
        $info = New-Object System.Diagnostics.ProcessStartInfo
        $info.FileName = if ([string]::IsNullOrWhiteSpace($env:APOLLO_BIN_PATH)) { "apollo" } else { $env:APOLLO_BIN_PATH }
        $info.Arguments = $quoted -join " "
        $info.UseShellExecute = $false
        $info.CreateNoWindow = $true
        $info.RedirectStandardOutput = $true
        $info.RedirectStandardError = $true
        $process = [System.Diagnostics.Process]::Start($info)
        if (-not $process.WaitForExit(3000)) { $process.Kill() }
    } catch {
        # A hook stays silent when apollo is missing.
        $null = $_
    }
}

# Read hook input as raw bytes so UTF-8 payloads decode correctly even when the
# console input code page is not UTF-8 (for example CP949 on Korean Windows).
$stdinReader = New-Object System.IO.StreamReader([Console]::OpenStandardInput(), [System.Text.Encoding]::UTF8)
$inputText = $stdinReader.ReadToEnd()
try {
    $payload = if ([string]::IsNullOrWhiteSpace($inputText)) { $null } else { $inputText | ConvertFrom-Json }
} catch {
    $payload = $null
}

if ($null -eq $payload -or [string]::IsNullOrWhiteSpace($payload.session_id)) { exit 0 }

$seq = [DateTime]::UtcNow.Ticks
$commandArgs = @(
    "pane", "report-agent-session", $env:APOLLO_PANE_ID,
    "--source", "apollo:qwen", "--agent", "qwen",
    "--agent-session-id", [string]$payload.session_id,
    "--seq", [string]$seq
)
if ($payload.source -in @("startup", "resume", "clear", "compact", "branch")) {
    $commandArgs += @("--session-start-source", [string]$payload.source)
}
Invoke-Apollo $commandArgs
