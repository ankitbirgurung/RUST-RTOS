[CmdletBinding()]
param(
    # QEMU system emulator executable (default: qemu-system-arm on PATH).
    [string]$Qemu = 'qemu-system-arm',

    # Optional explicit firmware directory; defaults to target\firmware.
    [string]$FirmwareDir = '',

    # Use the ELF already in FirmwareDir instead of running tools\build.ps1.
    [Alias('NoBuild')]
    [switch]$SkipBuild,

    # Where to save the captured black-box dump for replay.
    [string]$DumpPath = '',

    [int]$TimeoutSeconds = 30
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'common.ps1')
$repoRoot = Get-RepoRoot

$firmwareDirExplicit = $PSBoundParameters.ContainsKey('FirmwareDir')
if ([string]::IsNullOrWhiteSpace($FirmwareDir)) {
    $FirmwareDir = Join-Path $repoRoot 'target\firmware'
} elseif (-not [System.IO.Path]::IsPathRooted($FirmwareDir)) {
    $FirmwareDir = [System.IO.Path]::GetFullPath((Join-Path (Get-Location).Path $FirmwareDir))
}

if ([string]::IsNullOrWhiteSpace($DumpPath)) {
    $DumpPath = Join-Path $repoRoot 'target\blackbox-demo.txt'
} elseif (-not [System.IO.Path]::IsPathRooted($DumpPath)) {
    $DumpPath = [System.IO.Path]::GetFullPath((Join-Path (Get-Location).Path $DumpPath))
}

$shouldBuild = -not $SkipBuild -and -not $firmwareDirExplicit
if ($shouldBuild) {
    $buildScript = Join-Path $PSScriptRoot 'build.ps1'
    $previousErrorAction = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $buildOutput = @()
    $buildExitCode = 1
    try {
        $buildOutput = @(& powershell -NoProfile -ExecutionPolicy Bypass -File $buildScript 2>&1)
        $buildExitCode = $LASTEXITCODE
    }
    finally {
        $ErrorActionPreference = $previousErrorAction
    }
    if ($buildExitCode -ne 0) {
        foreach ($line in $buildOutput) {
            Write-Host ([string]$line)
        }
        throw "firmware build failed with exit code $buildExitCode"
    }
}

$qemuPath = ''
if ([System.IO.File]::Exists($Qemu)) {
    $qemuPath = [System.IO.Path]::GetFullPath($Qemu)
} else {
    $qemuCommand = Get-Command $Qemu -ErrorAction SilentlyContinue
    if ($null -eq $qemuCommand) {
        throw "QEMU executable '$Qemu' was not found on PATH. Install QEMU (for example 'winget install SoftwareFreedomConservancy.QEMU') or pass -Qemu <path to qemu-system-arm.exe>."
    }
    $qemuPath = $qemuCommand.Source
}

$elf = Join-Path $FirmwareDir 'nano-rx.elf'
if (-not (Test-Path -LiteralPath $elf)) {
    throw "Missing firmware image: $elf. Run tools\build.ps1, or pass -FirmwareDir with nano-rx.elf and -SkipBuild."
}

function Update-DemoOutput {
    param([hashtable]$State)

    if (-not $State.OutEof -and $null -eq $State.OutTask) {
        $State.OutTask = $State.OutStream.ReadAsync($State.OutBuffer, 0, $State.OutBuffer.Length)
    }
    while ($null -ne $State.OutTask -and $State.OutTask.IsCompleted) {
        $count = 0
        try { $count = $State.OutTask.GetAwaiter().GetResult() } catch { $count = 0 }
        $State.OutTask = $null
        if ($count -gt 0) {
            [void]$State.Output.Append([System.Text.Encoding]::ASCII.GetString($State.OutBuffer, 0, $count))
            if (-not $State.OutEof) {
                $State.OutTask = $State.OutStream.ReadAsync($State.OutBuffer, 0, $State.OutBuffer.Length)
            }
        } else {
            $State.OutEof = $true
        }
    }

    if (-not $State.ErrEof -and $null -eq $State.ErrTask) {
        $State.ErrTask = $State.ErrStream.ReadAsync($State.ErrBuffer, 0, $State.ErrBuffer.Length)
    }
    while ($null -ne $State.ErrTask -and $State.ErrTask.IsCompleted) {
        $count = 0
        try { $count = $State.ErrTask.GetAwaiter().GetResult() } catch { $count = 0 }
        $State.ErrTask = $null
        if ($count -gt 0) {
            [void]$State.Output.Append([System.Text.Encoding]::ASCII.GetString($State.ErrBuffer, 0, $count))
            if (-not $State.ErrEof) {
                $State.ErrTask = $State.ErrStream.ReadAsync($State.ErrBuffer, 0, $State.ErrBuffer.Length)
            }
        } else {
            $State.ErrEof = $true
        }
    }
}

