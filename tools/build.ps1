[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path $PSScriptRoot 'common.ps1')
$repoRoot = Get-RepoRoot
$llvmBin = Get-LlvmBin
$objcopy = Join-Path $llvmBin 'llvm-objcopy'
$llvmSize = Join-Path $llvmBin 'llvm-size'
$verify = Join-Path $repoRoot 'tests\verify_image.ps1'

Push-Location $repoRoot
try {
    # Build the single QEMU firmware image.
    & cargo build --release --locked --target thumbv7em-none-eabihf -p qemu-m3 --features firmware
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build failed with exit code $LASTEXITCODE"
    }

    $targetDir = Join-Path $repoRoot 'target\thumbv7em-none-eabihf\release'
    $outDir = Join-Path $repoRoot 'target\firmware'

    # Clear stale build outputs so only the current firmware remains.
    if (Test-Path -LiteralPath $outDir) {
        Remove-Item -Recurse -Force -LiteralPath $outDir
    }
    New-Item -ItemType Directory -Force -Path $outDir | Out-Null

    $name = 'qemu-m3'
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

    Write-Host ""
    Write-Host "QEMU firmware (run this): $elf"
    Write-Host "Inspection binary only  : $bin"
}
finally {
    Pop-Location
}
