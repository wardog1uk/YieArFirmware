//! Minimal, zero-bloat STM32F405RGT6 and Cortex-M4F MMIO register definitions.
//!
//! Register addresses verified against ST RM0090 and ARMv7-M Architecture Reference Manual.

use core::ptr::{read_volatile, write_volatile};

/// Performs a volatile 32-bit MMIO read from `addr`.
///
/// # Safety
/// `addr` must be a valid, 4-byte aligned MMIO or memory address accessible in the current state.
#[inline(always)]
pub unsafe fn read_reg(addr: u32) -> u32 {
    read_volatile(addr as *const u32)
}

/// Performs a volatile 32-bit MMIO write to `addr`.
///
/// # Safety
/// `addr` must be a valid, 4-byte aligned writable MMIO or memory address, and `val` must not
/// violate hardware or memory invariants.
#[inline(always)]
pub unsafe fn write_reg(addr: u32, val: u32) {
    write_volatile(addr as *mut u32, val);
}

/// Performs a volatile 16-bit MMIO write to `addr`.
///
/// # Safety
/// `addr` must be a valid, 2-byte aligned writable MMIO or memory address.
#[inline(always)]
pub unsafe fn write_reg16(addr: u32, val: u16) {
    write_volatile(addr as *mut u16, val);
}

/// Performs a volatile 8-bit MMIO write to `addr`.
///
/// # Safety
/// `addr` must be a valid writable MMIO or memory address.
#[inline(always)]
pub unsafe fn write_reg8(addr: u32, val: u8) {
    write_volatile(addr as *mut u8, val);
}

/// Performs a non-atomic read-modify-write on a 32-bit MMIO register at `addr`.
///
/// # Safety
/// `addr` must be a valid, 4-byte aligned read/write MMIO register and must not be concurrently
/// modified by an unmasked interrupt handler.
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

/// Reads the Cortex-M `PRIMASK` register (`bit 0 == 1` when interrupts are masked).
#[inline(always)]
pub fn read_primask() -> u32 {
    #[cfg(target_arch = "arm")]
    unsafe {
        let val: u32;
        core::arch::asm!(
            "mrs {0}, primask",
            out(reg) val,
            options(nomem, nostack, preserves_flags)
        );
        val
    }
    #[cfg(not(target_arch = "arm"))]
    {
        0
    }
}

/// Masks configurable-priority interrupts (`PRIMASK = 1`).
///
/// # Safety
/// Caller must ensure masking IRQs does not violate timing-critical hardware contracts
/// (e.g., active C64 bus servicing) and re-enables them when appropriate.
#[inline(always)]
pub unsafe fn disable_irq() {
    #[cfg(target_arch = "arm")]
    core::arch::asm!("cpsid i", options(nomem, nostack, preserves_flags));
}

/// Unmasks configurable-priority interrupts (`PRIMASK = 0`).
///
/// # Safety
/// All enabled interrupt handlers and shared state they touch must be fully initialized.
#[inline(always)]
pub unsafe fn enable_irq() {
    #[cfg(target_arch = "arm")]
    core::arch::asm!("cpsie i", options(nomem, nostack, preserves_flags));
}

/// Cortex-M4F System Control Space, NVIC, and DWT registers.
pub mod scs {
    pub const SYSTICK_CTRL: u32 = 0xE000_E010;
    pub const SYSTICK_LOAD: u32 = 0xE000_E014;
    pub const SYSTICK_VAL: u32 = 0xE000_E018;

    pub const SYSTICK_CTRL_ENABLE: u32 = 1 << 0;
    pub const SYSTICK_CTRL_COUNTFLAG: u32 = 1 << 16;

    pub const NVIC_ISER0: u32 = 0xE000_E100;
    pub const NVIC_ICPR0: u32 = 0xE000_E280;
    pub const NVIC_IPR_BASE: u32 = 0xE000_E400;

