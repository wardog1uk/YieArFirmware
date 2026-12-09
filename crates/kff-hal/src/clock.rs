//! STM32F405RGT6 168 MHz system clock, SysTick delay, FPU latency config, and DWT cycle counter.

use crate::regs::{dsb, flash, isb, modify_reg, pwr, rcc, read_reg, scs, write_reg};

/// External crystal oscillator frequency on KungFuFlash PCB (8 MHz).
pub const HSE_HZ: u32 = 8_000_000;

/// Target system clock (168 MHz = 8 MHz / 8 * 336 / 2).
pub const SYSCLK_HZ: u32 = 168_000_000;

/// SysTick runs at HCLK/8 = 21 MHz (21 ticks per microsecond).
const SYSTICK_TICKS_PER_US: u32 = (SYSCLK_HZ / 8) / 1_000_000;

/// Largest microsecond chunk fitting the 24-bit `SYST_RVR` reload register (`0x00FF_FFFF`).
const MAX_DELAY_US_CHUNK: u32 = 0x00FF_FFFF / SYSTICK_TICKS_PER_US;

const PLL_M: u32 = 8;
const PLL_N: u32 = 336;
const PLL_P: u32 = 2; // Encoded as (PLL_P / 2) - 1 = 0
const PLL_Q: u32 = 7; // 336 / 7 = 48 MHz for USB OTG FS & SDIO

/// Configures the STM32F405RGT6 for 168 MHz SYSCLK, 48 MHz USB/SDIO, 42 MHz APB1, 84 MHz APB2.
/// Also verifies `SCB->VTOR = 0x0000_0000` (pointing to remapped SRAM1 vector table),
/// disables FPU lazy stacking for minimum IRQ latency, and enables `DWT->CYCCNT` & `SysTick`.
pub fn configure_system_clocks() {
    unsafe {
        // Explicitly point VTOR at the SRAM1-remapped vector table at 0x0000_0000.
        write_reg(scs::SCB_VTOR, 0x0000_0000);
        dsb();
        isb();

        // Enable HSE and wait for oscillator stability.
        modify_reg(rcc::CR, 0, rcc::CR_HSEON);
        while (read_reg(rcc::CR) & rcc::CR_HSERDY) == 0 {}

        // Enable PWR clock (read-back per STM32F405 Errata 2.1.13) and select Voltage Scale 1.
        modify_reg(rcc::APB1ENR, 0, rcc::APB1ENR_PWREN);
        let _ = read_reg(rcc::APB1ENR);
        dsb();
        modify_reg(pwr::CR, 0, pwr::CR_VOS_SCALE1);

        // Configure AHB=/1 (168 MHz), APB1=/4 (42 MHz), APB2=/2 (84 MHz).
        modify_reg(
            rcc::CFGR,
            rcc::CFGR_HPRE_MASK | rcc::CFGR_PPRE1_MASK | rcc::CFGR_PPRE2_MASK,
            rcc::CFGR_PPRE1_DIV4 | rcc::CFGR_PPRE2_DIV2,
        );

        // Program PLL: VCO = 8 MHz / 8 * 336 = 336 MHz; SYSCLK = 168 MHz; USB/SDIO = 48 MHz.
        let pllcfgr = PLL_M
            | (PLL_N << 6)
            | (((PLL_P >> 1) - 1) << 16)
            | rcc::PLLCFGR_PLLSRC_HSE
            | (PLL_Q << 24);
        write_reg(rcc::PLLCFGR, pllcfgr);

        // Enable main PLL and wait for lock.
        modify_reg(rcc::CR, 0, rcc::CR_PLLON);
        while (read_reg(rcc::CR) & rcc::CR_PLLRDY) == 0 {}

        // Enable Flash prefetch, instruction cache, data cache, and 5 wait states, then confirm
        // wait states via read-back before raising SYSCLK to 168 MHz (RM0090 §3.5.1).
        write_reg(
            flash::ACR,
            flash::ACR_PRFTEN | flash::ACR_ICEN | flash::ACR_DCEN | flash::ACR_LATENCY_5WS,
        );
        while (read_reg(flash::ACR) & flash::ACR_LATENCY_MASK) != flash::ACR_LATENCY_5WS {}
        dsb();

        // Switch SYSCLK to main PLL and wait until active.
        modify_reg(rcc::CFGR, rcc::CFGR_SW_MASK, rcc::CFGR_SW_PLL);
        while (read_reg(rcc::CFGR) & rcc::CFGR_SWS_MASK) != rcc::CFGR_SWS_PLL {}

        // Disable automatic FPU state stacking to guarantee minimum interrupt entry latency.
        modify_reg(
            scs::FPU_FPCCR,
            scs::FPU_FPCCR_LSPEN | scs::FPU_FPCCR_ASPEN,
            0,
        );
        #[cfg(target_arch = "arm")]
        core::arch::asm!("msr control, {0}", "isb", in(reg) 0u32, options(nomem, nostack));

        // Enable DWT 168 MHz cycle counter.
        modify_reg(scs::COREDEBUG_DEMCR, 0, scs::COREDEBUG_DEMCR_TRCENA);
        write_reg(scs::DWT_CYCCNT, 0);
        modify_reg(scs::DWT_CTRL, 0, scs::DWT_CTRL_CYCCNTENA);

        // Enable SysTick driven by HCLK/8 = 21 MHz (21 ticks per microsecond).
        write_reg(scs::SYSTICK_LOAD, 0);
        write_reg(scs::SYSTICK_VAL, 0);
        write_reg(scs::SYSTICK_CTRL, scs::SYSTICK_CTRL_ENABLE);

        // Enable SYSCFG, GPIOA..D, and hardware CRC clocks (read-back per Errata 2.1.13).
        modify_reg(rcc::APB2ENR, 0, rcc::APB2ENR_SYSCFGEN);
        let _ = read_reg(rcc::APB2ENR);
        dsb();
        modify_reg(
            rcc::AHB1ENR,
            0,
            rcc::AHB1ENR_GPIOAEN
                | rcc::AHB1ENR_GPIOBEN
                | rcc::AHB1ENR_GPIOCEN
                | rcc::AHB1ENR_GPIODEN
                | rcc::AHB1ENR_CRCEN,
        );
        let _ = read_reg(rcc::AHB1ENR);
        dsb();
    }
}

