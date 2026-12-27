Set-StrictMode -Version Latest

function Get-RepoRoot {
    return (Split-Path -Parent $PSScriptRoot)
}

function Get-LlvmBin {
    $sysroot = (& rustc --print sysroot).Trim()
    if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($sysroot)) {
        throw "Could not locate the Rust sysroot with 'rustc --print sysroot'."
    }

    $hostLine = (& rustc -vV | Select-String -Pattern '^host: ').Line
    if (-not $hostLine) {
        throw "Could not determine the host triple from 'rustc -vV'."
    }
    $hostTriple = ($hostLine -split '\s+')[1]
    $llvmBin = Join-Path $sysroot "lib\rustlib\$hostTriple\bin"

    foreach ($tool in @('llvm-objcopy', 'llvm-size', 'llvm-objdump')) {
        $found = $false
        foreach ($candidate in @((Join-Path $llvmBin $tool), (Join-Path $llvmBin "$tool.exe"))) {
            if (Test-Path -LiteralPath $candidate) {
                $found = $true
                break
            }
        }
        if (-not $found) {
            throw "Missing $tool under $llvmBin. Run 'rustup component add llvm-tools-preview'."
        }
    }

    return $llvmBin
}

function Get-ArmGccBin {
    $candidates = New-Object System.Collections.Generic.List[string]

    if (-not [string]::IsNullOrWhiteSpace($env:ARM_NONE_EABI_GCC)) {
        $candidates.Add((Split-Path -Parent $env:ARM_NONE_EABI_GCC))
    }

    $gccCommand = Get-Command 'arm-none-eabi-gcc' -ErrorAction SilentlyContinue
    if ($null -ne $gccCommand) {
        $candidates.Add((Split-Path -Parent $gccCommand.Source))
    }

    $programFilesRoots = @($env:ProgramFiles, ${env:ProgramFiles(x86)})
    foreach ($root in $programFilesRoots) {
        if ([string]::IsNullOrWhiteSpace($root)) { continue }
        $armRoot = Join-Path $root 'Arm'
        if (-not (Test-Path -LiteralPath $armRoot)) { continue }
        $found = Get-ChildItem -LiteralPath $armRoot -Recurse -Filter 'arm-none-eabi-gcc.exe' -ErrorAction SilentlyContinue |
            Sort-Object FullName -Descending |
            Select-Object -First 1
        if ($null -ne $found) {
            $candidates.Add((Split-Path -Parent $found.FullName))
        }
    }

    foreach ($bin in $candidates) {
        if ([string]::IsNullOrWhiteSpace($bin)) { continue }
        $gcc = Join-Path $bin 'arm-none-eabi-gcc.exe'
        $ar = Join-Path $bin 'arm-none-eabi-ar.exe'
        if ((Test-Path -LiteralPath $gcc) -and (Test-Path -LiteralPath $ar)) {
            return $bin
        }
    }

    throw "arm-none-eabi-gcc/arm-none-eabi-ar were not found. Install the Arm GNU Toolchain (16.2.Rel1) and add its bin directory to PATH, or set ARM_NONE_EABI_GCC and ARM_NONE_EABI_AR."
}