    pub const SCB_VTOR: u32 = 0xE000_ED08;
    pub const SCB_AIRCR: u32 = 0xE000_ED0C;
    pub const SCB_AIRCR_SYSRESETREQ: u32 = 0x05FA_0004;

    pub const COREDEBUG_DEMCR: u32 = 0xE000_EDFC;
    pub const COREDEBUG_DEMCR_TRCENA: u32 = 1 << 24;

    pub const FPU_FPCCR: u32 = 0xE000_EF34;
    pub const FPU_FPCCR_LSPEN: u32 = 1 << 30;
    pub const FPU_FPCCR_ASPEN: u32 = 1 << 31;

    pub const DWT_CTRL: u32 = 0xE000_1000;
    pub const DWT_CYCCNT: u32 = 0xE000_1004;
    pub const DWT_COMP0: u32 = 0xE000_1020;
    pub const DWT_COMP1: u32 = 0xE000_1030;
    pub const DWT_COMP2: u32 = 0xE000_1040;
    pub const DWT_CTRL_CYCCNTENA: u32 = 1 << 0;
}

/// STM32F405 IRQ numbers (offset by +16 inside the Cortex-M4 vector table).
pub mod irq {
    pub const EXTI4_IRQN: u8 = 10;
    pub const TIM1_CC_IRQN: u8 = 27;

    pub const EXTI4_VEC_INDEX: usize = 16 + EXTI4_IRQN as usize;
    pub const TIM1_CC_VEC_INDEX: usize = 16 + TIM1_CC_IRQN as usize;

    /// Sets NVIC priority (`0..=15`, shifted into upper 4 bits per STM32F4 implementation).
    ///
    /// # Safety
    /// `irqn` must be a valid STM32F405 external IRQ number (`0..=81`).
    #[inline]
    pub unsafe fn set_priority(irqn: u8, priority_0_to_15: u8) {
        super::write_reg8(super::scs::NVIC_IPR_BASE + irqn as u32, priority_0_to_15 << 4);
    }

    /// Enables an NVIC external interrupt (`0..=81`).
    ///
    /// # Safety
    /// `irqn` must be a valid STM32F405 external IRQ number (`0..=81`) and its vector table
    /// handler must be installed and ready.
    #[inline]
    pub unsafe fn enable(irqn: u8) {
        let reg = super::scs::NVIC_ISER0 + 4 * ((irqn / 32) as u32);
        super::write_reg(reg, 1u32 << (irqn % 32));
    }

    /// Clears a pending NVIC external interrupt (`0..=81`).
    ///
    /// # Safety
    /// `irqn` must be a valid STM32F405 external IRQ number (`0..=81`).
    #[inline]
    pub unsafe fn clear_pending(irqn: u8) {
        let reg = super::scs::NVIC_ICPR0 + 4 * ((irqn / 32) as u32);
        super::write_reg(reg, 1u32 << (irqn % 32));
    }
}

/// Requests a Cortex-M4 system reset via `SCB->AIRCR`.
pub fn system_reset() -> ! {
    unsafe {
        dsb();
        write_reg(scs::SCB_AIRCR, scs::SCB_AIRCR_SYSRESETREQ);
        dsb();
    }
    loop {
        nop();
    }
}

/// STM32F405 RCC registers (`0x4002_3800`).
pub mod rcc {
    pub const BASE: u32 = 0x4002_3800;
    pub const CR: u32 = BASE;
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
    pub const CFGR_HPRE_MASK: u32 = 0xF << 4;
    pub const CFGR_PPRE1_MASK: u32 = 0x7 << 10;
    pub const CFGR_PPRE1_DIV4: u32 = 0x5 << 10;
    pub const CFGR_PPRE2_MASK: u32 = 0x7 << 13;
    pub const CFGR_PPRE2_DIV2: u32 = 0x4 << 13;