function Get-DemoOutputSlice {
    param([hashtable]$State, [int]$From = 0)
    $text = $State.Output.ToString()
    if ($From -le 0) { return $text }
    if ($From -ge $text.Length) { return '' }
    return $text.Substring($From)
}

function Wait-DemoText {
    param(
        [hashtable]$State,
        [string]$Pattern,
        [int]$TimeoutMs,
        [int]$From = 0
    )
    $deadline = [DateTime]::UtcNow.AddMilliseconds([Math]::Max(0, $TimeoutMs))
    while ($true) {
        Update-DemoOutput -State $State
        if ((Get-DemoOutputSlice -State $State -From $From) -match $Pattern) {
            return $true
        }
        if ($State.Process.HasExited) {
            Update-DemoOutput -State $State
            return ((Get-DemoOutputSlice -State $State -From $From) -match $Pattern)
        }
        if ([DateTime]::UtcNow -ge $deadline) {
            return $false
        }
        Start-Sleep -Milliseconds 25
    }
}

function Send-DemoText {
    param([hashtable]$State, [string]$Text, [int]$ByteDelayMs = 2)
    foreach ($character in $Text.ToCharArray()) {
        $State.Process.StandardInput.Write($character)
        $State.Process.StandardInput.Flush()
        Start-Sleep -Milliseconds $ByteDelayMs
    }
}

$psi = New-Object System.Diagnostics.ProcessStartInfo
$psi.FileName = $qemuPath
$psi.Arguments = @(
    '-machine', 'mps2-an386',
    '-cpu', 'cortex-m4',
    '-display', 'none',
    '-serial', 'stdio',
    '-monitor', 'none',
    '-semihosting-config', 'enable=on,target=native',
    '-icount', 'shift=0,sleep=off',
    '-kernel', ('"' + $elf + '"')
) -join ' '
$psi.UseShellExecute = $false
$psi.RedirectStandardInput = $true
$psi.RedirectStandardOutput = $true
$psi.RedirectStandardError = $true
$psi.CreateNoWindow = $true
$psi.StandardOutputEncoding = [System.Text.Encoding]::ASCII
$psi.StandardErrorEncoding = [System.Text.Encoding]::ASCII

$process = New-Object System.Diagnostics.Process
$process.StartInfo = $psi
if (-not $process.Start()) {
    throw "failed to start QEMU for $elf"
}

$state = @{
    Process   = $process
    Output    = New-Object System.Text.StringBuilder
    OutStream = $process.StandardOutput.BaseStream
    ErrStream = $process.StandardError.BaseStream
    OutBuffer = New-Object byte[] 4096
    ErrBuffer = New-Object byte[] 4096
    OutTask   = $null
    ErrTask   = $null
    OutEof    = $false
    ErrEof    = $false
}

$demoText = ''
$failure = ''
$overallDeadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
$remaining = {
    param([int]$CapMs)
    $left = [int]([Math]::Max(0, ($overallDeadline - [DateTime]::UtcNow).TotalMilliseconds))
    return [Math]::Min($left, $CapMs)
}

try {
    if (-not (Wait-DemoText -State $state -Pattern 'nano-rx> ' -TimeoutMs (& $remaining 15000))) {
        $failure = 'product image did not reach the shell prompt before timeout'
    } else {
        $from = $state.Output.Length
        Send-DemoText -State $state -Text "blackbox demo`n"
        if (-not (Wait-DemoText -State $state -Pattern 'BLACKBOX DEMO DUMP END' -TimeoutMs (& $remaining 15000) -From $from)) {
            $failure = 'blackbox demo did not crash, reboot, and dump before timeout'
        } elseif (-not (Wait-DemoText -State $state -Pattern 'nano-rx> ' -TimeoutMs (& $remaining 5000) -From $from)) {
            $failure = 'shell prompt missing after blackbox demo dump'
        } else {
            $demoText = Get-DemoOutputSlice -State $state -From $from
            $checks = @(
                @{ Name = 'demo request'; Pattern = 'Blackbox demo:\s+injecting sensor failure' },
                @{ Name = 'demo crash'; Pattern = 'blackbox demo crash after sensor failure' },
                @{ Name = 'reboot banner'; Pattern = 'NANO-RX 1\.2\.0 \(2026\)' },
                @{ Name = 'demo dump'; Pattern = '(?s)BLACKBOX DEMO DUMP BEGIN.*BLACKBOX v2.*freeze_reason=SensorFailure.*BLACKBOX END.*BLACKBOX DEMO DUMP END' }
            )
            foreach ($check in $checks) {
                if ($demoText -notmatch $check.Pattern) {
                    $failure = "blackbox demo output missing $($check.Name)"
                    break
                }
            }
        }

        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-DemoText -State $state -Text "shutdown`n"
            if (-not $process.WaitForExit(5000)) {
                $failure = 'shutdown did not exit QEMU within 5 s'
            } else {
                Update-DemoOutput -State $state
                if ([int]$process.ExitCode -ne 0) {
                    $failure = "shutdown exited with code $($process.ExitCode)"
                }
            }
        }
    }
}
finally {
    try {
        if (-not $process.HasExited) {
            $process.Kill()
        }
    } catch { }
    try { [void]$process.WaitForExit(2000) } catch { }
    $drainDeadline = [DateTime]::UtcNow.AddSeconds(1)
    while ((-not $state.OutEof -or -not $state.ErrEof) -and [DateTime]::UtcNow -lt $drainDeadline) {
        Update-DemoOutput -State $state
        Start-Sleep -Milliseconds 25
    }
    Update-DemoOutput -State $state
}

