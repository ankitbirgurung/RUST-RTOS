[CmdletBinding()]
param(
    # QEMU system emulator executable (default: qemu-system-arm on PATH).
    [string]$Qemu = 'qemu-system-arm',

    # Optional explicit firmware directory; defaults to target\firmware.
    [string]$FirmwareDir = '',

    # Use the ELF already in FirmwareDir instead of running tools\build.ps1.
    [switch]$SkipBuild,

    [int]$TimeoutSeconds = 30
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'common.ps1')
$repoRoot = Get-RepoRoot

if ([string]::IsNullOrWhiteSpace($FirmwareDir)) {
    $FirmwareDir = Join-Path $repoRoot 'target\firmware'
}

$qemuCommand = Get-Command $Qemu -ErrorAction SilentlyContinue
if ($null -eq $qemuCommand) {
    throw "QEMU executable '$Qemu' was not found on PATH. Install QEMU (for example 'winget install SoftwareFreedomConservancy.QEMU') or pass -Qemu <path to qemu-system-arm.exe>."
}
$qemuPath = $qemuCommand.Source

if (-not $SkipBuild) {
    & (Join-Path $PSScriptRoot 'build.ps1')
    if ($LASTEXITCODE -ne 0) {
        throw "firmware build failed with exit code $LASTEXITCODE"
    }
}

$images = @(
    @{ Name = 'qemu-m3'; Marker = 'QEMU-M3 RESULT: PASS' },
    @{ Name = 'qemu-preempt-yield'; Marker = 'QEMU-PREEMPT-YIELD RESULT: PASS' },
    @{ Name = 'qemu-preempt-slice'; Marker = 'QEMU-PREEMPT-SLICE RESULT: PASS' },
    @{ Name = 'qemu-preempt-sleep'; Marker = 'QEMU-PREEMPT-SLEEP RESULT: PASS' },
    @{ Name = 'qemu-preempt-overflow'; Marker = 'QEMU-PREEMPT-OVERFLOW RESULT: PASS' },
    @{ Name = 'qemu-preempt-priority'; Marker = 'QEMU-PREEMPT-PRIORITY RESULT: PASS' },
    @{ Name = 'qemu-preempt-mutex'; Marker = 'QEMU-PREEMPT-MUTEX RESULT: PASS' },
    @{ Name = 'qemu-preempt-queue'; Marker = 'QEMU-PREEMPT-QUEUE RESULT: PASS' },
    @{ Name = 'qemu-preempt-isr-sleep'; Marker = 'QEMU-PREEMPT-ISR-SLEEP RESULT: PASS' }
)

# Runs the MPS2 firmware under QEMU and captures combined stdout/stderr plus
# the process exit code. `-icount shift=0,sleep=off` makes virtual time
# deterministic, and `-semihosting-config` is required for the SYS_EXIT call
# that terminates the firmware and propagates its exit status.
function Invoke-QemuImage {
    param(
        [Parameter(Mandatory = $true)][string]$Elf,
        [Parameter(Mandatory = $true)][int]$Timeout
    )

    $stdoutFile = [System.IO.Path]::GetTempFileName()
    $stderrFile = [System.IO.Path]::GetTempFileName()
    try {
        $arguments = @(
            '-machine', 'mps2-an386',
            '-cpu', 'cortex-m4',
            '-display', 'none',
            '-serial', 'stdio',
            '-monitor', 'none',
            '-semihosting-config', 'enable=on,target=native',
            '-icount', 'shift=0,sleep=off',
            '-kernel', ('"' + $Elf + '"')
        )
        $process = Start-Process -FilePath $qemuPath -ArgumentList $arguments -PassThru -NoNewWindow `
            -RedirectStandardOutput $stdoutFile -RedirectStandardError $stderrFile
        $null = $process.Handle
        if (-not $process.WaitForExit($Timeout * 1000)) {
            try { $process.Kill() } catch { }
            throw "QEMU timed out after $Timeout s while running $Elf"
        }
        $process.Refresh()

        $stdoutText = ''
        $stderrText = ''
        if (Test-Path -LiteralPath $stdoutFile) {
            $raw = Get-Content -Raw -LiteralPath $stdoutFile -ErrorAction SilentlyContinue
            if ($null -ne $raw) { $stdoutText = [string]$raw }
        }
        if (Test-Path -LiteralPath $stderrFile) {
            $raw = Get-Content -Raw -LiteralPath $stderrFile -ErrorAction SilentlyContinue
            if ($null -ne $raw) { $stderrText = [string]$raw }
        }

        return [pscustomobject]@{
            ExitCode = [int]$process.ExitCode
            Output   = ($stdoutText + $stderrText)
        }
    }
    finally {
        Remove-Item -LiteralPath $stdoutFile, $stderrFile -Force -ErrorAction SilentlyContinue
    }
}

function Test-PassOutput {
    param([string]$Text, [string]$Marker)
    return ($Text -match 'NANO-RX OPERATING SYSTEM') -and
           ($Text -match 'Tests Failed\s*:\s*0') -and
           ($Text -match 'System Status: READY') -and
           ($Text -match $Marker)
}

$logLines = New-Object System.Collections.Generic.List[string]
$failed = $false
$logLines.Add("NANO-RX QEMU results")
$logLines.Add("")

foreach ($image in $images) {
    $name = $image.Name
    $marker = $image.Marker
    $elf = Join-Path $FirmwareDir "$name.elf"
    $exitCode = -1
    $status = 'FAIL'
    $output = ''

    try {
        if (-not (Test-Path -LiteralPath $elf)) {
            throw "Missing firmware image: $elf. Run tools\build.ps1 first (or omit -SkipBuild)."
        }
        $result = Invoke-QemuImage -Elf $elf -Timeout $TimeoutSeconds
        $exitCode = $result.ExitCode
        $output = $result.Output
        if (($exitCode -eq 0) -and (Test-PassOutput -Text $output -Marker $marker)) {
            $status = 'PASS'
        } else {
            $failed = $true
        }
    }
    catch {
        $output = "ERROR: $($_.Exception.Message)"
        $failed = $true
    }

    Write-Host "----- $name output (exit code $exitCode, $status) -----"
    Write-Host $output.TrimEnd()
    Write-Host "----- end $name output -----"

    $logLines.Add("===== $name =====")
    $logLines.Add("exit code: $exitCode")
    $logLines.Add("status: $status")
    $logLines.Add($output.TrimEnd())
    $logLines.Add("")
}

$logPath = Join-Path $repoRoot 'target\qemu-results.log'
$logDir = Split-Path -Parent $logPath
if (-not (Test-Path -LiteralPath $logDir)) {
    New-Item -ItemType Directory -Force -Path $logDir | Out-Null
}
$logLines.Add("overall: $(if ($failed) { 'FAIL' } else { 'PASS' })")
Set-Content -LiteralPath $logPath -Value ($logLines -join "`n") -Encoding UTF8
Write-Host "Saved QEMU results to $logPath"

if ($failed) {
    throw "one or more QEMU images failed; see $logPath"
}
Write-Host "PASS all QEMU images: booted, self-tests READY, scenario PASS, exit 0"