    pub const AHB1ENR_GPIOAEN: u32 = 1 << 0;
    pub const AHB1ENR_GPIOBEN: u32 = 1 << 1;
    pub const AHB1ENR_GPIOCEN: u32 = 1 << 2;
    pub const AHB1ENR_GPIODEN: u32 = 1 << 3;
    pub const AHB1ENR_CRCEN: u32 = 1 << 12;

    pub const APB1ENR_PWREN: u32 = 1 << 28;
    pub const APB2ENR_TIM1EN: u32 = 1 << 0;
    pub const APB2ENR_SYSCFGEN: u32 = 1 << 14;
}

/// STM32F405 PWR registers (`0x4000_7000`).
pub mod pwr {
    pub const BASE: u32 = 0x4000_7000;
    pub const CR: u32 = BASE;
    pub const CR_VOS_SCALE1: u32 = 1 << 14;
}

/// STM32F405 Flash interface registers (`0x4002_3C00`).
pub mod flash {
    pub const BASE: u32 = 0x4002_3C00;
    pub const ACR: u32 = BASE;
    pub const ACR_LATENCY_MASK: u32 = 0x7;
    pub const ACR_LATENCY_5WS: u32 = 5;
    pub const ACR_PRFTEN: u32 = 1 << 8;
    pub const ACR_ICEN: u32 = 1 << 9;
    pub const ACR_DCEN: u32 = 1 << 10;
}

/// STM32F405 SYSCFG registers (`0x4001_3800`).
pub mod syscfg {
    pub const BASE: u32 = 0x4001_3800;
    pub const MEMRMP: u32 = BASE;
    pub const EXTICR2: u32 = BASE + 0x0C;
    pub const MEMRMP_SRAM1: u32 = 0x03;
}

/// STM32F405 EXTI registers (`0x4001_3C00`).
pub mod exti {
    pub const BASE: u32 = 0x4001_3C00;
    pub const IMR: u32 = BASE;
    pub const RTSR: u32 = BASE + 0x08;
    pub const FTSR: u32 = BASE + 0x0C;
    pub const PR: u32 = BASE + 0x14;

    pub const LINE4: u32 = 1 << 4;
}

/// STM32F405 TIM1 advanced timer registers (`0x4001_0000`, 168 MHz clock).
pub mod tim1 {
    pub const BASE: u32 = 0x4001_0000;
    pub const CR1: u32 = BASE;
    pub const SMCR: u32 = BASE + 0x08;
    pub const DIER: u32 = BASE + 0x0C;
    pub const SR: u32 = BASE + 0x10;
    pub const CCMR1: u32 = BASE + 0x18;
    pub const CCMR2: u32 = BASE + 0x1C;
    pub const CCER: u32 = BASE + 0x20;
    pub const CNT: u32 = BASE + 0x24;
    pub const PSC: u32 = BASE + 0x28;
    pub const CCR1: u32 = BASE + 0x34;
    pub const CCR2: u32 = BASE + 0x38;
    pub const CCR3: u32 = BASE + 0x3C;
    pub const CCR4: u32 = BASE + 0x40;

    pub const CR1_CEN: u32 = 1 << 0;
    pub const SMCR_SMS_RESET: u32 = 0b100;
    pub const SMCR_TS_TI1FP1: u32 = 0b101 << 4;
    pub const DIER_CC3IE: u32 = 1 << 3;
    pub const SR_CC1IF: u32 = 1 << 1;
    pub const SR_CC3IF: u32 = 1 << 3;
    pub const CCMR1_CC1S_TI1: u32 = 0b01;
    pub const CCMR1_CC2S_TI1: u32 = 0b10 << 8;
    pub const CCMR2_OC3M_ACTIVE: u32 = 0b001 << 4;
    pub const CCER_CC1E: u32 = 1 << 0;
    pub const CCER_CC1P: u32 = 1 << 1;
    pub const CCER_CC2E: u32 = 1 << 4;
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
    pub const AFRL: u32 = 0x20;
    pub const AFRH: u32 = 0x24;
}
