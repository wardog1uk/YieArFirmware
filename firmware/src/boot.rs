//! Bare-metal STM32F405RGT6 startup, SRAM1 code copy/remap, and 98-entry vector table.

use core::arch::naked_asm;
use kff_hal::regs::irq;

#[repr(C)]
#[derive(Clone, Copy)]
pub union Vector {
    pub handler: unsafe extern "C" fn(),
    pub reset: unsafe extern "C" fn() -> !,
    pub reserved: u32,
}

extern "C" {
    static _estack: u32;
    fn kff_main() -> !;
    fn EXTI4_IRQHandler();
}

/// Default trap for unhandled exceptions/interrupts.
#[no_mangle]
pub unsafe extern "C" fn Default_Handler() {
    loop {
        kff_hal::regs::nop();
    }
}

/// Bare-metal reset entrypoint.
///
/// 1. Sets Main Stack Pointer to `_estack` (`0x1001_0000`, top of CCMRAM).
/// 2. Copies the 48 KB firmware image from Flash (`0x0800_0000`) to SRAM1 (`0x2000_0000`).
/// 3. Enables `SYSCFG` clock in `RCC->APB2ENR` and writes `SYSCFG->MEMRMP = 3`
///    to alias SRAM1 at `0x0000_0000` (with `dsb`/`isb` barriers).
/// 4. Copies `.data` initializers into `CCMRAM_SYS` and zeroes `.bss`.
/// 5. Transfers control to `kff_main()`.
#[no_mangle]
#[link_section = ".text.Reset_Handler"]
#[unsafe(naked)]
pub unsafe extern "C" fn Reset_Handler() -> ! {
    naked_asm!(
        // 1. Initialize MSP to top of CCMRAM
        "ldr sp, =_estack",

        // 2. Copy 48 KB firmware from Flash (0x0800_0000) to SRAM1 (0x2000_0000)
        "ldr r0, =0x20000000",
        "ldr r1, =0x0000C000",
        "ldr r2, =0x08000000",
        "movs r3, #0",
        "b 2f",
        "1:",
        "ldr r4, [r2, r3]",
        "str r4, [r0, r3]",
        "adds r3, r3, #4",
        "2:",
        "cmp r3, r1",
        "bcc 1b",

        // 3. Enable SYSCFG peripheral clock (RCC->APB2ENR |= bit 14) with read-back per Errata 2.1.13
        "ldr r0, =0x40023844",
        "ldr r1, [r0]",
        "orr r1, r1, #0x4000",
        "str r1, [r0]",
        "ldr r1, [r0]",
        "dsb sy",

        // Remap SRAM1 to 0x0000_0000 (SYSCFG->MEMRMP = 0x03) for zero-wait-state execution
        // and safe self-flashing of Flash Sectors 0..=3.
        "ldr r0, =0x40013800",
        "movs r1, #3",
        "str r1, [r0]",
        "dsb sy",
        "isb sy",

        // 4. Copy .data initializers from remapped SRAM1 (_sidata) to CCMRAM_SYS (_sdata.._edata)
        "ldr r0, =_sdata",
        "ldr r1, =_edata",
        "ldr r2, =_sidata",
        "movs r3, #0",
        "b 4f",
        "3:",
        "ldr r4, [r2, r3]",
        "str r4, [r0, r3]",
        "adds r3, r3, #4",
        "4:",
        "adds r4, r0, r3",
        "cmp r4, r1",
        "bcc 3b",

        // 5. Zero .bss in CCMRAM_SYS (_sbss.._ebss)
        "ldr r0, =_sbss",
        "ldr r1, =_ebss",
        "movs r2, #0",
        "b 6f",
        "5:",
        "str r2, [r0]",
        "adds r0, r0, #4",
        "6:",
        "cmp r0, r1",
        "bcc 5b",

        // 6. Jump to Rust main
        "bl {main}",
        "7:",
        "b 7b",
        main = sym kff_main,
    );
}

const DEF: Vector = Vector {
    handler: Default_Handler,
};
const ZERO: Vector = Vector { reserved: 0 };

/// Complete 98-entry STM32F405xx vector table (16 Cortex-M4 exceptions + 82 IRQs = 392 bytes).
///
/// After SRAM1 remap (`SYSCFG->MEMRMP = 3`), this table resides mutably at `0x0000_0000`
/// (`SCB->VTOR = 0x0000_0000`), enabling single-store dispatch swaps for `TIM1_CC_IRQn` (index 43).
#[used]
#[no_mangle]
#[link_section = ".isr_vector"]
pub static VECTOR_TABLE: [Vector; 98] = {
    let mut table = [DEF; 98];
    // Index 0: Initial Stack Pointer (_estack = 0x1001_0000)
    table[0] = Vector {
        reserved: kff_core::memory_map::ESTACK,
    };
    // Index 1: Reset_Handler
    table[1] = Vector {
        reset: Reset_Handler,
    };
    // Reserved Cortex-M4 exception slots (7..=10, 13)
    table[7] = ZERO;
    table[8] = ZERO;
    table[9] = ZERO;
    table[10] = ZERO;
    table[13] = ZERO;
    // Physical Menu button (PA4 -> EXTI4, index 26)
    table[irq::EXTI4_VEC_INDEX] = Vector {
        handler: EXTI4_IRQHandler,
    };
    // Reserved STM32F405 IRQ slots:
    // IRQ 61, 62 (indices 77, 78) and IRQ 78, 79 (indices 94, 95)
    table[77] = ZERO;
    table[78] = ZERO;
    table[94] = ZERO;
    table[95] = ZERO;
    table
};
