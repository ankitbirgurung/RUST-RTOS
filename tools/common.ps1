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
