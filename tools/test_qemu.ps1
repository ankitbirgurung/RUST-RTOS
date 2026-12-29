[CmdletBinding()]
param(
    # QEMU system emulator executable (default: qemu-system-arm on PATH).
    [string]$Qemu = 'qemu-system-arm',

    # Optional explicit firmware directory; defaults to target\firmware.
    # Passing -FirmwareDir also uses the ELF files already present there
    # without building, so a copied directory of ELF files can be tested
    # directly. Pass -SkipBuild explicitly to use target\firmware as-is.
    [string]$FirmwareDir = '',

    # Use the ELF already in FirmwareDir instead of running tools\build.ps1.
    [Alias('NoBuild')]
    [switch]$SkipBuild,

    # Optional path for the single combined results log; defaults to
    # target\qemu-results.log.
    [string]$LogPath = '',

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

if ([string]::IsNullOrWhiteSpace($LogPath)) {
    $LogPath = Join-Path $repoRoot 'target\qemu-results.log'
} elseif (-not [System.IO.Path]::IsPathRooted($LogPath)) {
    $LogPath = [System.IO.Path]::GetFullPath((Join-Path (Get-Location).Path $LogPath))
}

$logLines = New-Object System.Collections.Generic.List[string]
function Save-QemuLog {
    $logDir = Split-Path -Parent $LogPath
    if (-not [string]::IsNullOrWhiteSpace($logDir) -and -not (Test-Path -LiteralPath $logDir)) {
        New-Item -ItemType Directory -Force -Path $logDir | Out-Null
    }
    Set-Content -LiteralPath $LogPath -Value ($logLines -join "`n") -Encoding UTF8
}

function Add-QemuLogLine {
    param([AllowEmptyString()][string]$Line = '')
    $logLines.Add($Line)
    Write-Host $Line
}

$logLines.Add("NANO-RX QEMU results")
$logLines.Add("firmware dir: $FirmwareDir")
$logLines.Add("skip build: $([bool]($SkipBuild -or $firmwareDirExplicit))")
$logLines.Add("")

$qemuCommand = Get-Command $Qemu -ErrorAction SilentlyContinue
if ($null -eq $qemuCommand) {
    $message = "QEMU executable '$Qemu' was not found on PATH. Install QEMU (for example 'winget install SoftwareFreedomConservancy.QEMU') or pass -Qemu <path to qemu-system-arm.exe>."
    Add-QemuLogLine "ERROR: $message"
    $logLines.Add("overall: NOT RUN (QEMU executable not found)")
    Save-QemuLog
    throw $message
}
$qemuPath = $qemuCommand.Source
$logLines.Insert(3, "qemu: $qemuPath")

# Passing an explicit FirmwareDir is the copied-ELF path: use those files as-is
# unless the caller only asked for -SkipBuild. The default directory builds all
# images unless -SkipBuild is set.
$shouldBuild = -not $SkipBuild -and -not $firmwareDirExplicit
if ($shouldBuild) {
    $buildScript = Join-Path $PSScriptRoot 'build.ps1'
    # Windows PowerShell 5.1 turns redirected native stderr (Cargo progress)
    # into a terminating error when ErrorActionPreference is Stop, so relax it
    # only around the child process and check its exit code explicitly.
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
    foreach ($line in $buildOutput) {
        Add-QemuLogLine ([string]$line)
    }
    if ($buildExitCode -ne 0) {
        Add-QemuLogLine "ERROR: firmware build failed with exit code $buildExitCode"
        $logLines.Add("overall: FAIL")
        Save-QemuLog
        throw "firmware build failed with exit code $buildExitCode"
    }
    $logLines.Add("")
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
    @{ Name = 'qemu-preempt-isr-sleep'; Marker = 'QEMU-PREEMPT-ISR-SLEEP RESULT: PASS' },
    @{ Name = 'qemu-capi'; Marker = 'QEMU-CAPI RESULT: PASS' },
    @{ Name = 'qemu-irq-priority'; Marker = 'QEMU-IRQ-PRIORITY RESULT: PASS' },
    @{ Name = 'qemu-async-exec'; Marker = 'QEMU-ASYNC-EXEC RESULT: PASS' },
    @{ Name = 'qemu-events-timeouts'; Marker = 'QEMU-EVENTS-TIMEOUTS RESULT: PASS' },
    @{ Name = 'qemu-timers-exit'; Marker = 'QEMU-TIMERS-EXIT RESULT: PASS' },
    @{ Name = 'qemu-mpu-guard'; Marker = 'QEMU-MPU-GUARD RESULT: PASS' },
    @{ Name = 'qemu-mpu-recursion'; Marker = 'QEMU-MPU-RECURSION RESULT: PASS' },
    @{ Name = 'qemu-mpu-local-arrays'; Marker = 'QEMU-MPU-LOCAL-ARRAYS RESULT: PASS' },
    @{ Name = 'qemu-watchdog'; Marker = 'QEMU-WATCHDOG RESULT: PASS' },
    @{ Name = 'robot_motor'; Marker = 'ROBOT-MOTOR RESULT: PASS' },
    @{ Name = 'qemu-safe-state'; Marker = 'QEMU-SAFE-STATE RESULT: PASS' },
    @{ Name = 'qemu-robot'; Marker = 'QEMU-ROBOT RESULT: PASS' },
    @{ Name = 'qemu-blackbox'; Marker = 'QEMU-BLACKBOX RESULT: PASS' }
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

# The interactive shell image never exits on its own, so it is driven through
# stdin and stdout pipes. Output is read asynchronously to avoid pipe stalls
# while commands are sent one byte at a time.
function Update-QemuShellOutput {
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

function Get-QemuShellOutputSlice {
    param(
        [hashtable]$State,
        [int]$From = 0
    )
    $text = $State.Output.ToString()
    if ($From -le 0) { return $text }
    if ($From -ge $text.Length) { return '' }
    return $text.Substring($From)
}

function Wait-QemuShellText {
    param(
        [hashtable]$State,
        [string]$Pattern,
        [int]$TimeoutMs,
        [int]$From = 0
    )
    $deadline = [DateTime]::UtcNow.AddMilliseconds([Math]::Max(0, $TimeoutMs))
    while ($true) {
        Update-QemuShellOutput -State $State
        if ((Get-QemuShellOutputSlice -State $State -From $From) -match $Pattern) {
            return $true
        }
        if ($State.Process.HasExited) {
            Update-QemuShellOutput -State $State
            return ((Get-QemuShellOutputSlice -State $State -From $From) -match $Pattern)
        }
        if ([DateTime]::UtcNow -ge $deadline) {
            return $false
        }
        Start-Sleep -Milliseconds 25
    }
}

function Send-QemuShellText {
    param(
        [hashtable]$State,
        [string]$Text,
        [int]$ByteDelayMs = 2
    )
    # Pacing bytes keeps QEMU's Windows stdio backend from dropping input while
    # the UART receive buffer is still full.
    foreach ($character in $Text.ToCharArray()) {
        $State.Process.StandardInput.Write($character)
        $State.Process.StandardInput.Flush()
        Start-Sleep -Milliseconds $ByteDelayMs
    }
}

function Invoke-NanoReplayCheck {
    param(
        [Parameter(Mandatory = $true)][string]$DumpPath,
        [Parameter(Mandatory = $true)][string]$Label,
        [int]$ExpectedRecords = 0
    )

    if (-not (Test-Path -LiteralPath $DumpPath)) {
        return [pscustomobject]@{
            Passed  = $false
            Failure = "${Label}: dump file not found: $DumpPath"
            Output  = ''
        }
    }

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

    $text = ($replayOutput | ForEach-Object { [string]$_ }) -join "`n"
    $failure = ''
    if ($replayExitCode -ne 0) {
        $failure = "${Label}: nano-replay exited with code $replayExitCode for $DumpPath"
    } else {
        $match = [regex]::Match($text, 'replay:\s+records=(\d+)\s+matched=(\d+)\s+outputs_match=true')
        if (-not $match.Success) {
            $failure = "${Label}: nano-replay did not report outputs_match=true for $DumpPath"
        } else {
            $records = [int]$match.Groups[1].Value
            $matched = [int]$match.Groups[2].Value
            if ($records -le 0) {
                $failure = "${Label}: nano-replay replayed no records"
            } elseif ($matched -ne $records) {
                $failure = "${Label}: nano-replay matched $matched of $records records"
            } elseif ($ExpectedRecords -gt 0 -and $records -ne $ExpectedRecords) {
                $failure = "${Label}: nano-replay replayed $records records, expected $ExpectedRecords"
            }
        }
    }

    return [pscustomobject]@{
        Passed  = [string]::IsNullOrEmpty($failure)
        Failure = $failure
        Output  = $text
    }
}

function Get-CpuAccountingFailure {
    param(
        [Parameter(Mandatory = $true)][string]$TasksText,
        [Parameter(Mandatory = $true)][string]$UptimeText
    )

    $cpuPattern = 'cpu=(\d+)\s+ticks\s+\((\d+(?:\.\d+)?)%\)'
    $cpuMatches = [regex]::Matches($TasksText, $cpuPattern)
    if ($cpuMatches.Count -ne 7) {
        return "tasks output did not report seven CPU entries (got $($cpuMatches.Count))"
    }
    $totalCpuTicks = [long]0
    foreach ($match in $cpuMatches) {
        $ticks = [long]::Parse($match.Groups[1].Value, [System.Globalization.CultureInfo]::InvariantCulture)
        $percent = [double]::Parse($match.Groups[2].Value, [System.Globalization.CultureInfo]::InvariantCulture)
        if ($percent -gt 100.0) {
            return "tasks reported CPU percentage $($match.Groups[2].Value)% above 100%"
        }
        $totalCpuTicks += $ticks
    }

    $uptimeMatch = [regex]::Match($UptimeText, 'Uptime:\s+(\d+)\s+ticks\s+\((\d+)\s+ms\)')
    if (-not $uptimeMatch.Success) {
        return 'uptime reply missing or malformed after tasks'
    }
    $uptimeTicks = [long]::Parse($uptimeMatch.Groups[1].Value, [System.Globalization.CultureInfo]::InvariantCulture)
    if ($totalCpuTicks -gt $uptimeTicks) {
        return "task plus idle CPU ticks ($totalCpuTicks) exceed uptime ($uptimeTicks ticks)"
    }
    return ''
}

function Invoke-QemuShellTest {
    param(
        [Parameter(Mandatory = $true)][string]$Elf,
        [Parameter(Mandatory = $true)][int]$Timeout
    )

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
        '-kernel', ('"' + $Elf + '"')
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
        throw "failed to start QEMU for $Elf"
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

    $passed = $false
    $failure = ''
    $longRunDump = ''
    $overallDeadline = [DateTime]::UtcNow.AddSeconds($Timeout)
    $remaining = {
        param([int]$CapMs)
        $left = [int]([Math]::Max(0, ($overallDeadline - [DateTime]::UtcNow).TotalMilliseconds))
        return [Math]::Min($left, $CapMs)
    }

    try {
        if (-not (Wait-QemuShellText -State $state -Pattern 'NANO-RX READY' -TimeoutMs (& $remaining 15000))) {
            $failure = 'product image did not print NANO-RX READY before timeout'
        } elseif (-not (Wait-QemuShellText -State $state -Pattern 'nano-rx> ' -TimeoutMs (& $remaining 5000))) {
            $failure = 'shell prompt missing'
        } else {
            $bootText = $state.Output.ToString()
            if ($bootText -notmatch 'NANO-RX 1\.2\.0 \(2026\)') {
                $failure = 'product boot identification missing'
            } elseif ($bootText -notmatch 'Boot self-tests:\s+12 passed, 0 failed') {
                $failure = 'boot self-test summary did not report 12 passed, 0 failed'
            } elseif ($bootText -match '\[PASS\]') {
                $failure = 'product boot output is not short (contains per-test lines)'
            } elseif ([string]::IsNullOrEmpty($failure)) {
                # The all-features build must remain alive at its prompt instead
                # of crash-looping after boot.
                Start-Sleep -Milliseconds 500
                Update-QemuShellOutput -State $state
                $promptText = $state.Output.ToString()
                $bootBanners = [regex]::Matches($promptText, 'NANO-RX 1\.2\.0 \(2026\)').Count
                if ($state.Process.HasExited) {
                    $failure = 'all-features product image exited instead of staying at its prompt'
                } elseif ($bootBanners -ne 1) {
                    $failure = 'all-features product image rebooted instead of staying at its prompt'
                } elseif ($promptText -match '\[PANIC\]|\[FAULT\]|STACK OVERFLOW|Stack overflow') {
                    $failure = 'all-features product image reported a fault instead of staying at its prompt'
                }
            }
        }

        $tasksPattern = '(?s)Tasks:\s+6.*id=0\s+state=Running\s+priority=3\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*id=1\s+state=\w+\s+priority=2\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*id=2\s+state=\w+\s+priority=1\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*id=3\s+state=\w+\s+priority=2\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*id=4\s+state=\w+\s+priority=2\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*id=5\s+state=\w+\s+priority=1\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*idle\s+state=Idle\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\)'

        # Run tasks immediately after boot, then read uptime after tasks, and
        # verify CPU percentages and tick totals are internally consistent.
        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "tasks`n"
            if (-not (Wait-QemuShellText -State $state -Pattern $tasksPattern -TimeoutMs (& $remaining 5000) -From $from)) {
                $failure = 'missing tasks reply right after boot'
            } else {
                $tasksText = Get-QemuShellOutputSlice -State $state -From $from
                $uptimeFrom = $state.Output.Length
                Send-QemuShellText -State $state -Text "uptime`n"
                if (-not (Wait-QemuShellText -State $state -Pattern 'Uptime:\s+\d+\s+ticks\s+\(\d+\s+ms\)' -TimeoutMs (& $remaining 5000) -From $uptimeFrom)) {
                    $failure = 'missing uptime reply after boot tasks'
                } else {
                    $uptimeText = Get-QemuShellOutputSlice -State $state -From $uptimeFrom
                    $accountingFailure = Get-CpuAccountingFailure -TasksText $tasksText -UptimeText $uptimeText
                    if (-not [string]::IsNullOrEmpty($accountingFailure)) {
                        $failure = "boot CPU accounting check failed: $accountingFailure"
                    }
                }
            }
        }

        $commandChecks = @(
            @{
                Name = 'help via backspace edit'
                Input = ('helx' + [char]8 + 'p' + "`n")
                Pattern = '(?s)Commands:.*help\s+- show this command list.*version\s+- show product.*demo\s+- demo start\|stop\|status.*events\s+- event.*timers\s+- timer.*watchdog\s+- show entries.*blackbox\s+- dump, clear, or demo the persistent robot black box.*reboot\s+- reset.*shutdown\s+- exit QEMU'
            },
            @{
                Name = 'version'
                Input = "version`n"
                Pattern = '(?s)NANO-RX 1\.2\.0.*Kernel\s*:\s*1\.2\.0.*Release\s*:\s*2026.*Build\s*:\s*1\.2\.0\+thumbv7em-none-eabihf\.release'
            },
            @{
                Name = 'errors'
                Input = "errors`n"
                Pattern = '(?s)Kernel errors:\s+count=0.*last error:\s+none.*last fault:\s+none.*UART RX:\s+dropped=0\s+overrun=0'
            },
            @{
                Name = 'blackbox dump'
                Input = "blackbox`n"
                Pattern = '(?s)BLACKBOX v2.*header .*capacity=64.*settings target_mm=500.*record index=0.*BLACKBOX END'
            },
            @{
                Name = 'blackbox clear'
                Input = "blackbox clear`n"
                Pattern = 'Blackbox cleared:\s+records=0\s+frozen=0'
            },
            @{
                Name = 'demo usage'
                Input = "demo`n"
                Pattern = 'usage:\s+demo start\|stop\|status'
            },
            @{
                Name = 'events'
                Input = "events`n"
                Pattern = 'Event:\s+bits=0x00000000\s+waiters=0'
            },
            @{
                Name = 'event set'
                Input = "event set 0x5`n"
                Pattern = 'Event set:\s+bits=0x00000005\s+woke=0'
            },
            @{
                Name = 'event wait satisfied'
                Input = "event wait 0x2 0`n"
                Pattern = 'Event wait:\s+satisfied bits=0x00000005'
            },
            @{
                Name = 'event clear'
                Input = "event clear 0x1`n"
                Pattern = 'Event clear:\s+bits=0x00000004'
            },
            @{
                Name = 'event wait timeout'
                Input = "event wait 0x8 2`n"
                Pattern = 'Event wait:\s+timeout after 2 ticks'
            },
            @{
                Name = 'event clear all'
                Input = "event clear 0xFFFFFFFF`n"
                Pattern = 'Event clear:\s+bits=0x00000000'
            },
            @{
                Name = 'timers empty'
                Input = "timers`n"
                Pattern = 'Timer:\s+calls=0'
            },
            @{
                Name = 'timer one-shot start'
                Input = "timer start 2`n"
                Pattern = 'Timer started:\s+id=0\s+ticks=2\s+mode=one-shot'
            },
            @{
                Name = 'timer one-shot fires'
                Input = "event wait 0x10 10`n"
                Pattern = 'Event wait:\s+timeout after 10 ticks'
            },
            @{
                Name = 'timers one-shot count'
                Input = "timers`n"
                Pattern = 'Timer:\s+calls=1'
            },
            @{
                Name = 'timer periodic start'
                Input = "timer start 2 periodic`n"
                Pattern = 'Timer started:\s+id=0\s+ticks=2\s+mode=periodic'
            },
            @{
                Name = 'timer periodic fires'
                Input = "event wait 0x10 10`n"
                Pattern = 'Event wait:\s+timeout after 10 ticks'
            },
            @{
                Name = 'timer stop'
                Input = "timer stop`n"
                Pattern = 'Timer stopped'
            },
            @{
                Name = 'timers periodic count'
                Input = "timers`n"
                Pattern = 'Timer:\s+calls=[2-9]\d*'
            },
            @{
                Name = 'watchdog register'
                Input = "watchdog register 5000`n"
                Pattern = 'Watchdog registered:\s+timeout=5000 ticks'
            },
            @{
                Name = 'watchdog status'
                Input = "watchdog`n"
                Pattern = '(?s)Watchdogs:\s+1.*id=\d+\s+timeout=5000'
            },
            @{
                Name = 'watchdog kick'
                Input = "watchdog kick`n"
                Pattern = 'Watchdog kicked'
            },
            @{
                Name = 'watchdog unregister'
                Input = "watchdog unregister`n"
                Pattern = 'Watchdog unregistered'
            },
            @{
                Name = 'watchdog status empty'
                Input = "watchdog`n"
                Pattern = 'Watchdogs:\s+0'
            },
            @{
                Name = 'unknown command'
                Input = "bogus`n"
                Pattern = 'unknown command:\s*bogus'
            },
            @{
                Name = 'overlong line'
                Input = ('x' * 80) + "`n"
                Pattern = 'error:\s+line too long'
            }
        )

        if ([string]::IsNullOrEmpty($failure)) {
            foreach ($check in $commandChecks) {
                $from = $state.Output.Length
                Send-QemuShellText -State $state -Text $check.Input
                if (-not (Wait-QemuShellText -State $state -Pattern $check.Pattern -TimeoutMs (& $remaining 5000) -From $from)) {
                    $failure = "missing reply for $($check.Name) (pattern: $($check.Pattern))"
                    break
                }
            }
        }

        # Start the producer/consumer demo and poll until both sides have made
        # progress. The demo never writes to UART, so the shell stays quiet.
        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "demo start`n"
            if (-not (Wait-QemuShellText -State $state -Pattern 'Demo started' -TimeoutMs (& $remaining 5000) -From $from)) {
                $failure = 'demo start was not acknowledged'
            }
        }

        if ([string]::IsNullOrEmpty($failure)) {
            $progressed = $false
            $progressDeadline = [DateTime]::UtcNow.AddSeconds(5)
            while (-not $progressed -and [DateTime]::UtcNow -lt $progressDeadline) {
                Start-Sleep -Milliseconds 200
                $from = $state.Output.Length
                Send-QemuShellText -State $state -Text "demo status`n"
                $pattern = '(?s)Demo:\s+running.*produced:\s+[1-9]\d*.*consumed:\s+[1-9]\d*.*checksum:\s+0x[0-9A-Fa-f]+'
                if (Wait-QemuShellText -State $state -Pattern $pattern -TimeoutMs (& $remaining 1000) -From $from) {
                    $progressed = $true
                }
            }
            if (-not $progressed) {
                $failure = 'demo did not make producer/consumer progress before timeout'
            }
        }

        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "demo stop`n"
            if (-not (Wait-QemuShellText -State $state -Pattern 'Demo stopped' -TimeoutMs (& $remaining 5000) -From $from)) {
                $failure = 'demo stop was not acknowledged'
            }
        }

        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "demo status`n"
            $pattern = '(?s)Demo:\s+stopped.*produced:\s+[1-9]\d*.*consumed:\s+[1-9]\d*'
            if (-not (Wait-QemuShellText -State $state -Pattern $pattern -TimeoutMs (& $remaining 5000) -From $from)) {
                $failure = 'demo status did not report stopped progress'
            }
        }

        # Long run: let the robot record several full ring wraps, then dump the
        # persistent black box so the outer harness can replay every record.
        $longRunTicks = 1000
        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "event wait 0x8 $longRunTicks`n"
            $waitPattern = 'Event wait:\s+timeout after {0} ticks' -f $longRunTicks
            if (-not (Wait-QemuShellText -State $state -Pattern $waitPattern -TimeoutMs (& $remaining 15000) -From $from)) {
                $failure = 'long-run wait did not complete before timeout'
            } else {
                $from = $state.Output.Length
                Send-QemuShellText -State $state -Text "blackbox`n"
                if (-not (Wait-QemuShellText -State $state -Pattern '(?s)BLACKBOX v2\r?\n.*?BLACKBOX END' -TimeoutMs (& $remaining 10000) -From $from)) {
                    $failure = 'long-run blackbox dump missing'
                } else {
                    $slice = Get-QemuShellOutputSlice -State $state -From $from
                    $dumpMatch = [regex]::Match($slice, '(?s)BLACKBOX v2\r?\n.*?BLACKBOX END')
                    if (-not $dumpMatch.Success) {
                        $failure = 'long-run blackbox dump block could not be extracted'
                    } else {
                        $longRunDump = $dumpMatch.Value -replace "`r`n", "`n"
                        if ($longRunDump -notmatch 'header .*count=64\b') {
                            $failure = 'long-run dump did not retain a full 64-record ring'
                        } elseif ($longRunDump -notmatch 'frozen=0 freeze_reason=None') {
                            $failure = 'long-run dump was unexpectedly frozen'
                        } elseif ($longRunDump -notmatch 'next_sequence=(6[5-9]|[7-9]\d|\d{3,})\b') {
                            $failure = 'long-run dump did not wrap the ring'
                        }
                    }
                }
            }
        }

        # Reboot must return to a fresh boot banner and a working prompt.
        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "reboot`n"
            $pattern = '(?s)Rebooting\.\.\..*NANO-RX 1\.2\.0 \(2026\).*Boot self-tests:\s+12 passed, 0 failed.*NANO-RX READY.*nano-rx> '
            if (-not (Wait-QemuShellText -State $state -Pattern $pattern -TimeoutMs (& $remaining 15000) -From $from)) {
                $failure = 'reboot did not return to a fresh banner and prompt'
            }
        }

        # Run tasks immediately after reboot, then read uptime after tasks, and
        # apply the same CPU-accounting consistency checks.
        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "tasks`n"
            if (-not (Wait-QemuShellText -State $state -Pattern $tasksPattern -TimeoutMs (& $remaining 5000) -From $from)) {
                $failure = 'missing tasks reply right after reboot'
            } else {
                $tasksText = Get-QemuShellOutputSlice -State $state -From $from
                $uptimeFrom = $state.Output.Length
                Send-QemuShellText -State $state -Text "uptime`n"
                if (-not (Wait-QemuShellText -State $state -Pattern 'Uptime:\s+\d+\s+ticks\s+\(\d+\s+ms\)' -TimeoutMs (& $remaining 5000) -From $uptimeFrom)) {
                    $failure = 'missing uptime reply after reboot tasks'
                } else {
                    $uptimeText = Get-QemuShellOutputSlice -State $state -From $uptimeFrom
                    $accountingFailure = Get-CpuAccountingFailure -TasksText $tasksText -UptimeText $uptimeText
                    if (-not [string]::IsNullOrEmpty($accountingFailure)) {
                        $failure = "reboot CPU accounting check failed: $accountingFailure"
                    }
                }
            }
        }

        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "version`n"
            if (-not (Wait-QemuShellText -State $state -Pattern '(?s)NANO-RX 1\.2\.0.*Release\s*:\s*2026' -TimeoutMs (& $remaining 5000) -From $from)) {
                $failure = 'prompt after reboot did not answer version'
            }
        }

        # A normal reset is a safe state, not a failure: the persistent
        # recorder must stay unfrozen and keep the long-run records.
        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "blackbox`n"
            $pattern = '(?s)BLACKBOX v2\r?\nheader .*frozen=0 freeze_reason=None.*BLACKBOX END'
            if (-not (Wait-QemuShellText -State $state -Pattern $pattern -TimeoutMs (& $remaining 5000) -From $from)) {
                $failure = 'blackbox was frozen or missing after a normal reboot'
            }
        }

        # Shutdown must terminate QEMU with exit code 0.
        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "shutdown`n"
            $shutdownExited = $process.WaitForExit(5000)
            Update-QemuShellOutput -State $state
            if (-not $shutdownExited) {
                $failure = 'shutdown did not exit QEMU within 5 s'
            } else {
                $shutdownText = Get-QemuShellOutputSlice -State $state -From $from
                if ($shutdownText -notmatch 'Shutting down\.\.\.') {
                    $failure = 'shutdown reply missing'
                } elseif ([int]$process.ExitCode -ne 0) {
                    $failure = "shutdown exited with code $($process.ExitCode)"
                }
            }
        }

        if ([string]::IsNullOrEmpty($failure)) {
            $passed = $true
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
            Update-QemuShellOutput -State $state
            Start-Sleep -Milliseconds 25
        }
        Update-QemuShellOutput -State $state
    }

    $output = $state.Output.ToString()
    $process.Dispose()
    return [pscustomobject]@{
        Passed      = $passed
        Failure     = $failure
        Output      = $output
        LongRunDump = $longRunDump
    }
}

