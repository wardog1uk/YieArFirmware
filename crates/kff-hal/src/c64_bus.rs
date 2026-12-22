//! Cycle-exact C64 expansion port interface for STM32F405RGT6 (KungFuFlash Rev 1/2).
//!
//! Pinned to `firmware/stm32f4xx/c64_interface.{h,c}` @ `c531db3779295cda2582294aabb6c3ff654b1e48`.

use core::sync::atomic::{compiler_fence, Ordering};

use kff_core::bus::{
    classify_mean_phi2_period, classify_video_standard, compute_bus_timing, ctrl,
    is_valid_phi2_period, CartControlUpdate, VideoStandard, VALID_PHI2_MAX_TICKS,
    WRITE_SAMPLE_LEAD,
};
use kff_core::memory_map::SRAM1_BASE;

use crate::clock::delay_us;
use crate::gpio::{self, pins};
use crate::regs::{
    disable_irq, dsb, enable_irq, exti, gpio as g, irq, isb, modify_reg, rcc, read_primask,
    read_reg, scs, syscfg, tim1, write_reg, write_reg16, write_reg8,
};

/// Hardware-timed upper bound (in 168 MHz `DWT->CYCCNT` ticks, ~1.25 µs) for waiting on the
/// `PHI2` (`PA8`) falling edge after driving `D0..D7`.
///
/// Strictly exceeds a full valid PAL `PHI2` period (`VALID_PHI2_MAX_TICKS = 170`) so it can never
/// expire before a real `PHI2` falling edge — even if the ISR entered late — while still
/// preventing priority-0 `TIM1_CC` from wedging if `PHI2` stalls high during power-off or PLL reset.
pub const PHI2_FALL_TIMEOUT_TICKS: u32 = (VALID_PHI2_MAX_TICKS as u32) + 40;

/// Configures `TIM1` on `PA8` (AF1) to track `PHI2`, applies `initial_ctrl`, installs
/// `initial_handler` before unmasking `TIM1_CC_IRQn`, and configures `EXTI4` on `PA4`.
///
/// Call after `clock::configure_system_clocks()` and `gpio::init_safe_pins()`.
pub fn init_interface(
    initial_handler: unsafe extern "C" fn(),
    initial_ctrl: CartControlUpdate,
) {
    unsafe {
        // --- TIM1 on PA8 (AF1 = TIM1_CH1); read-back per STM32F405 Errata 2.1.13 ---
        modify_reg(rcc::APB2ENR, 0, rcc::APB2ENR_TIM1EN);
        let _ = read_reg(rcc::APB2ENR);
        dsb();

        // PA8 alternate function 1 (TIM1_CH1)
        modify_reg(g::GPIOA_BASE + g::AFRH, 0xF, 0x1);
        modify_reg(g::GPIOA_BASE + g::MODER, 0b11 << 16, 0b10 << 16);

        write_reg(tim1::PSC, 0);
        // IC1 and IC2 both mapped on TI1 (PA8)
        write_reg(tim1::CCMR1, tim1::CCMR1_CC1S_TI1 | tim1::CCMR1_CC2S_TI1);
        // TI1FP1 active on falling edge (period reset), TI1FP2 on rising edge (duty cycle)
        write_reg(
            tim1::CCER,
            tim1::CCER_CC1P | tim1::CCER_CC1E | tim1::CCER_CC2E,
        );
        // Reset counter on TI1FP1 falling edge
        write_reg(tim1::SMCR, tim1::SMCR_TS_TI1FP1 | tim1::SMCR_SMS_RESET);

        // Initial CC3 compare & CC4 overflow mark
        write_reg(tim1::CCR3, 52);
        write_reg(tim1::CCR4, 0xFFFF);
        write_reg(tim1::CCMR2, tim1::CCMR2_OC3M_ACTIVE);
        write_reg(tim1::DIER, 0);

        // Apply initial cartridge mode and install bus ISR vector before unmasking NVIC IRQ.
        set_cart_control(initial_ctrl);
        install_bus_handler(initial_handler);

        // TIM1_CC_IRQn at highest priority (0)
        irq::set_priority(irq::TIM1_CC_IRQN, 0);
        irq::enable(irq::TIM1_CC_IRQN);

        // Start TIM1 free-running counter
        write_reg(tim1::CR1, tim1::CR1_CEN);

        // --- EXTI4 on PA4 (Menu button rising edge, lowest priority 15) ---
        modify_reg(exti::RTSR, 0, exti::LINE4);
        modify_reg(exti::FTSR, exti::LINE4, 0);
        modify_reg(syscfg::EXTICR2, 0xF, 0); // EXTI4 = PA4
        write_reg(exti::PR, exti::LINE4);
        irq::set_priority(irq::EXTI4_IRQN, 15);
        irq::enable(irq::EXTI4_IRQN);
    }
}

