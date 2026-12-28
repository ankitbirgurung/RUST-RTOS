[CmdletBinding()]
param(
    # Directory that receives nano-rx-v<version>.zip (default: target\dist).
    [string]$OutputDir = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'common.ps1')
$repoRoot = Get-RepoRoot
$llvmBin = Get-LlvmBin
$armBin = Get-ArmGccBin
$objcopy = Join-Path $llvmBin 'llvm-objcopy'
$objdump = Join-Path $llvmBin 'llvm-objdump'

if ([string]::IsNullOrWhiteSpace($OutputDir)) {
    $OutputDir = Join-Path $repoRoot 'target\dist'
}
$OutputDir = [System.IO.Path]::GetFullPath($OutputDir)

$firmwareManifest = Join-Path $repoRoot 'firmware\Cargo.toml'
$manifestText = Get-Content -Raw -LiteralPath $firmwareManifest
$versionMatch = [regex]::Match($manifestText, '(?m)^version\s*=\s*"([^"]+)"')
if (-not $versionMatch.Success) {
    throw "Could not read the product version from $firmwareManifest"
}
$version = $versionMatch.Groups[1].Value

$licenseMit = Join-Path $repoRoot 'LICENSE-MIT'
$licenseApache = Join-Path $repoRoot 'LICENSE-APACHE'
foreach ($license in @($licenseMit, $licenseApache)) {
    if (-not (Test-Path -LiteralPath $license)) {
        throw "Missing license file: $license"
    }
}

# The product build remaps local source, Cargo, Rust, and user-profile paths so
# release artifacts do not expose the build machine's directory layout. The
# target link flag normally comes from .cargo/config.toml; RUSTFLAGS overrides
# that configuration, so it is repeated explicitly here.
$userHome = [Environment]::GetFolderPath('UserProfile')
$cargoHome = if (-not [string]::IsNullOrWhiteSpace($env:CARGO_HOME)) {
    $env:CARGO_HOME
} else {
    Join-Path $userHome '.cargo'
}
$rustupHome = if (-not [string]::IsNullOrWhiteSpace($env:RUSTUP_HOME)) {
    $env:RUSTUP_HOME
} else {
    Join-Path $userHome '.rustup'
}
$rustcSysroot = (& rustc --print sysroot).Trim()
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($rustcSysroot)) {
    throw "Could not locate the Rust sysroot with 'rustc --print sysroot'."
}