function Build-QemuUsbShellImage {
    param([Parameter(Mandatory = $true)][string]$Destination)

    $targetTriple = 'thumbv7em-none-eabihf'
    Push-Location $repoRoot
    try {
        $previousErrorAction = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $buildOutput = @()
        $buildExitCode = 1
        try {
            $buildOutput = @(& cargo build --release --locked --target $targetTriple `
                -p qemu-m3 --no-default-features --features 'firmware,shell,usb-storage' `
                --bin nano-rx 2>&1)
            $buildExitCode = $LASTEXITCODE
        }
        finally {
            $ErrorActionPreference = $previousErrorAction
        }
    }
    finally {
        Pop-Location
    }
    foreach ($line in $buildOutput) {
        Add-QemuLogLine ([string]$line)
    }
    if ($buildExitCode -ne 0) {
        throw "cargo build failed for nano-rx shell+usb-storage variant with exit code $buildExitCode"
    }
    $builtElf = Join-Path $repoRoot "target\$targetTriple\release\nano-rx"
    if (-not (Test-Path -LiteralPath $builtElf)) {
        throw "Built nano-rx shell+usb-storage ELF not found: $builtElf"
    }
    $destinationDir = Split-Path -Parent $Destination
    if (-not [string]::IsNullOrWhiteSpace($destinationDir) -and -not (Test-Path -LiteralPath $destinationDir)) {
        New-Item -ItemType Directory -Force -Path $destinationDir | Out-Null
    }
    Copy-Item -Force -LiteralPath $builtElf -Destination $Destination
    return $Destination
}