/// Returns `true` while the physical Menu button (`PA4`, active high) is pressed.
#[inline]
pub fn menu_button_pressed() -> bool {
    unsafe { (read_reg(g::GPIOA_BASE + g::IDR) & ctrl::MENU_BTN) != 0 }
}

/// Waits for the physical Menu button (`PA4`) to be stably released (debounced), then clears
/// pending flags and enables the `EXTI4` rising-edge interrupt.
pub fn enable_menu_button_irq() {
    // Require PA4 continuously low for 20 ms so a held button or mechanical release bounce
    // across a reset cannot immediately re-trigger EXTI4 mid-boot.
    let mut low_ms = 0u32;
    while low_ms < 20 {
        if menu_button_pressed() {
            low_ms = 0;
        } else {
            low_ms += 1;
        }
        delay_us(1000);
    }
    unsafe {
        write_reg(exti::PR, exti::LINE4);
        irq::clear_pending(irq::EXTI4_IRQN);
        dsb();
        modify_reg(exti::IMR, 0, exti::LINE4);
        irq::enable(irq::EXTI4_IRQN);
    }
}

/// Masks the physical Menu button (`EXTI4` / `PA4`) interrupt in both `EXTI` and `NVIC`,
/// clearing any latched pending flags so it cannot fire across Flash erase, readback
/// verification, or fault states.
pub fn disable_menu_button_irq() {
    unsafe {
        let primask = read_primask();
        disable_irq();
        modify_reg(exti::IMR, exti::LINE4, 0);
        let _ = read_reg(exti::IMR);
        write_reg(exti::PR, exti::LINE4);
        let _ = read_reg(exti::PR);
        dsb();
        irq::disable(irq::EXTI4_IRQN);
        irq::clear_pending(irq::EXTI4_IRQN);
        dsb();
        isb();
        if (primask & 1) == 0 {
            enable_irq();
        }
    }
}

/// Clears a pending `EXTI4` interrupt flag and returns `true` if `PA4` triggered it.
#[inline(always)]
pub fn take_menu_button_irq() -> bool {
    unsafe {
        if (read_reg(exti::PR) & exti::LINE4) != 0 {
            write_reg(exti::PR, exti::LINE4);
            true
        } else {
            false
        }
    }
}

/// Hot-swaps the `TIM1_CC_IRQHandler` entry (index 43) in SRAM1 (`0x2000_0000`, aliased at
/// `0x0000_0000` via `SYSCFG->MEMRMP = 3`), avoiding null-pointer arithmetic UB.
pub fn install_bus_handler(handler: unsafe extern "C" fn()) {
    let slot_addr = SRAM1_BASE + (irq::TIM1_CC_VEC_INDEX as u32) * 4;
    unsafe {
        write_reg(slot_addr, handler as usize as u32);
        dsb();
        isb();
    }
}

/// Applies `/GAME`, `/EXROM`, and status LED state in a single atomic `GPIOC->BSRR` store.
#[inline(always)]
pub fn set_cart_control(update: CartControlUpdate) {
    unsafe {
        write_reg(g::GPIOC_BASE + g::BSRR, gpio::cart_control_bsrr(update));
    }
}

