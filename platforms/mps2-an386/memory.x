/*
 * QEMU ARM MPS2 AN386 (Cortex-M4) memory layout.
 *
 * Sources:
 *   - QEMU docs/system/arm/mps2.rst
 *   - QEMU hw/arm/mps2.c (AN385/AN386/AN500/AN511 memory map)
 *
 * ZBT SSRAM1: 4 MiB at 0x0000_0000. QEMU loads the `-kernel` ELF image here
 *             and the Cortex-M4 fetches its reset vector and initial SP from
 *             address 0, so the vector table and code live in this region.
 * ZBT SSRAM2&3: 4 MiB at 0x2000_0000, used for .data, .bss, and the stack.
 *
 * This layout is specific to the QEMU MPS2 platform. It is not an STM32
 * layout and must not be combined with STM32 PAC code.
 */
MEMORY
{
  FLASH : ORIGIN = 0x00000000, LENGTH = 4M
  RAM   : ORIGIN = 0x20000000, LENGTH = 4M
}