function New-QemuUsbImage {
    param([Parameter(Mandatory = $true)][string]$Directory)

    if (-not (Test-Path -LiteralPath $Directory)) {
        New-Item -ItemType Directory -Force -Path $Directory | Out-Null
    }
    $imagePath = Join-Path $Directory 'nano-rx-usb.img'
    if (Test-Path -LiteralPath $imagePath) {
        Remove-Item -Force -LiteralPath $imagePath
    }
    Push-Location $repoRoot
    try {
        $previousErrorAction = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        $imageOutput = @()
        $imageExitCode = 1
        try {
            $imageOutput = @(& cargo run --locked --quiet -p usb-image -- $imagePath 1024 2>&1)
            $imageExitCode = $LASTEXITCODE
        }
        finally {
            $ErrorActionPreference = $previousErrorAction
        }
    }
    finally {
        Pop-Location
    }
    foreach ($line in $imageOutput) {
        Add-QemuLogLine ([string]$line)
    }
    if ($imageExitCode -ne 0) {
        throw "usb-image failed with exit code $imageExitCode"
    }
    if (-not (Test-Path -LiteralPath $imagePath)) {
        throw "usb-image did not create $imagePath"
    }
    return $imagePath
}

function Invoke-QemuUsbShellTest {
    param(
        [Parameter(Mandatory = $true)][string]$Elf,
        [Parameter(Mandatory = $true)][int]$Timeout,
        [Parameter(Mandatory = $true)][string]$WorkingDirectory
    )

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
        '-kernel', ('"' + $Elf + '"')
    ) -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardInput = $true
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $psi.WorkingDirectory = $WorkingDirectory
    $psi.StandardOutputEncoding = [System.Text.Encoding]::ASCII
    $psi.StandardErrorEncoding = [System.Text.Encoding]::ASCII

    $process = New-Object System.Diagnostics.Process
    $process.StartInfo = $psi
    if (-not $process.Start()) {
        throw "failed to start QEMU for $Elf"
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

    $passed = $false
    $failure = ''
    $overallDeadline = [DateTime]::UtcNow.AddSeconds($Timeout)
    $remaining = {
        param([int]$CapMs)
        $left = [int]([Math]::Max(0, ($overallDeadline - [DateTime]::UtcNow).TotalMilliseconds))
        return [Math]::Min($left, $CapMs)
    }

    try {
        if (-not (Wait-QemuShellText -State $state -Pattern 'NANO-RX READY' -TimeoutMs (& $remaining 15000))) {
            $failure = 'shell+usb-storage product image did not print NANO-RX READY before timeout'
        } elseif (-not (Wait-QemuShellText -State $state -Pattern 'nano-rx> ' -TimeoutMs (& $remaining 5000))) {
            $failure = 'shell+usb-storage product shell prompt missing'
        } else {
            $bootText = $state.Output.ToString()
            if ($bootText -notmatch 'NANO-RX 1\.2\.0 \(2026\)') {
                $failure = 'shell+usb-storage product boot identification missing'
            }
        }

        $usbChecks = @(
            @{
                Name = 'usb insert'
                Input = "usb insert`n"
                Pattern = 'USB inserted:\s+mounted'
            },
            @{
                Name = 'usb status mounted'
                Input = "usb status`n"
                Pattern = 'USB status:\s+mounted\s+cluster=\d+\s+total=\d+\s+bytes\s+free=\d+\s+bytes'
            },
            @{
                Name = 'mkdir'
                Input = "mkdir docs`n"
                Pattern = 'Created directory\s+docs'
            },
            @{
                Name = 'write'
                Input = "write docs/a.txt hello`n"
                Pattern = 'Wrote 5 bytes to docs/a.txt'
            },
            @{
                Name = 'cat'
                Input = "cat docs/a.txt`n"
                Pattern = '(?s)hello\s+cat:\s+read 5 bytes'
            },
            @{
                Name = 'cp'
                Input = "cp docs/a.txt docs/b.txt`n"
                Pattern = 'Copied 5 bytes:\s+docs/a.txt -> docs/b.txt'
            },
            @{
                Name = 'cat copy'
                Input = "cat docs/b.txt`n"
                Pattern = '(?s)hello\s+cat:\s+read 5 bytes'
            },
            @{
                Name = 'rm file'
                Input = "rm docs/a.txt`n"
                Pattern = 'Removed docs/a.txt'
            },
            @{
                Name = 'rm copy'
                Input = "rm docs/b.txt`n"
                Pattern = 'Removed docs/b.txt'
            },
            @{
                Name = 'rm directory'
                Input = "rm docs`n"
                Pattern = 'Removed docs'
            },
            @{
                Name = 'reject non-8.3 name'
                Input = "write longfilename.txt x`n"
                Pattern = 'write failed:\s+InvalidName'
            },
            @{
                Name = 'usb eject'
                Input = "usb eject`n"
                Pattern = 'USB ejected'
            },
            @{
                Name = 'usb status ejected'
                Input = "usb status`n"
                Pattern = 'USB status:\s+ejected'
            }
        )

        if ([string]::IsNullOrEmpty($failure)) {
            foreach ($check in $usbChecks) {
                $from = $state.Output.Length
                Send-QemuShellText -State $state -Text $check.Input
                if (-not (Wait-QemuShellText -State $state -Pattern $check.Pattern -TimeoutMs (& $remaining 5000) -From $from)) {
                    $failure = "missing reply for $($check.Name) (pattern: $($check.Pattern))"
                    break
                }
            }
        }

        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "shutdown`n"
            $shutdownExited = $process.WaitForExit(5000)
            Update-QemuShellOutput -State $state
            if (-not $shutdownExited) {
                $failure = 'shutdown did not exit QEMU within 5 s'
            } else {
                $shutdownText = Get-QemuShellOutputSlice -State $state -From $from
                if ($shutdownText -notmatch 'Shutting down\.\.\.') {
                    $failure = 'shutdown reply missing'
                } elseif ([int]$process.ExitCode -ne 0) {
                    $failure = "shutdown exited with code $($process.ExitCode)"
                }
            }
        }

        if ([string]::IsNullOrEmpty($failure)) {
            $passed = $true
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
            Update-QemuShellOutput -State $state
            Start-Sleep -Milliseconds 25
        }
        Update-QemuShellOutput -State $state
    }

    $output = $state.Output.ToString()
    $process.Dispose()
    return [pscustomobject]@{
        Passed  = $passed
        Failure = $failure
        Output  = $output
    }
}