/// Drives C64 data bus (`PC0..PC7`) as outputs with `byte`, leaving `PC8..PC15` untouched.
///
/// # Safety
/// Must only be called during a valid C64 read cycle when no other device drives `D0..D7`,
/// and must be paired with [`data_bus_input`] before `PHI2` goes low to prevent bus contention.
#[inline(always)]
pub unsafe fn data_bus_write(byte: u8) {
    // Load ODR before enabling output drivers so stale bus data is never driven onto D0..D7.
    write_reg8(g::GPIOC_BASE + g::ODR, byte);
    write_reg16(g::GPIOC_BASE + g::MODER, 0x5555);
    compiler_fence(Ordering::SeqCst);
}

/// Releases C64 data bus (`PC0..PC7`) back to high-Z input as fast as possible.
///
/// # Safety
/// `GPIOC` peripheral clock must be enabled.
#[inline(always)]
pub unsafe fn data_bus_input() {
    write_reg16(g::GPIOC_BASE + g::MODER, 0x0000);
    compiler_fence(Ordering::SeqCst);
}

/// Asserts (`true`) or releases (`false`) C64 `/RESET` via `PA15`.
#[inline]
pub fn set_reset(asserted: bool) {
    unsafe {
        if asserted {
            write_reg(g::GPIOA_BASE + g::BSRR, pins::PA15_RESET_ASSERT);
            delay_us(200);
        } else {
            write_reg(g::GPIOA_BASE + g::BSRR, pins::PA15_RESET_RELEASE);
        }
    }
}

/// Reads the most recently measured `PHI2` period in 168 MHz timer ticks (`TIM1->CCR1`).
#[inline]
pub fn phi2_period_ticks() -> u16 {
    unsafe { read_reg(tim1::CCR1) as u16 }
}

/// Classifies the attached C64 as PAL or NTSC based on `TIM1->CCR1`.
#[inline]
pub fn video_standard() -> VideoStandard {
    classify_video_standard(phi2_period_ticks())
}

/// Blocks until 256 consecutive valid `PHI2` clock cycles are observed (blinking LED if absent),
/// then classifies PAL vs NTSC from the rounded mean `CCR1` period rather than a single sample.
///
/// Averaging prevents FPGA C64s whose `PHI2` jitters around ~168 ticks (e.g., Commodore 64
/// Ultimate `$00A1..$00A9`) from misclassifying PAL as NTSC due to a single short cycle.
pub fn wait_valid_clock() -> VideoStandard {
    const SAMPLES: u32 = 256;
    let mut valid_count = 0u32;
    let mut ccr1_sum = 0u32;
    let mut led_ticks = 0u32;
    while valid_count < SAMPLES {
        let sr = unsafe { read_reg(tim1::SR) };
        let ccr1 = phi2_period_ticks();
        if (sr & tim1::SR_CC1IF) == 0 || !is_valid_phi2_period(ccr1) {
            valid_count = 0;
            ccr1_sum = 0;
        } else {
            valid_count += 1;
            ccr1_sum += u32::from(ccr1);
        }

        led_ticks += 1;
        if led_ticks > 15_000 {
            led_ticks = 0;
            gpio::led_toggle();
        }
        delay_us(2);
    }
    gpio::led_on();
    classify_mean_phi2_period(ccr1_sum, SAMPLES).unwrap_or(VideoStandard::Pal)
}

/// Atomically disables the `TIM1` C64 bus interrupt, clears any pending NVIC request, and
/// releases the data bus to high-Z input so a priority-0 `TIM1_CC` cannot preempt teardown.
#[inline]
pub fn disable_bus() {
    unsafe {
        let primask = read_primask();
        disable_irq();
        write_reg(tim1::DIER, 0);
        write_reg(tim1::SR, 0);
        let _ = read_reg(tim1::SR);
        dsb();
        irq::clear_pending(irq::TIM1_CC_IRQN);
        dsb();
        isb();
        data_bus_input();
        if (primask & 1) == 0 {
            enable_irq();
        }
    }
}

