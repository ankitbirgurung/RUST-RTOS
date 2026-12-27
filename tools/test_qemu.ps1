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
    @{ Name = 'qemu-preempt-isr-sleep'; Marker = 'QEMU-PREEMPT-ISR-SLEEP RESULT: PASS' },
    @{ Name = 'qemu-capi'; Marker = 'QEMU-CAPI RESULT: PASS' },
    @{ Name = 'qemu-irq-priority'; Marker = 'QEMU-IRQ-PRIORITY RESULT: PASS' }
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

function Get-CpuAccountingFailure {
    param(
        [Parameter(Mandatory = $true)][string]$TasksText,
        [Parameter(Mandatory = $true)][string]$UptimeText
    )

    $cpuPattern = 'cpu=(\d+)\s+ticks\s+\((\d+(?:\.\d+)?)%\)'
    $cpuMatches = [regex]::Matches($TasksText, $cpuPattern)
    if ($cpuMatches.Count -ne 6) {
        return "tasks output did not report six CPU entries (got $($cpuMatches.Count))"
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
            if ($bootText -notmatch 'NANO-RX 0\.2\.0 \(2026\)') {
                $failure = 'product boot identification missing'
            } elseif ($bootText -notmatch 'Boot self-tests:\s+12 passed, 0 failed') {
                $failure = 'boot self-test summary did not report 12 passed, 0 failed'
            } elseif ($bootText -match '\[PASS\]') {
                $failure = 'product boot output is not short (contains per-test lines)'
            }
        }

        $tasksPattern = '(?s)Tasks:\s+5.*id=0\s+state=Running\s+priority=3\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*id=1\s+state=\w+\s+priority=2\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*id=2\s+state=\w+\s+priority=1\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*id=3\s+state=\w+\s+priority=2\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*id=4\s+state=\w+\s+priority=2\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\).*idle\s+state=Idle\s+cpu=\d+\s+ticks\s+\(\d+\.\d+%\)'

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
                Pattern = '(?s)Commands:.*help\s+- show this command list.*version\s+- show product.*demo\s+- demo start\|stop\|status.*reboot\s+- reset.*shutdown\s+- exit QEMU'
            },
            @{
                Name = 'version'
                Input = "version`n"
                Pattern = '(?s)NANO-RX 0\.2\.0.*Kernel\s*:\s*0\.2\.0.*Release\s*:\s*2026.*Build\s*:\s*0\.2\.0\+thumbv7em-none-eabihf\.release'
            },
            @{
                Name = 'errors'
                Input = "errors`n"
                Pattern = '(?s)Kernel errors:\s+count=0.*last error:\s+none.*last fault:\s+none.*UART RX:\s+dropped=0\s+overrun=0'
            },
            @{
                Name = 'demo usage'
                Input = "demo`n"
                Pattern = 'usage:\s+demo start\|stop\|status'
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

        # Reboot must return to a fresh boot banner and a working prompt.
        if ([string]::IsNullOrEmpty($failure)) {
            $from = $state.Output.Length
            Send-QemuShellText -State $state -Text "reboot`n"
            $pattern = '(?s)Rebooting\.\.\..*NANO-RX 0\.2\.0 \(2026\).*Boot self-tests:\s+12 passed, 0 failed.*NANO-RX READY.*nano-rx> '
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
            if (-not (Wait-QemuShellText -State $state -Pattern '(?s)NANO-RX 0\.2\.0.*Release\s*:\s*2026' -TimeoutMs (& $remaining 5000) -From $from)) {
                $failure = 'prompt after reboot did not answer version'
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
        Passed  = $passed
        Failure = $failure
        Output  = $output
    }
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

# Product image: feed commands through serial stdin, check each reply, exercise
# demo progress, reboot back to a working prompt, then shut down with status 0.
$shellName = 'nano-rx'
$shellStatus = 'FAIL'
$shellOutput = ''
try {
    $shellElf = Join-Path $FirmwareDir "$shellName.elf"
    if (-not (Test-Path -LiteralPath $shellElf)) {
        throw "Missing firmware image: $shellElf. Run tools\build.ps1 first (or omit -SkipBuild)."
    }
    $shellResult = Invoke-QemuShellTest -Elf $shellElf -Timeout $TimeoutSeconds
    $shellOutput = $shellResult.Output
    if ($shellResult.Passed) {
        $shellStatus = 'PASS'
    } else {
        $failed = $true
        if (-not [string]::IsNullOrEmpty($shellResult.Failure)) {
            $shellOutput = $shellOutput.TrimEnd() + "`nERROR: " + $shellResult.Failure
        }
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
$logLines.Add("product serial test (commands, demo, reboot, shutdown), timeout: $TimeoutSeconds s")
$logLines.Add("status: $shellStatus")
$logLines.Add($shellOutput.TrimEnd())
$logLines.Add("")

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
Write-Host "PASS all QEMU images: booted, self-tests READY, scenario PASS, and nano-rx commands/demo/reboot/shutdown passed"