$remapPrefixes = New-Object System.Collections.Generic.List[object]
$seenPrefixes = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
function Add-RemapPrefix {
    param([string]$Path, [string]$Destination)
    if ([string]::IsNullOrWhiteSpace($Path)) { return }
    foreach ($variant in @($Path.TrimEnd('\', '/'), ($Path.TrimEnd('\', '/') -replace '\\', '/'))) {
        if ($seenPrefixes.Add($variant)) {
            $remapPrefixes.Add(@{ Prefix = $variant; Destination = $Destination })
        }
    }
}
Add-RemapPrefix -Path $repoRoot -Destination '/src/nano-rx'
foreach ($buildPath in @($userHome, $cargoHome, $rustupHome, $rustcSysroot)) {
    Add-RemapPrefix -Path $buildPath -Destination '/home/build'
}

$remapFlags = @('-C', 'link-arg=-Tlink.x')
foreach ($entry in $remapPrefixes) {
    $remapFlags += ('--remap-path-prefix={0}={1}' -f $entry.Prefix, $entry.Destination)
}
$env:RUSTFLAGS = $remapFlags -join ' '
$env:Path = "$armBin;$env:Path"
$env:ARM_NONE_EABI_GCC = Join-Path $armBin 'arm-none-eabi-gcc.exe'
$env:ARM_NONE_EABI_AR = Join-Path $armBin 'arm-none-eabi-ar.exe'

$staging = Join-Path $repoRoot 'target\package\staging'
$verifyDir = Join-Path $repoRoot 'target\package\verify'
$rawElf = Join-Path $repoRoot 'target\package\nano-rx-raw.elf'
$zipPath = Join-Path $OutputDir ("nano-rx-v{0}.zip" -f $version)

Push-Location $repoRoot
try {
    Write-Host "Building NANO-RX v$version product image with remapped paths..."
    & cargo build --release --locked --target thumbv7em-none-eabihf -p qemu-m3 --no-default-features --features 'firmware,robot,capi,selftests' --bin nano-rx
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    $builtElf = Join-Path $repoRoot 'target\thumbv7em-none-eabihf\release\nano-rx'
    if (-not (Test-Path -LiteralPath $builtElf)) {
        throw "Built product ELF not found: $builtElf"
    }

    if (Test-Path -LiteralPath $staging) { Remove-Item -Recurse -Force -LiteralPath $staging }
    if (Test-Path -LiteralPath $verifyDir) { Remove-Item -Recurse -Force -LiteralPath $verifyDir }
    New-Item -ItemType Directory -Force -Path $staging, (Split-Path -Parent $rawElf) | Out-Null

    Copy-Item -Force -LiteralPath $builtElf -Destination $rawElf
    $elf = Join-Path $staging 'nano-rx.elf'
    & $objcopy --strip-debug $rawElf $elf
    if ($LASTEXITCODE -ne 0) {
        throw "llvm-objcopy --strip-debug failed for nano-rx.elf"
    }

    # Fail if debug sections survived stripping.
    $sections = (& $objdump -h $elf) -join "`n"
    if ($LASTEXITCODE -ne 0) { throw "llvm-objdump -h failed for nano-rx.elf" }
    if ($sections -match '(?m)^\s*\d+\s+\.debug_') {
        throw "Packaged nano-rx.elf still contains debug sections"
    }

    # Fail if the stripped ELF still embeds a Windows user-profile path. Check
    # both slash forms and case-insensitively.
    $bytes = [System.IO.File]::ReadAllBytes($elf)
    $ascii = [System.Text.Encoding]::ASCII.GetString($bytes)
    if ($ascii -match '(?i)C:[\\/]Users') {
        throw 'Packaged nano-rx.elf still contains a local C:\Users path; check --remap-path-prefix'
    }
    if ($ascii.IndexOf($repoRoot, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
        throw "Packaged nano-rx.elf still contains the repository path $repoRoot"
    }

    Copy-Item -Force -LiteralPath $licenseMit -Destination (Join-Path $staging 'LICENSE-MIT')
    Copy-Item -Force -LiteralPath $licenseApache -Destination (Join-Path $staging 'LICENSE-APACHE')

    $running = @"
# NANO-RX v$version

## Files

- ``nano-rx.elf`` - QEMU MPS2 AN386 product image (Cortex-M4F)
- ``LICENSE-MIT`` - MIT license
- ``LICENSE-APACHE`` - Apache License 2.0
- ``RUNNING.md`` - this file

NANO-RX is licensed under MIT OR Apache-2.0, copyright Ankit Bir Gurung.

## Run in QEMU

Install QEMU (``qemu-system-arm``) and run from this directory:

``````powershell
qemu-system-arm -machine mps2-an386 -cpu cortex-m4 -display none ``
  -serial mon:stdio -monitor none ``
  -semihosting-config enable=on,target=native ``
  -kernel .\nano-rx.elf
``````

The image boots with a short banner, runs its required self-tests silently,
and ends at the ``nano-rx> `` prompt. Use Ctrl-A then X to leave QEMU if
needed; ``shutdown`` exits QEMU through semihosting with status 0.

## Shell commands

| Command | Action |
| --- | --- |
| ``help`` | Show the command list. |
| ``version`` | Show product, kernel, release, author, architecture, platform, and build information. |
| ``uptime`` | Show kernel uptime in ticks and milliseconds. |
| ``tasks`` | Show each task's state, priority, CPU ticks/percentage, and peak stack use, plus idle CPU usage. |
| ``errors`` | Show kernel error/fault state and UART receive loss counters. |
| ``demo start`` | Start the producer/consumer demo (queue + mutex). |
| ``demo stop`` | Stop the demo without flooding the console. |
| ``demo status`` | Show running state, queue length, produced/consumed counts, and checksum. |
| ``events`` / ``event status`` | Show the shell event group's latched bits and waiter count. |
| ``event set <mask>`` / ``event clear <mask>`` | Set or clear event bits (decimal or ``0x`` hex). |
| ``event wait <mask> <ticks>`` | Wait up to ``ticks`` for any of ``mask`` (Any mode). |
| ``timers`` | List bound software timer slots and the shell timer callback count. |
| ``timer start <ticks> [periodic]`` / ``timer stop`` | Start a one-shot or periodic shell timer, or stop it. |
| ``watchdog`` | List critical-task watchdog entries. |
| ``watchdog register <ticks>`` / ``kick`` / ``unregister`` | Register the shell task, check in, or remove its watchdog entry. |
| ``blackbox`` / ``blackbox dump`` | Dump the persistent, checksummed robot black box (header, control settings, and recorded steps). |
| ``blackbox clear`` | Clear the persistent black box, including a latched failure, so the robot records and runs again. |
| ``blackbox demo`` | Drive the robot with changing outputs, inject a distance-sensor failure, freeze the box as ``SensorFailure``, crash, reboot, and dump automatically. |
| ``reboot`` | Request a Cortex-M system reset and return to a fresh boot prompt. |
| ``shutdown`` | Exit QEMU with semihosting status 0. |

Save a ``blackbox`` dump to a file (or a full terminal transcript containing
one) and replay it on the host with the ``nano-replay`` tool in the source
repository (``cargo run --locked -p nano-replay -- <dump.txt>``). The tool
verifies both the header and record CRC-32 checksums, rejects altered dumps,
and requires every recorded decision to match; ``--gain`` and other overrides
run what-if mode. The dump format is ``BLACKBOX v2`` and records the controller
safety state before each step so replay stays exact after the ring wraps.

## Limitations

- NANO-RX is tested only in QEMU's ``mps2-an386`` machine model. It has not
  been validated on physical hardware.
- It provides no real-time guarantees: timing is tick-based, CPU percentages
  are derived from context-switch tick accounting, and QEMU virtual time is not
  a wall-clock measurement.
- The simulated robot and motor drivers are deterministic models, not
  hardware drivers. The black box is a fixed 64-step ring buffer in persistent
  RAM; normal reset and boot do not freeze it, only failures do, and once
  frozen it rejects new records until ``blackbox clear`` or a fresh QEMU run.
- The shell is single-line, fixed-buffer, and has no heap, filesystem, or
  networking.
"@
    Set-Content -LiteralPath (Join-Path $staging 'RUNNING.md') -Value $running -Encoding UTF8

    New-Item -ItemType Directory -Force -Path $OutputDir | Out-Null
    if (Test-Path -LiteralPath $zipPath) { Remove-Item -Force -LiteralPath $zipPath }
    Compress-Archive -Path (Join-Path $staging '*') -DestinationPath $zipPath

    # Re-open the archive and verify the four expected files and ELF identity.
    Expand-Archive -LiteralPath $zipPath -DestinationPath $verifyDir -Force
    foreach ($entry in @('nano-rx.elf', 'LICENSE-MIT', 'LICENSE-APACHE', 'RUNNING.md')) {
        if (-not (Test-Path -LiteralPath (Join-Path $verifyDir $entry))) {
            throw "Packaged archive is missing $entry"
        }
    }
    $packagedElf = Join-Path $verifyDir 'nano-rx.elf'
    $sourceHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $elf).Hash
    $packagedHash = (Get-FileHash -Algorithm SHA256 -LiteralPath $packagedElf).Hash
    if ($sourceHash -ne $packagedHash) {
        throw 'Packaged nano-rx.elf hash does not match the stripped staging ELF'
    }

    Write-Host ""
    Write-Host ("Package : {0}" -f $zipPath)
    Write-Host ("ELF     : nano-rx.elf ({0} bytes)" -f (Get-Item -LiteralPath $packagedElf).Length)
    Write-Host ("SHA256  : {0}" -f $packagedHash.ToLowerInvariant())
    Write-Host "Contents: nano-rx.elf, LICENSE-MIT, LICENSE-APACHE, RUNNING.md"
    Write-Host "Checks  : debug sections stripped; no C:\Users or repository path in ELF"
}
finally {
    if (Test-Path -LiteralPath $staging) { Remove-Item -Recurse -Force -LiteralPath $staging -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $verifyDir) { Remove-Item -Recurse -Force -LiteralPath $verifyDir -ErrorAction SilentlyContinue }
    if (Test-Path -LiteralPath $rawElf) { Remove-Item -Force -LiteralPath $rawElf -ErrorAction SilentlyContinue }
    Pop-Location
}
