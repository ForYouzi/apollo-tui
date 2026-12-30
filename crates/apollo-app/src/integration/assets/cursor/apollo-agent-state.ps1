# managed by apollo; reinstalling the integration replaces this file.
# APOLLO_INTEGRATION_ID=cursor
# APOLLO_INTEGRATION_VERSION=3

param([string]$Action = "")

function Exit-Hook {
    Write-Output "{}"
    exit 0
}

if ($Action -ne "session") { Exit-Hook }
if ($env:APOLLO_ENV -ne "1") { Exit-Hook }
if ([string]::IsNullOrWhiteSpace($env:APOLLO_PANE_ID)) { Exit-Hook }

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
$jsonStart = $inputText.IndexOf("{")
if ($jsonStart -gt 0) {
    $inputText = $inputText.Substring($jsonStart)
}
try {
    $payload = if ([string]::IsNullOrWhiteSpace($inputText)) { $null } else { $inputText | ConvertFrom-Json }
} catch {
    Exit-Hook
}

if ($null -eq $payload) { Exit-Hook }
$event = if ($payload.hook_event_name -is [string]) { $payload.hook_event_name } else { $payload.hookEventName }
if (-not [string]::IsNullOrWhiteSpace($event) -and $event -ne "sessionStart") { Exit-Hook }

$sessionId = $null
foreach ($name in @("session_id", "sessionId", "conversation_id", "conversationId")) {
    $value = $payload.$name
    if ($value -is [string] -and -not [string]::IsNullOrWhiteSpace($value)) {
        $sessionId = $value
        break
    }
}
if ([string]::IsNullOrWhiteSpace($sessionId)) { Exit-Hook }

$seq = [DateTime]::UtcNow.Ticks
Invoke-Apollo @(
    "pane", "report-agent-session", $env:APOLLO_PANE_ID,
    "--source", "apollo:cursor", "--agent", "cursor",
    "--agent-session-id", $sessionId, "--seq", $seq
)

Exit-Hook
