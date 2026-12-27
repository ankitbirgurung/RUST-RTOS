[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Elf,

    [Parameter(Mandatory = $true)]
    [string]$Bin,

    [string]$ExpectedStackTop = '0x20400000'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

. (Join-Path (Split-Path -Parent $PSScriptRoot) 'tools\common.ps1')
$llvmBin = Get-LlvmBin
$objdump = Join-Path $llvmBin 'llvm-objdump'

# QEMU MPS2 AN386 memory map and vector table size. These are explicit data
# rather than inferred from the ELF, so a wrong memory.x or a stray address
# outside the MPS2 map fails verification.
$platform = 'mps2-an386'
$flashBase = [uint64]0x00000000
$flashSize = [uint64]0x00400000   # 4 MiB ZBT SSRAM1 at address 0
$ramBase = [uint64]0x20000000
$ramSize = [uint64]0x00400000     # 4 MiB ZBT SSRAM2&3
$externalIrqs = 32                # MPS2 AN386 has 32 external IRQ lines
$vectorTableSize = [uint64]0x00c0 # (16 + 32) * 4
$vectorCount = 16 + $externalIrqs
$flashName = 'ZBT SSRAM1 (4 MiB at 0x00000000)'
$ramName = 'ZBT SSRAM2&3 (4 MiB at 0x20000000)'
$expectedSp = [Convert]::ToUInt32($ExpectedStackTop, 16)

if (-not (Test-Path -LiteralPath $Elf)) { throw "ELF not found: $Elf" }
if (-not (Test-Path -LiteralPath $Bin)) { throw "BIN not found: $Bin" }

function Assert-True {
    param([bool]$Condition, [string]$Message)
    if (-not $Condition) { throw "FAIL: $Message" }
}

# --- Binary image: vector table and flash size -------------------------------

$bytes = [System.IO.File]::ReadAllBytes((Resolve-Path -LiteralPath $Bin))
Assert-True ($bytes.Length -ge 8) "binary is too small to contain a vector table"

$initialSp = [BitConverter]::ToUInt32($bytes, 0)
$resetVector = [BitConverter]::ToUInt32($bytes, 4)
$hardFaultVector = [BitConverter]::ToUInt32($bytes, 12)

Assert-True ($initialSp -eq $expectedSp) ("initial SP is 0x{0:X8}, expected 0x{1:X8}" -f $initialSp, $expectedSp)
Assert-True (($resetVector -band 1) -eq 1) ("reset vector 0x{0:X8} is not a Thumb address" -f $resetVector)
Assert-True ($resetVector -ge $flashBase -and $resetVector -lt ($flashBase + $flashSize)) ("reset vector 0x{0:X8} is outside {1}" -f $resetVector, $flashName)
Assert-True (($hardFaultVector -band 1) -eq 1) ("HardFault vector 0x{0:X8} is not a Thumb address" -f $hardFaultVector)
Assert-True ($hardFaultVector -ge $flashBase -and $hardFaultVector -lt ($flashBase + $flashSize)) ("HardFault vector 0x{0:X8} is outside {1}" -f $hardFaultVector, $flashName)

Assert-True ([uint64]$bytes.Length -ge $vectorTableSize) ("binary is smaller than the {0} vector table (0x{1:X} bytes)" -f $platform, $vectorTableSize)
Assert-True ([uint64]$bytes.Length -le $flashSize) ("binary size {0} exceeds {1}" -f $bytes.Length, $flashName)

# Core exception entries that must never be zero in a valid image.
foreach ($index in @(1, 2, 3, 4, 5, 6, 11, 12, 14, 15)) {
    $entry = [BitConverter]::ToUInt32($bytes, $index * 4)
    Assert-True (($entry -band 1) -eq 1) ("vector {0} is not a valid Thumb handler: 0x{1:X8}" -f $index, $entry)
    Assert-True ($entry -ge $flashBase -and $entry -lt ($flashBase + $flashSize)) ("vector {0} points outside {1}: 0x{2:X8}" -f $index, $flashName, $entry)
}

# Every non-reserved vector must point into the code region with the Thumb bit
# set. Reserved entries emitted as zero by cortex-m-rt are allowed.
for ($i = 1; $i -lt $vectorCount; $i++) {
    $entry = [BitConverter]::ToUInt32($bytes, $i * 4)
    if ($entry -eq 0) { continue }
    Assert-True (($entry -band 1) -eq 1) ("vector {0} is not a Thumb address: 0x{1:X8}" -f $i, $entry)
    Assert-True ($entry -ge $flashBase -and $entry -lt ($flashBase + $flashSize)) ("vector {0} points outside {1}: 0x{2:X8}" -f $i, $flashName, $entry)
}

# --- ELF sections -------------------------------------------------------------

$sectionRows = @()
# llvm-objdump -h prints `Idx Name Size VMA LMA Type`. Older LLVM versions omit
# the LMA column; both layouts are accepted, and LMA falls back to VMA.
$sectionPatternWithLma = '^\s*\d+\s+(\.\S+)\s+([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+(\S+)\s*$'
$sectionPatternNoLma = '^\s*\d+\s+(\.\S+)\s+([0-9a-fA-F]+)\s+([0-9a-fA-F]+)\s+(\S+)\s*$'
foreach ($line in (& $objdump -h $Elf)) {
    if ($line -match $sectionPatternWithLma) {
        $sectionRows += [pscustomobject]@{
            Name = $Matches[1]
            Size = [Convert]::ToUInt64($Matches[2], 16)
            Vma  = [Convert]::ToUInt64($Matches[3], 16)
            Lma  = [Convert]::ToUInt64($Matches[4], 16)
            Type = $Matches[5]
        }
    } elseif ($line -match $sectionPatternNoLma) {
        $vma = [Convert]::ToUInt64($Matches[3], 16)
        $sectionRows += [pscustomobject]@{
            Name = $Matches[1]
            Size = [Convert]::ToUInt64($Matches[2], 16)
            Vma  = $vma
            Lma  = $vma
            Type = $Matches[4]
        }
    }
}
Assert-True ($sectionRows.Count -gt 0) "could not parse section headers from $Elf"

$vectorSection = $sectionRows | Where-Object { $_.Name -eq '.vector_table' }
Assert-True ($null -ne $vectorSection) "ELF has no .vector_table section"
Assert-True ($vectorSection.Vma -eq $flashBase) (".vector_table starts at 0x{0:X8}, expected 0x{1:X8}" -f $vectorSection.Vma, $flashBase)
Assert-True ($vectorSection.Size -eq $vectorTableSize) (".vector_table is 0x{0:X} bytes, expected 0x{1:X} for {2}" -f $vectorSection.Size, $vectorTableSize, $platform)

$flashSections = @('.vector_table', '.text', '.rodata', '.gnu.sgstubs')
$ramSections = @('.data', '.bss', '.uninit')
$maxFlashEnd = $flashBase

foreach ($row in $sectionRows) {
    if ($row.Name -in $flashSections) {
        Assert-True ($row.Vma -ge $flashBase -and ($row.Vma + $row.Size) -le ($flashBase + $flashSize)) ("{0} lies outside {1}: VMA=0x{2:X8} size=0x{3:X}" -f $row.Name, $flashName, $row.Vma, $row.Size)
        # Empty sections (for example .gnu.sgstubs) do not add bytes to the flat
        # binary, but still must lie inside the code region.
        if ($row.Size -gt 0 -and ($row.Vma + $row.Size) -gt $maxFlashEnd) { $maxFlashEnd = $row.Vma + $row.Size }
    } elseif ($row.Name -in $ramSections) {
        Assert-True ($row.Vma -ge $ramBase -and ($row.Vma + $row.Size) -le ($ramBase + $ramSize)) ("{0} lies outside {1}: VMA=0x{2:X8} size=0x{3:X}" -f $row.Name, $ramName, $row.Vma, $row.Size)
        # Initialized .data is stored at its load address in the code region
        # and copied to RAM by the startup code, so it extends the flat binary.
        if ($row.Name -eq '.data' -and $row.Size -gt 0) {
            Assert-True ($row.Lma -ge $flashBase -and ($row.Lma + $row.Size) -le ($flashBase + $flashSize)) ("{0} load address lies outside {1}: LMA=0x{2:X8} size=0x{3:X}" -f $row.Name, $flashName, $row.Lma, $row.Size)
            if (($row.Lma + $row.Size) -gt $maxFlashEnd) { $maxFlashEnd = $row.Lma + $row.Size }
        }
    }
}

$expectedBinSize = [uint64]($maxFlashEnd - $flashBase)
Assert-True ([uint64]$bytes.Length -eq $expectedBinSize) ("binary is {0} bytes but non-empty ELF code-region sections span {1} bytes" -f $bytes.Length, $expectedBinSize)

$dataSize = [uint64]0
$bssSize = [uint64]0
$uninitSize = [uint64]0
foreach ($row in $sectionRows) {
    switch ($row.Name) {
        '.data'   { $dataSize = $row.Size }
        '.bss'    { $bssSize = $row.Size }
        '.uninit' { $uninitSize = $row.Size }
    }
}

$ramUsed = $dataSize + $bssSize + $uninitSize

Write-Host ("PASS [{0}] vector table: SP=0x{1:X8} Reset=0x{2:X8} HardFault=0x{3:X8} entries={4}" -f $platform, $initialSp, $resetVector, $hardFaultVector, $vectorCount)
Write-Host ("PASS [{0}] flash image: {1} bytes (0x{1:X}); {2} bytes free of {3}" -f $platform, $bytes.Length, ($flashSize - [uint64]$bytes.Length), $flashSize)
Write-Host ("PASS [{0}] static RAM sections: .data={1} .bss={2} .uninit={3} total={4} bytes; {5} bytes free of {6} (before stack use)" -f $platform, $dataSize, $bssSize, $uninitSize, $ramUsed, ($ramSize - $ramUsed), $ramSize)
Write-Host ("PASS [{0}] ELF section bounds" -f $platform)