/// Synchronizes `TIM1` to `PHI2`, programs `DWT->COMP0..2`, enables `TIM1_CC_IRQn`, and releases `/RESET`.
pub fn enable_bus_and_release_reset(phi2_offset: i8) -> VideoStandard {
    let std = wait_valid_clock();
    let timing = compute_bus_timing(std, phi2_offset);
    unsafe {
        write_reg(tim1::CCR3, timing.ccr3_irq);
        write_reg(scs::DWT_COMP0, timing.phi2_high);
        write_reg(scs::DWT_COMP1, timing.phi2_low);
        write_reg(scs::DWT_COMP2, timing.comp2_offset);

        compiler_fence(Ordering::SeqCst);
        disable_irq();

        // Sync to next CC3 edge before enabling IRQ
        write_reg(tim1::SR, 0);
        while (read_reg(tim1::SR) & tim1::SR_CC3IF) == 0 {}
        write_reg(tim1::SR, 0);
        irq::clear_pending(irq::TIM1_CC_IRQN);
        write_reg(tim1::DIER, tim1::DIER_CC3IE);

        // Release C64 /RESET synchronously with bus handler start
        write_reg(g::GPIOA_BASE + g::BSRR, pins::PA15_RESET_RELEASE);
        enable_irq();
    }
    std
}

/// Reprograms `TIM1->CCR3` and `DWT->COMP0..2` live during the idle VIC-II half-cycle
/// (`TIM1->CNT` in `4..28`) without masking `TIM1_CC_IRQn` or resetting the C64.
pub fn apply_bus_timing_live(std: VideoStandard, phi2_offset: i8) {
    let timing = compute_bus_timing(std, phi2_offset);
    unsafe {
        loop {
            let cnt = read_reg(tim1::CNT);
            if (4..28).contains(&cnt) {
                break;
            }
        }
        write_reg(tim1::CCR3, timing.ccr3_irq);
        write_reg(scs::DWT_COMP0, timing.phi2_high);
        write_reg(scs::DWT_COMP1, timing.phi2_low);
        write_reg(scs::DWT_COMP2, timing.comp2_offset);
    }
}

/// Samples up to 64 valid `TIM1->CCR1` readings in thread mode while `TIM1_CC_IRQn` is active
/// (without relying on `TIM1->SR.CC1IF`, which the bus ISR clears every cycle) and returns the
/// classified [`VideoStandard`] from their rounded mean.
pub fn sample_video_standard_live() -> Option<VideoStandard> {
    const TARGET_SAMPLES: u32 = 64;
    const MAX_ATTEMPTS: u32 = 256;
    let mut valid_count = 0u32;
    let mut sum = 0u32;
    for _ in 0..MAX_ATTEMPTS {
        let ccr1 = phi2_period_ticks();
        if is_valid_phi2_period(ccr1) {
            sum += u32::from(ccr1);
            valid_count += 1;
            if valid_count == TARGET_SAMPLES {
                return classify_mean_phi2_period(sum, TARGET_SAMPLES);
            }
        }
        delay_us(4);
    }
    None
}

/// Disables the bus handler and holds the C64 in reset.
pub fn disable_and_reset() {
    disable_bus();
    set_reset(true);
}

/// Zero-overhead trait implemented by IRQ-driven C64 cartridge mappers.
pub trait CpuBusMapper {
    fn on_read(&mut self, control: u32, addr: u16) -> Option<u8>;

    /// Optional post-drive hook executed while the cartridge is holding read data on `D0..D7`
    /// (between [`data_bus_write`] and `phi2_low`). Use for FIFO pointer updates or other
    /// read side effects so they add zero latency to data bus drive time.
    #[inline(always)]
    fn on_read_complete(&mut self, _control: u32, _addr: u16) {}

    /// Fast pre-filter evaluated at `phi2_high` before waiting for write data to settle.
    /// Return `false` for writes this mapper ignores so unrelated C64 RAM writes exit early.
    #[inline(always)]
    fn accepts_write(&self, _control: u32, _addr: u16) -> bool {
        true
    }

    fn on_write(&mut self, control: u32, addr: u16, data: u8);
}