$failed = $false

foreach ($image in $images) {
    $name = $image.Name
    $marker = $image.Marker
    $elf = Join-Path $FirmwareDir "$name.elf"
    $exitCode = -1
    $status = 'FAIL'
    $output = ''

    try {
        if (-not (Test-Path -LiteralPath $elf)) {
            throw "Missing firmware image: $elf. Run tools\build.ps1, or copy all image ELF files into -FirmwareDir and pass -SkipBuild."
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

# Product image: feed commands through serial stdin, check each reply, exercise
# demo progress, reboot back to a working prompt, then shut down with status 0.
$shellName = 'nano-rx'
$shellStatus = 'FAIL'
$shellOutput = ''
try {
    $shellElf = Join-Path $FirmwareDir "$shellName.elf"
    if (-not (Test-Path -LiteralPath $shellElf)) {
        throw "Missing firmware image: $shellElf. Run tools\build.ps1, or copy all image ELF files into -FirmwareDir and pass -SkipBuild."
    }
    $shellResult = Invoke-QemuShellTest -Elf $shellElf -Timeout $TimeoutSeconds
    $shellOutput = $shellResult.Output
    $shellFailure = $shellResult.Failure
    if ($shellResult.Passed) {
        $longRunDumpPath = Join-Path $repoRoot 'target\qemu-long-run-dump.txt'
        if ([string]::IsNullOrEmpty($shellResult.LongRunDump)) {
            $shellFailure = 'long-run dump missing from product serial test'
        } else {
            $longRunDir = Split-Path -Parent $longRunDumpPath
            if (-not [string]::IsNullOrWhiteSpace($longRunDir) -and -not (Test-Path -LiteralPath $longRunDir)) {
                New-Item -ItemType Directory -Force -Path $longRunDir | Out-Null
            }
            [System.IO.File]::WriteAllText(
                $longRunDumpPath,
                $shellResult.LongRunDump.TrimEnd() + "`n",
                (New-Object System.Text.UTF8Encoding($false))
            )
            $longRunReplay = Invoke-NanoReplayCheck -DumpPath $longRunDumpPath -Label 'long-run' -ExpectedRecords 64
            $shellOutput = $shellOutput.TrimEnd() + "`n" + $longRunReplay.Output.TrimEnd()
            if (-not $longRunReplay.Passed) {
                $shellFailure = $longRunReplay.Failure
            }
        }
    }
    if ([string]::IsNullOrEmpty($shellFailure)) {
        $shellStatus = 'PASS'
    } else {
        $failed = $true
        $shellOutput = $shellOutput.TrimEnd() + "`nERROR: " + $shellFailure
    }
}
catch {
    $shellOutput = "ERROR: $($_.Exception.Message)"
    $failed = $true
}

Write-Host "----- $shellName output (product serial test, timeout $TimeoutSeconds s, $shellStatus) -----"
Write-Host $shellOutput.TrimEnd()
Write-Host "----- end $shellName output -----"

$logLines.Add("===== $shellName =====")
$logLines.Add("product serial test (commands, demo, long-run replay, reboot, shutdown), timeout: $TimeoutSeconds s")
$logLines.Add("status: $shellStatus")
$logLines.Add($shellOutput.TrimEnd())
$logLines.Add("")

# USB shell test: build nano-rx with shell and usb-storage, create a fresh FAT
# image with usb-image, then drive insert/write/cat/cp/mkdir/rm/eject.
$usbName = 'nano-rx-shell-usb'
$usbStatus = 'FAIL'
$usbOutput = ''
try {
    $usbDir = Join-Path $repoRoot 'target\qemu-usb'
    $usbElf = Join-Path $FirmwareDir "$usbName.elf"
    if (-not (Test-Path -LiteralPath $usbElf)) {
        $usbElf = Build-QemuUsbShellImage -Destination (Join-Path $usbDir "$usbName.elf")
    }
    $usbImage = New-QemuUsbImage -Directory $usbDir
    Add-QemuLogLine "USB image: $usbImage"
    $usbResult = Invoke-QemuUsbShellTest -Elf $usbElf -Timeout $TimeoutSeconds -WorkingDirectory $usbDir
    $usbOutput = $usbResult.Output
    if ($usbResult.Passed) {
        $usbStatus = 'PASS'
    } else {
        $failed = $true
        $usbOutput = $usbOutput.TrimEnd() + "`nERROR: " + $usbResult.Failure
    }
}
catch {
    $usbOutput = "ERROR: $($_.Exception.Message)"
    $failed = $true
}

Write-Host "----- $usbName output (USB shell test, timeout $TimeoutSeconds s, $usbStatus) -----"
Write-Host $usbOutput.TrimEnd()
Write-Host "----- end $usbName output -----"

$logLines.Add("===== $usbName =====")
$logLines.Add("shell+usb-storage product test (usb-image, insert, write, cat, cp, mkdir, rm, eject, shutdown), timeout: $TimeoutSeconds s")
$logLines.Add("status: $usbStatus")
$logLines.Add($usbOutput.TrimEnd())
$logLines.Add("")

# One-command black-box demo: inject sensor failure, crash, reboot, dump, replay.
$demoName = 'blackbox-demo'
$demoStatus = 'FAIL'
$demoOutput = ''
$demoDumpPath = Join-Path $repoRoot 'target\qemu-demo-dump.txt'
try {
    $demoScript = Join-Path $PSScriptRoot 'blackbox_demo.ps1'
    $demoOutput = @(& $demoScript -Qemu $qemuPath -FirmwareDir $FirmwareDir -SkipBuild -TimeoutSeconds $TimeoutSeconds -DumpPath $demoDumpPath *>&1) -join "`n"
    if ($demoOutput -match 'BLACKBOX DEMO: PASS') {
        $demoReplay = Invoke-NanoReplayCheck -DumpPath $demoDumpPath -Label 'demo'
        $demoOutput = $demoOutput.TrimEnd() + "`n" + $demoReplay.Output.TrimEnd()
        if ($demoReplay.Passed) {
            $demoStatus = 'PASS'
        } else {
            $demoOutput = $demoOutput.TrimEnd() + "`nERROR: " + $demoReplay.Failure
            $failed = $true
        }
    } else {
        $failed = $true
    }
}
catch {
    $demoOutput = $demoOutput.TrimEnd() + "`nERROR: " + $_.Exception.Message
    $failed = $true
}

Write-Host "----- $demoName output (sensor failure, crash, reboot, dump, replay, $demoStatus) -----"
Write-Host $demoOutput.TrimEnd()
Write-Host "----- end $demoName output -----"

$logLines.Add("===== $demoName =====")
$logLines.Add("one-command demo (sensor failure, crash, reboot, dump, nano-replay), timeout: $TimeoutSeconds s")
$logLines.Add("status: $demoStatus")
$logLines.Add($demoOutput.TrimEnd())
$logLines.Add("")

$logLines.Add("overall: $(if ($failed) { 'FAIL' } else { 'PASS' })")
Save-QemuLog
Write-Host "Saved QEMU results to $LogPath"

if ($failed) {
    throw "one or more QEMU images failed; see $LogPath"
}
Write-Host "PASS all QEMU images: booted, self-tests READY, scenario PASS, nano-rx all-features prompt stayed up, and nano-rx commands/demo/blackbox clear/long-run replay/blackbox demo/reboot/shutdown plus shell+usb-storage insert/write/cat/cp/mkdir/rm/eject passed"
