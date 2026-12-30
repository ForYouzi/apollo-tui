# installed by apollo
# managed by apollo; reinstalling or updating the integration overwrites this file.
# add custom hooks beside this file instead of editing it.
# APOLLO_INTEGRATION_ID=antigravity_cli
# APOLLO_INTEGRATION_VERSION=5

# Session-only: this hook reports the Antigravity conversation so Apollo can
# resume the pane. Lifecycle state comes from Apollo's screen detection.

param([string]$Action = "")

# Antigravity CLI expects a JSON object on stdout and this hook never injects
# anything, so every exit path emits an empty object.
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
try {
    $payload = if ([string]::IsNullOrWhiteSpace($inputText)) { $null } else { $inputText | ConvertFrom-Json }
} catch {
    Exit-Hook
}

if ($null -eq $payload) { Exit-Hook }

$conversationId = if ($payload.conversationId -is [string]) { $payload.conversationId } else { $null }
if ([string]::IsNullOrWhiteSpace($conversationId)) { Exit-Hook }

$seq = [DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds()
$report = @(
    "pane", "report-agent-session", $env:APOLLO_PANE_ID,
    "--source", "apollo:antigravity_cli", "--agent", "agy",
    "--agent-session-id", $conversationId, "--seq", $seq
)
if ($payload.transcriptPath -is [string] -and -not [string]::IsNullOrWhiteSpace($payload.transcriptPath)) {
    $report += @("--agent-session-path", $payload.transcriptPath)
}
Invoke-Apollo $report

Exit-Hook
