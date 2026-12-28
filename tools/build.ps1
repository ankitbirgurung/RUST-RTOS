[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'common.ps1')
$repoRoot = Get-RepoRoot
$llvmBin = Get-LlvmBin
$armBin = Get-ArmGccBin
$objcopy = Join-Path $llvmBin 'llvm-objcopy'
$llvmSize = Join-Path $llvmBin 'llvm-size'
$verify = Join-Path $repoRoot 'tests\verify_image.ps1'

# The firmware build script compiles the C ABI demo with the Arm GNU Toolchain
# using the same Cortex-M4 hard-float ABI as Rust.
$env:Path = "$armBin;$env:Path"
$env:ARM_NONE_EABI_GCC = Join-Path $armBin 'arm-none-eabi-gcc.exe'
$env:ARM_NONE_EABI_AR = Join-Path $armBin 'arm-none-eabi-ar.exe'

$images = @(
    'qemu-m3',
    'qemu-preempt-yield',
    'qemu-preempt-slice',
    'qemu-preempt-sleep',
    'qemu-preempt-overflow',
    'qemu-preempt-priority',
    'qemu-preempt-mutex',
    'qemu-preempt-queue',
    'qemu-preempt-isr-sleep',
    'nano-rx',
    'qemu-capi',
    'qemu-irq-priority',
    'qemu-async-exec',
    'qemu-events-timeouts',
    'qemu-timers-exit',
    'qemu-mpu-guard',
    'qemu-mpu-recursion',
    'qemu-mpu-local-arrays',
    'qemu-watchdog',
    'robot_motor',
    'qemu-safe-state',
    'qemu-robot',
    'qemu-blackbox'
)

Push-Location $repoRoot
try {
    # Build all QEMU firmware images for the MPS2 AN386 target with the
    # optional features previously enabled by default (robot, capi, selftests;
    # robot includes the black box). `shell` and `usb-storage` stay off and are
    # enabled explicitly for the full product image below.
    & cargo build --release --locked --target thumbv7em-none-eabihf -p qemu-m3 --no-default-features --features 'firmware,robot,capi,selftests' --bins
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    # Build the full product image with every optional feature enabled.
    & cargo build --release --locked --target thumbv7em-none-eabihf -p qemu-m3 `
        --no-default-features --features 'firmware,shell,usb-storage,robot,capi,selftests' `
        --bin nano-rx
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed for the full product image with exit code $LASTEXITCODE"
    }

    $targetDir = Join-Path $repoRoot 'target\thumbv7em-none-eabihf\release'
    $outDir = Join-Path $repoRoot 'target\firmware'

    # Clear stale build outputs so only the current firmware images remain.
    if (Test-Path -LiteralPath $outDir) {
        Remove-Item -Recurse -Force -LiteralPath $outDir
    }
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null

    foreach ($name in $images) {
        $elf = Join-Path $outDir "$name.elf"
        $bin = Join-Path $outDir "$name.bin"

        Copy-Item -Force -LiteralPath (Join-Path $targetDir $name) -Destination $elf
        & $objcopy -O binary $elf $bin
        if ($LASTEXITCODE -ne 0) { throw "llvm-objcopy -O binary failed for $name" }

        Write-Host ""
        Write-Host "===== QEMU MPS2 AN386: $name ====="
        & $llvmSize -A -x $elf
        if ($LASTEXITCODE -ne 0) { throw "llvm-size failed for $name" }
        & $verify -Elf $elf -Bin $bin
        if ($LASTEXITCODE -ne 0) { throw "image verification failed for $name" }

        $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $bin).Hash.ToLowerInvariant()
        Write-Host ("SHA256 {0}.bin {1}" -f $name, $hash)
    }

    Write-Host ""
    Write-Host "QEMU firmware images (run the .elf files):"
    foreach ($name in $images) {
        Write-Host ("  {0}.elf" -f $name)
    }
    Write-Host "Inspection binary only  : *.bin next to the ELFs"
}
finally {
    Pop-Location
}
