/*
 * Weak interrupt handler aliases for the QEMU MPS2 AN386 machine.
 *
 * The Cortex-M4 in the AN386 image has 32 external interrupt inputs. Only the
 * names that are verified against QEMU's hw/arm/mps2.c are given peripheral
 * names; the remaining inputs use generic IRQ<n> names rather than guessed
 * peripheral names.
 *
 * IRQ assignments used by NANO-RX drivers (verified in hw/arm/mps2.c):
 *   0 UART0RX, 1 UART0TX, 2 UART1RX, 3 UART1TX, 4 UART2RX, 5 UART2TX
 *   8 TIMER0, 9 TIMER1, 10 DUALTIMER, 11 SPI0, 12 UARTOVF, 13 ETHERNET
 *   18 UART3RX, 19 UART3TX, 20 UART4RX, 21 UART4TX, 24 SPI1
 *
 * The matching __INTERRUPTS table lives in src/vectors.rs.
 */
PROVIDE(UART0RX = DefaultHandler);
PROVIDE(UART0TX = DefaultHandler);
PROVIDE(UART1RX = DefaultHandler);
PROVIDE(UART1TX = DefaultHandler);
PROVIDE(UART2RX = DefaultHandler);
PROVIDE(UART2TX = DefaultHandler);
PROVIDE(IRQ6 = DefaultHandler);
PROVIDE(IRQ7 = DefaultHandler);
PROVIDE(TIMER0 = DefaultHandler);
PROVIDE(TIMER1 = DefaultHandler);
PROVIDE(DUALTIMER = DefaultHandler);
PROVIDE(SPI0 = DefaultHandler);
PROVIDE(UARTOVF = DefaultHandler);
PROVIDE(ETHERNET = DefaultHandler);
PROVIDE(IRQ14 = DefaultHandler);
PROVIDE(IRQ15 = DefaultHandler);
PROVIDE(IRQ16 = DefaultHandler);
PROVIDE(IRQ17 = DefaultHandler);
PROVIDE(UART3RX = DefaultHandler);
PROVIDE(UART3TX = DefaultHandler);
PROVIDE(UART4RX = DefaultHandler);
PROVIDE(UART4TX = DefaultHandler);
PROVIDE(IRQ22 = DefaultHandler);
PROVIDE(IRQ23 = DefaultHandler);
PROVIDE(SPI1 = DefaultHandler);
PROVIDE(IRQ25 = DefaultHandler);
PROVIDE(IRQ26 = DefaultHandler);
PROVIDE(IRQ27 = DefaultHandler);
PROVIDE(IRQ28 = DefaultHandler);
PROVIDE(IRQ29 = DefaultHandler);
PROVIDE(IRQ30 = DefaultHandler);
PROVIDE(IRQ31 = DefaultHandler);