/// Blocking microsecond delay using SysTick (21 ticks/us).
///
/// Returns immediately when `us == 0` and chunks large delays to fit the 24-bit
/// `SYST_RVR` reload register without silently wrapping.
#[inline]
pub fn delay_us(mut us: u32) {
    while us > 0 {
        let chunk = if us > MAX_DELAY_US_CHUNK {
            MAX_DELAY_US_CHUNK
        } else {
            us
        };

        us -= chunk;

        // SysTick counts reload..=0 (reload + 1 ticks), and reload >= 20 so it is never 0.
        let reload = chunk * SYSTICK_TICKS_PER_US - 1;

        unsafe {
            write_reg(scs::SYSTICK_LOAD, reload);
            write_reg(scs::SYSTICK_VAL, 0);
            while (read_reg(scs::SYSTICK_CTRL) & scs::SYSTICK_CTRL_COUNTFLAG) == 0 {}
        }
    }
}

/// Starts the one-shot SysTick timer for `ms` milliseconds (clamped to `MAX_DELAY_US_CHUNK / 1000`).
#[inline]
pub fn timer_start_ms(ms: u32) {
    let us = ms.saturating_mul(1000).min(MAX_DELAY_US_CHUNK).max(1);
    let reload = us * SYSTICK_TICKS_PER_US - 1;
    unsafe {
        write_reg(scs::SYSTICK_LOAD, reload);
        write_reg(scs::SYSTICK_VAL, 0);
    }
}

/// Returns `true` once the SysTick countdown started by `timer_start_ms` has reached zero.
#[inline]
pub fn timer_elapsed() -> bool {
    unsafe { (read_reg(scs::SYSTICK_CTRL) & scs::SYSTICK_CTRL_COUNTFLAG) != 0 }
}

/// Blocking millisecond delay.
pub fn delay_ms(ms: u32) {
    for _ in 0..ms {
        delay_us(1000);
    }
}