/// Waits until `DWT->CYCCNT` reaches `DWT->COMP1 - WRITE_SAMPLE_LEAD` (after MOS 6510 write
/// data `t_MDS` has settled) and samples `D0..D7` from `GPIOC->IDR`.
///
/// # Safety
/// Must be called from a priority-0 `TIM1_CC` handler after `DWT->CYCCNT` has been synced
/// to `TIM1->CNT` for the current CPU write cycle.
#[inline(always)]
pub unsafe fn sample_cpu_write_data() -> u8 {
    let write_sample = read_reg(scs::DWT_COMP1).wrapping_sub(WRITE_SAMPLE_LEAD);
    while read_reg(scs::DWT_CYCCNT) < write_sample {}
    read_reg(g::GPIOC_BASE + g::IDR) as u8
}

#[cold]
#[inline(never)]
unsafe fn finish_cpu_write_cycle<M: CpuBusMapper>(mapper: &mut M, control: u32, addr: u16) {
    let data = sample_cpu_write_data();
    mapper.on_write(control, addr, data);
}

/// Executes one cycle-exact C64 CPU half-cycle inside `TIM1_CC_IRQHandler`.
///
/// # Safety
/// Must be called exclusively from a priority-0 `TIM1_CC` interrupt handler after
/// [`init_interface`] and [`enable_bus_and_release_reset`] have initialized `TIM1`, `DWT`,
/// and `GPIOA..C`, so no lower-priority IRQ can disturb sampling or data-bus release timing.
#[inline(always)]
pub unsafe fn run_cpu_bus_cycle<M: CpuBusMapper>(mapper: &mut M) {
    let phi2_high = read_reg(scs::DWT_COMP0);
    compiler_fence(Ordering::SeqCst);

    // Clear TIM1 interrupt flag early so the next cycle is never delayed.
    write_reg(tim1::SR, 0);
    let cnt = read_reg(tim1::CNT);
    write_reg(scs::DWT_CYCCNT, cnt);

    let gpiob_idr = (g::GPIOB_BASE + g::IDR) as *const u32;
    let gpioa_idr = (g::GPIOA_BASE + g::IDR) as *const u32;
    compiler_fence(Ordering::SeqCst);

    // Wait directly on the hardware 168 MHz DWT cycle counter so branch-alignment or
    // SRAM1 fetch penalties can never cause cumulative overshoot past phi2_high.
    while read_reg(scs::DWT_CYCCNT) < phi2_high {}
    let addr = core::ptr::read_volatile(gpiob_idr) as u16;
    let control = core::ptr::read_volatile(gpioa_idr);
    compiler_fence(Ordering::SeqCst);

    if (control & ctrl::WRITE) == 0 {
        if mapper.accepts_write(control, addr) {
            finish_cpu_write_cycle(mapper, control, addr);
        }
        return;
    }

    if let Some(byte) = mapper.on_read(control, addr) {
        data_bus_write(byte);
        mapper.on_read_complete(control, addr);
        // Hold D0..D7 across the PHI2 (PA8) falling edge so low-capacitance FPGA expansion ports
        // (e.g., Commodore 64 Ultimate) always observe positive data hold time (t_DHR >= 10 ns),
        // while releasing promptly (~45-75 ns after PHI2 falls) before VIC-II bus activity.
        //
        // Unrolling 12 fast PA8 checks (~4 cycles / 24 ns granularity each, spanning ~48 cycles
        // from data drive past the falling edge) keeps the common-case exit tight without polling
        // DWT on every iteration, while preserving the hardware-timed 210-tick (~1.25 us) bound
        // so it can never expire early or wedge if PHI2 stalls high.
        let start = read_reg(scs::DWT_CYCCNT);
        loop {
            if (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || (core::ptr::read_volatile(gpioa_idr) & (1 << 8)) == 0
                || read_reg(scs::DWT_CYCCNT).wrapping_sub(start) >= PHI2_FALL_TIMEOUT_TICKS
            {
                break;
            }
        }
        data_bus_input();
    }
}
