[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'common.ps1')
$repoRoot = Get-RepoRoot
$llvmBin = Get-LlvmBin
$armBin = Get-ArmGccBin
$objcopy = Join-Path $llvmBin 'llvm-objcopy'
$objdump = Join-Path $llvmBin 'llvm-objdump'
$nm = Join-Path $llvmBin 'llvm-nm'

$env:Path = "$armBin;$env:Path"
$env:ARM_NONE_EABI_GCC = Join-Path $armBin 'arm-none-eabi-gcc.exe'
$env:ARM_NONE_EABI_AR = Join-Path $armBin 'arm-none-eabi-ar.exe'

$targetTriple = 'thumbv7em-none-eabihf'
$targetDir = Join-Path $repoRoot "target\$targetTriple\release"
$outDir = Join-Path $repoRoot 'target\feature-check'
if (Test-Path -LiteralPath $outDir) {
    Remove-Item -Recurse -Force -LiteralPath $outDir
}
New-Item -ItemType Directory -Force -Path $outDir | Out-Null

function Assert-True {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) { throw "FAIL: $Message" }
}

function Build-Image {
    param(
        [string]$Variant,
        [string]$Features,
        [string]$BinName
    )
    Push-Location $repoRoot
    try {
        & cargo build --release --locked --target $targetTriple -p qemu-m3 `
            --no-default-features --features $Features --bin $BinName
        if ($LASTEXITCODE -ne 0) {
            throw "cargo build failed for $Variant ($Features)"
        }
    } finally {
        Pop-Location
    }
    $elf = Join-Path $outDir "$Variant.elf"
    $bin = Join-Path $outDir "$Variant.bin"
    Copy-Item -Force -LiteralPath (Join-Path $targetDir $BinName) -Destination $elf
    & $objcopy -O binary $elf $bin
    if ($LASTEXITCODE -ne 0) { throw "llvm-objcopy failed for $Variant" }
    return [pscustomobject]@{ Name = $Variant; Elf = $elf; Bin = $bin }
}

function Get-Sections {
    param([string]$Elf)
    $sizes = @{}
    foreach ($line in (& $objdump -h $Elf)) {
        if ($line -match '^\s*\d+\s+(\.\S+)\s+([0-9a-fA-F]+)') {
            $sizes[$Matches[1]] = [Convert]::ToUInt64($Matches[2], 16)
        }
    }
    return $sizes
}

function Get-Symbols {
    param([string]$Elf)
    $names = New-Object System.Collections.Generic.List[string]
    foreach ($line in (& $nm $Elf)) {
        if ($line -match '\s[A-Za-z]\s+(\S+)\s*$') {
            $names.Add($Matches[1])
        }
    }
    return $names
}

function Has-Symbol {
    param($Symbols, [string]$Pattern)
    foreach ($symbol in $Symbols) {
        if ($symbol.Contains($Pattern)) { return $true }
    }
    return $false
}

function Assert-Markers {
    param($Image, [string[]]$Present, [string[]]$Absent)
    $symbols = Get-Symbols -Elf $Image.Elf
    foreach ($marker in $Present) {
        Assert-True (Has-Symbol $symbols $marker) "$($Image.Name): expected symbol marker '$marker'"
    }
    foreach ($marker in $Absent) {
        Assert-True (-not (Has-Symbol $symbols $marker)) "$($Image.Name): unexpected symbol marker '$marker'"
    }
}

# Build each feature combination and keep its ELF/BIN in target/feature-check.
$variants = @(
    @{ Name = 'core'; Features = 'firmware'; Bin = 'nano-rx' },
    @{ Name = 'shell'; Features = 'firmware,shell'; Bin = 'nano-rx' },
    @{ Name = 'usb-storage'; Features = 'firmware,usb-storage'; Bin = 'nano-rx' },
    @{ Name = 'robot'; Features = 'firmware,robot'; Bin = 'nano-rx' },
    @{ Name = 'blackbox'; Features = 'firmware,robot,blackbox'; Bin = 'nano-rx' },
    @{ Name = 'selftests'; Features = 'firmware,selftests'; Bin = 'nano-rx' },
    @{ Name = 'shell+usb-storage'; Features = 'firmware,shell,usb-storage'; Bin = 'nano-rx' },
    @{ Name = 'all'; Features = 'firmware,shell,usb-storage,robot,blackbox,capi,selftests'; Bin = 'nano-rx' },
    @{ Name = 'selftests-only'; Features = 'firmware,selftests'; Bin = 'qemu-m3' },
    @{ Name = 'capi'; Features = 'firmware,selftests,capi'; Bin = 'qemu-capi' }
)

$images = @{}
foreach ($variant in $variants) {
    Write-Host "===== feature build: $($variant.Name) ($($variant.Features)) ====="
    $images[$variant.Name] = Build-Image -Variant $variant.Name -Features $variant.Features -BinName $variant.Bin
}

$usbMarkers = @('usb_storage_task', 'SemihostingDisk', 'STACK_USB_STORAGE')
$shellMarkers = @('task_shell', 'task_demo_producer', 'task_demo_consumer', 'shell_timer_callback', 'kernel5shell')
# File-command parser helpers are compiled into the shell only when both
# `shell` and `usb-storage` are enabled.
$shellFileMarkers = @('parse_path_token', 'parse_single_path_command')
# Every build with the robot task must keep the shared safe motor stop.
$safeStopMarkers = @('robot_safe_stop')
$robotMarkers = @('robot_task', 'blackbox_app', 'kernel8blackbox')
$allFeatureMarkers = @(
    'task_shell',
    'task_demo_producer',
    'task_demo_consumer',
    'shell_timer_callback',
    'kernel5shell',
    'usb_storage_task',
    'SemihostingDisk',
    'robot_task',
    'blackbox_app',
    'kernel8blackbox',
    'kernel8selftest',
    'nano_rx_abi_version'
)

Assert-Markers $images['core'] @() ($allFeatureMarkers + $shellFileMarkers + $safeStopMarkers)
Assert-Markers $images['shell'] $shellMarkers (@('usb_storage_task', 'SemihostingDisk', 'robot_task', 'blackbox_app', 'kernel8blackbox', 'kernel8selftest', 'nano_rx_abi_version') + $shellFileMarkers + $safeStopMarkers)
Assert-Markers $images['usb-storage'] $usbMarkers (@('task_shell', 'kernel5shell', 'robot_task', 'blackbox_app', 'kernel8blackbox', 'kernel8selftest', 'nano_rx_abi_version') + $shellFileMarkers + $safeStopMarkers)
Assert-Markers $images['robot'] (@('robot_task') + $safeStopMarkers) (@('task_shell', 'kernel5shell', 'usb_storage_task', 'SemihostingDisk', 'blackbox_app', 'kernel8blackbox', 'kernel8selftest', 'nano_rx_abi_version') + $shellFileMarkers)
Assert-Markers $images['blackbox'] (@('robot_task', 'blackbox_app', 'kernel8blackbox') + $safeStopMarkers) (@('task_shell', 'kernel5shell', 'usb_storage_task', 'SemihostingDisk', 'kernel8selftest', 'nano_rx_abi_version') + $shellFileMarkers)
Assert-Markers $images['selftests'] @('kernel8selftest') (@('task_shell', 'kernel5shell', 'usb_storage_task', 'SemihostingDisk', 'robot_task', 'blackbox_app', 'kernel8blackbox', 'nano_rx_abi_version') + $shellFileMarkers + $safeStopMarkers)
Assert-Markers $images['shell+usb-storage'] ($shellMarkers + $usbMarkers + $shellFileMarkers) (@('robot_task', 'blackbox_app', 'kernel8blackbox', 'kernel8selftest', 'nano_rx_abi_version') + $safeStopMarkers)
Assert-Markers $images['all'] ($shellMarkers + $usbMarkers + $shellFileMarkers + $robotMarkers + $safeStopMarkers + @('kernel8selftest')) @('nano_rx_abi_version')
Assert-Markers $images['selftests-only'] @('kernel8selftest') (@('task_shell', 'usb_storage_task', 'SemihostingDisk', 'robot_task', 'blackbox_app', 'kernel8blackbox', 'nano_rx_abi_version') + $shellFileMarkers + $safeStopMarkers)
Assert-Markers $images['capi'] @('kernel8selftest', 'nano_rx_abi_version', 'nano_rx_task_create') (@('task_shell', 'kernel5shell', 'usb_storage_task', 'SemihostingDisk', 'robot_task', 'blackbox_app', 'kernel8blackbox') + $shellFileMarkers + $safeStopMarkers)

# Static task stacks and feature-owned RAM must exist only in builds that enable them.
$coreSymbols = Get-Symbols -Elf $images['core'].Elf
foreach ($marker in @('STACK_SHELL', 'STACK_DEMO_PRODUCER', 'STACK_DEMO_CONSUMER', 'STACK_ROBOT', 'STACK_USB_STORAGE', 'BLACKBOX')) {
    Assert-True (-not (Has-Symbol $coreSymbols $marker)) "core: unexpected feature static '$marker'"
}
Assert-True (Has-Symbol (Get-Symbols -Elf $images['shell'].Elf) 'STACK_SHELL') 'shell: missing STACK_SHELL'
Assert-True (Has-Symbol (Get-Symbols -Elf $images['robot'].Elf) 'STACK_ROBOT') 'robot: missing STACK_ROBOT'
Assert-True (Has-Symbol (Get-Symbols -Elf $images['usb-storage'].Elf) 'STACK_USB_STORAGE') 'usb-storage: missing STACK_USB_STORAGE'
Assert-True (Has-Symbol (Get-Symbols -Elf $images['blackbox'].Elf) 'BLACKBOX') 'blackbox: missing BLACKBOX'

$rows = @()
foreach ($name in @('core', 'shell', 'usb-storage', 'robot', 'blackbox', 'selftests', 'shell+usb-storage', 'all', 'selftests-only', 'capi')) {
    $image = $images[$name]
    $sections = Get-Sections -Elf $image.Elf
    $text = if ($sections.ContainsKey('.text')) { $sections['.text'] } else { [uint64]0 }
    $rodata = if ($sections.ContainsKey('.rodata')) { $sections['.rodata'] } else { [uint64]0 }
    $data = if ($sections.ContainsKey('.data')) { $sections['.data'] } else { [uint64]0 }
    $bss = if ($sections.ContainsKey('.bss')) { $sections['.bss'] } else { [uint64]0 }
    $uninit = if ($sections.ContainsKey('.uninit')) { $sections['.uninit'] } else { [uint64]0 }
    $binSize = (Get-Item -LiteralPath $image.Bin).Length
    $ram = $data + $bss + $uninit
    $rows += [pscustomobject]@{
        Variant = $name
        Features = ($variants | Where-Object { $_.Name -eq $name } | Select-Object -First 1).Features
        Flash = $binSize
        Text = $text
        Rodata = $rodata
        Data = $data
        Bss = $bss
        Uninit = $uninit
        Ram = $ram
    }
}

# A disabled feature must not add code or RAM. The core build must be the
# smallest product image, and each enabled feature must add its own code/RAM
# (the usb-storage build includes the FAT layer and storage task).
$coreRow = $rows | Where-Object { $_.Variant -eq 'core' } | Select-Object -First 1
foreach ($name in @('shell', 'usb-storage', 'robot', 'blackbox', 'selftests', 'shell+usb-storage', 'all')) {
    $row = $rows | Where-Object { $_.Variant -eq $name } | Select-Object -First 1
    Assert-True ($row.Text -ge $coreRow.Text) "${name}: .text ($($row.Text)) smaller than core ($($coreRow.Text))"
    Assert-True ($row.Ram -ge $coreRow.Ram) "${name}: static RAM ($($row.Ram)) smaller than core ($($coreRow.Ram))"
}
$usbRow = $rows | Where-Object { $_.Variant -eq 'usb-storage' } | Select-Object -First 1
Assert-True ($usbRow.Text -gt $coreRow.Text) "usb-storage added no .text code"
Assert-True ($usbRow.Ram -gt $coreRow.Ram) "usb-storage added no static RAM"

$report = New-Object System.Collections.Generic.List[string]
$report.Add('# NANO-RX v1.2 feature-build verification')
$report.Add('')
$report.Add('Generated by `tools/verify_features.ps1` from the built ELFs.')
$report.Add('')
$report.Add('| Variant | Features | Flash (.bin) | .text | .rodata | .data | .bss | .uninit | Static RAM |')
$report.Add('| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |')
foreach ($row in $rows) {
    $report.Add(('| {0} | `{1}` | {2} | {3} | {4} | {5} | {6} | {7} | {8} |' -f $row.Variant, $row.Features, $row.Flash, $row.Text, $row.Rodata, $row.Data, $row.Bss, $row.Uninit, $row.Ram))
}
$report.Add('')
$report.Add('Symbol checks: feature tasks, shell parser and USB file-command helpers, USB storage task/device/FAT symbols, the shared robot safe-stop path, black-box storage, self-tests, and C ABI symbols appear only in builds that enable them; `shell` and `usb-storage` are independent features.')
$reportPath = Join-Path $outDir 'report.md'
[System.IO.File]::WriteAllLines($reportPath, $report)
Write-Host ''
Get-Content -LiteralPath $reportPath | ForEach-Object { Write-Host $_ }
Write-Host ''
Write-Host "PASS feature builds and ELF inspection ($reportPath)"
