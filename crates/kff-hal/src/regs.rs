//! Minimal, zero-bloat STM32F405RGT6 and Cortex-M4F MMIO register definitions.
//!
//! Register addresses verified against ST RM0090 and ARMv7-M Architecture Reference Manual.

use core::ptr::{read_volatile, write_volatile};

#[inline(always)]
pub unsafe fn read_reg(addr: u32) -> u32 {
    read_volatile(addr as *const u32)
}

#[inline(always)]
pub unsafe fn write_reg(addr: u32, val: u32) {
    write_volatile(addr as *mut u32, val);
}

#[inline(always)]
pub unsafe fn modify_reg(addr: u32, clear_mask: u32, set_mask: u32) {
    let cur = read_reg(addr);
    write_reg(addr, (cur & !clear_mask) | set_mask);
}

#[inline(always)]
pub fn dsb() {
    #[cfg(target_arch = "arm")]
    unsafe {
        core::arch::asm!("dsb sy", options(nostack, preserves_flags));
    }
}

#[inline(always)]
pub fn isb() {
    #[cfg(target_arch = "arm")]
    unsafe {
        core::arch::asm!("isb sy", options(nostack, preserves_flags));
    }
}

#[inline(always)]
pub fn nop() {
    #[cfg(target_arch = "arm")]
    unsafe {
        core::arch::asm!("nop", options(nomem, nostack, preserves_flags));
    }
}

/// Cortex-M4F System Control Space registers.
pub mod scs {
    pub const SYSTICK_CTRL: u32 = 0xE000_E010;
    pub const SYSTICK_LOAD: u32 = 0xE000_E014;
    pub const SYSTICK_VAL: u32 = 0xE000_E018;

    pub const SYSTICK_CTRL_ENABLE: u32 = 1 << 0;
    pub const SYSTICK_CTRL_COUNTFLAG: u32 = 1 << 16;

    pub const SCB_VTOR: u32 = 0xE000_ED08;
    pub const COREDEBUG_DEMCR: u32 = 0xE000_EDFC;
    pub const COREDEBUG_DEMCR_TRCENA: u32 = 1 << 24;

    pub const FPU_FPCCR: u32 = 0xE000_EF34;
    pub const FPU_FPCCR_LSPEN: u32 = 1 << 30;
    pub const FPU_FPCCR_ASPEN: u32 = 1 << 31;

    pub const DWT_CTRL: u32 = 0xE000_1000;
    pub const DWT_CYCCNT: u32 = 0xE000_1004;
    pub const DWT_CTRL_CYCCNTENA: u32 = 1 << 0;
}

/// STM32F405 RCC registers (`0x4002_3800`).
pub mod rcc {
    pub const BASE: u32 = 0x4002_3800;
    pub const CR: u32 = BASE + 0x00;
    pub const PLLCFGR: u32 = BASE + 0x04;
    pub const CFGR: u32 = BASE + 0x08;
    pub const AHB1ENR: u32 = BASE + 0x30;
    pub const APB1ENR: u32 = BASE + 0x40;
    pub const APB2ENR: u32 = BASE + 0x44;

    pub const CR_HSEON: u32 = 1 << 16;
    pub const CR_HSERDY: u32 = 1 << 17;
    pub const CR_PLLON: u32 = 1 << 24;
    pub const CR_PLLRDY: u32 = 1 << 25;

    pub const PLLCFGR_PLLSRC_HSE: u32 = 1 << 22;

    pub const CFGR_SW_MASK: u32 = 0x3;
    pub const CFGR_SW_PLL: u32 = 0x2;
    pub const CFGR_SWS_MASK: u32 = 0x3 << 2;
    pub const CFGR_SWS_PLL: u32 = 0x2 << 2;
    pub const CFGR_PPRE1_DIV4: u32 = 0x5 << 10;
    pub const CFGR_PPRE2_DIV2: u32 = 0x4 << 13;

    pub const AHB1ENR_GPIOAEN: u32 = 1 << 0;
    pub const AHB1ENR_GPIOBEN: u32 = 1 << 1;
    pub const AHB1ENR_GPIOCEN: u32 = 1 << 2;
    pub const AHB1ENR_GPIODEN: u32 = 1 << 3;
    pub const AHB1ENR_CRCEN: u32 = 1 << 12;

    pub const APB1ENR_PWREN: u32 = 1 << 28;
    pub const APB2ENR_SYSCFGEN: u32 = 1 << 14;
}

/// STM32F405 PWR registers (`0x4000_7000`).
pub mod pwr {
    pub const BASE: u32 = 0x4000_7000;
    pub const CR: u32 = BASE + 0x00;
    pub const CR_VOS_SCALE1: u32 = 1 << 14;
}

/// STM32F405 Flash interface registers (`0x4002_3C00`).
pub mod flash {
    pub const BASE: u32 = 0x4002_3C00;
    pub const ACR: u32 = BASE + 0x00;
    pub const ACR_LATENCY_5WS: u32 = 5;
    pub const ACR_PRFTEN: u32 = 1 << 8;
    pub const ACR_ICEN: u32 = 1 << 9;
    pub const ACR_DCEN: u32 = 1 << 10;
}

/// STM32F405 SYSCFG registers (`0x4001_3800`).
pub mod syscfg {
    pub const BASE: u32 = 0x4001_3800;
    pub const MEMRMP: u32 = BASE + 0x00;
    pub const MEMRMP_SRAM1: u32 = 0x03;
}

/// STM32F405 GPIO port registers.
pub mod gpio {
    pub const GPIOA_BASE: u32 = 0x4002_0000;
    pub const GPIOB_BASE: u32 = 0x4002_0400;
    pub const GPIOC_BASE: u32 = 0x4002_0800;
    pub const GPIOD_BASE: u32 = 0x4002_0C00;

    pub const MODER: u32 = 0x00;
    pub const OTYPER: u32 = 0x04;
    pub const OSPEEDR: u32 = 0x08;
    pub const PUPDR: u32 = 0x0C;
    pub const IDR: u32 = 0x10;
    pub const ODR: u32 = 0x14;
    pub const BSRR: u32 = 0x18;
}