$fullOutput = $state.Output.ToString()
$process.Dispose()

if (-not [string]::IsNullOrEmpty($failure)) {
    Write-Host $fullOutput.TrimEnd()
    throw "blackbox demo failed: $failure"
}

$match = [regex]::Match($demoText, '(?s)BLACKBOX DEMO DUMP BEGIN\r?\n(.*?)\r?\nBLACKBOX DEMO DUMP END')
if (-not $match.Success) {
    throw 'blackbox demo output did not contain a complete dump block'
}
$dumpText = $match.Groups[1].Value -replace "`r`n", "`n"
if (-not $dumpText.StartsWith('BLACKBOX v2')) {
    throw 'captured dump does not start with BLACKBOX v2'
}
if ($dumpText -notmatch 'freeze_reason=SensorFailure') {
    throw 'captured dump does not record freeze_reason=SensorFailure'
}
$recordLines = @([regex]::Matches($dumpText, '(?m)^record .*$') | ForEach-Object { $_.Value })
if ($recordLines.Count -lt 3) {
    throw "captured dump has too few records ($($recordLines.Count))"
}
$outputs = New-Object System.Collections.Generic.List[string]
foreach ($recordLine in $recordLines) {
    $outputMatch = [regex]::Match($recordLine, 'out=(-?\d+),(-?\d+)')
    if (-not $outputMatch.Success) {
        throw "captured dump has a record without motor outputs: $recordLine"
    }
    if ($outputMatch.Groups[1].Value -ne '0' -or $outputMatch.Groups[2].Value -ne '0') {
        $outputs.Add($outputMatch.Groups[1].Value + ',' + $outputMatch.Groups[2].Value)
    }
}
$distinctOutputs = @($outputs | Select-Object -Unique)
if ($distinctOutputs.Count -lt 2) {
    throw 'captured dump does not show changing nonzero motor outputs before failure'
}
if ($recordLines[-1] -notmatch 'out=0,0 safe=Fault') {
    throw 'captured dump final record is not a zero-output fault step'
}

$dumpDir = Split-Path -Parent $DumpPath
if (-not [string]::IsNullOrWhiteSpace($dumpDir) -and -not (Test-Path -LiteralPath $dumpDir)) {
    New-Item -ItemType Directory -Force -Path $dumpDir | Out-Null
}
[System.IO.File]::WriteAllText($DumpPath, $dumpText.TrimEnd() + "`n", (New-Object System.Text.UTF8Encoding($false)))

$cargoArgs = @('run', '--locked', '--quiet', '-p', 'nano-replay', '--', $DumpPath)
Push-Location $repoRoot
try {
    $previousErrorAction = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    $replayOutput = @()
    $replayExitCode = 1
    try {
        $replayOutput = @(& cargo @cargoArgs 2>&1)
        $replayExitCode = $LASTEXITCODE
    }
    finally {
        $ErrorActionPreference = $previousErrorAction
    }
}
finally {
    Pop-Location
}

$replayText = ($replayOutput | ForEach-Object { [string]$_ }) -join "`n"
Write-Host $replayText.TrimEnd()
if ($replayExitCode -ne 0) {
    throw "nano-replay exited with code $replayExitCode for $DumpPath"
}
$replayMatch = [regex]::Match($replayText, 'replay:\s+records=(\d+)\s+matched=(\d+)\s+outputs_match=true')
if (-not $replayMatch.Success) {
    throw "nano-replay did not report matching outputs for $DumpPath"
}
$replayedRecords = [int]$replayMatch.Groups[1].Value
$matchedRecords = [int]$replayMatch.Groups[2].Value
if ($replayedRecords -le 0 -or $matchedRecords -ne $replayedRecords) {
    throw "nano-replay matched $matchedRecords of $replayedRecords records for $DumpPath"
}

Write-Host "Dump saved to: $DumpPath"
Write-Host 'BLACKBOX DEMO: PASS (sensor failure -> crash -> reboot -> dump -> replay)'
