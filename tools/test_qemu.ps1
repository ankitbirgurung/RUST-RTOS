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

$elf = Join-Path $FirmwareDir 'qemu-m3.elf'
if (-not (Test-Path -LiteralPath $elf)) {
    throw "Missing firmware image: $elf. Run tools\build.ps1 first (or omit -SkipBuild)."
}

function Assert-Check {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) { throw "FAIL: $Message" }
}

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
    param([string]$Text)
    return ($Text -match 'NANO-RX OPERATING SYSTEM') -and
           ($Text -match 'Tests Failed\s*:\s*0') -and
           ($Text -match 'System Status: READY') -and
           ($Text -match 'QEMU-M3 RESULT: PASS')
}

$result = Invoke-QemuImage -Elf $elf -Timeout $TimeoutSeconds
Write-Host "----- qemu-m3 output (exit code $($result.ExitCode)) -----"
Write-Host $result.Output.TrimEnd()
Write-Host "----- end qemu-m3 output -----"

Assert-Check ($result.ExitCode -eq 0) ("qemu-m3 exited with {0}, expected 0" -f $result.ExitCode)
Assert-Check (Test-PassOutput $result.Output) "qemu-m3 output does not satisfy the pass predicate"
Write-Host "PASS qemu-m3: booted, self-tests READY, scenario PASS, exit 0"
