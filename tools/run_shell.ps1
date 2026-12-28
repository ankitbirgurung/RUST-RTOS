[CmdletBinding()]
param(
    # QEMU system emulator executable (default: qemu-system-arm on PATH).
    [string]$Qemu = 'qemu-system-arm',

    # Optional explicit firmware directory; defaults to target\firmware.
    [string]$FirmwareDir = '',

    # Use the ELF already in FirmwareDir instead of running tools\build.ps1.
    [switch]$SkipBuild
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

$elf = Join-Path $FirmwareDir 'nano-rx.elf'
if (-not (Test-Path -LiteralPath $elf)) {
    throw "Missing firmware image: $elf. Run tools\build.ps1 first (or omit -SkipBuild)."
}

Write-Host "Starting NANO-RX v1.1.0 on QEMU MPS2 AN386"
Write-Host "Image   : $elf"
Write-Host "Commands: help, version, uptime, tasks, errors, demo start|stop|status, reboot, shutdown"
Write-Host "Quit    : type shutdown (or press Ctrl-A, then X)"
Write-Host ""

# `mon:stdio` multiplexes the monitor with the serial console so Ctrl-A X
# terminates QEMU; QEMU's stdio backend translates the console Enter key.
$arguments = @(
    '-machine', 'mps2-an386',
    '-cpu', 'cortex-m4',
    '-display', 'none',
    '-serial', 'mon:stdio',
    '-semihosting-config', 'enable=on,target=native',
    '-kernel', $elf
)

& $qemuPath @arguments
exit $LASTEXITCODE
