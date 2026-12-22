//! Safe GPIO initialization and status LED control for KungFuFlash Rev 1/2.
//!
//! Pinned to `firmware/stm32f4xx/c64_interface.{h,c}` @ `c531db3779295cda2582294aabb6c3ff654b1e48`.

use kff_core::bus::{CartControlUpdate, CartMode};

use crate::regs::{gpio, modify_reg, read_reg, syscfg, write_reg};

/// KungFuFlash Rev 1/2 PCB BSRR pin masks (single source shared with `c64_bus`).
pub mod pins {
    /// Status LED (`PC13`, active-low).
    pub const PC13_LED_OFF: u32 = 1 << 13;
    pub const PC13_LED_ON: u32 = 1 << (13 + 16);

    /// C64 `/GAME` (`PC14`, open-drain active-low).
    pub const PC14_GAME_HIGH: u32 = 1 << 14;
    pub const PC14_GAME_LOW: u32 = 1 << (14 + 16);

    /// C64 `/EXROM` (`PC15`, open-drain active-low).
    pub const PC15_EXROM_HIGH: u32 = 1 << 15;
    pub const PC15_EXROM_LOW: u32 = 1 << (15 + 16);

    /// C64 `/IRQ` (`PA9`) and `/NMI` (`PA10`), open-drain active-low.
    pub const PA9_IRQ_HIGH: u32 = 1 << 9;
    pub const PA10_NMI_HIGH: u32 = 1 << 10;

    /// C64 `/RESET` transistor driver (`PA15`, active-high asserts `/RESET`).
    pub const PA15_RESET_ASSERT: u32 = 1 << 15;
    pub const PA15_RESET_RELEASE: u32 = 1 << (15 + 16);
}

use pins::*;

/// Computes the atomic `GPIOC->BSRR` bitmask for `/GAME`, `/EXROM`, and the status LED.
#[inline(always)]
pub(crate) const fn cart_control_bsrr(update: CartControlUpdate) -> u32 {
    let mode_bits = match update.mode {
        CartMode::None => PC15_EXROM_HIGH | PC14_GAME_HIGH,
        CartMode::Mode8k => PC15_EXROM_LOW | PC14_GAME_HIGH,
        CartMode::Mode16k => PC15_EXROM_LOW | PC14_GAME_LOW,
        CartMode::Ultimax => PC15_EXROM_HIGH | PC14_GAME_LOW,
    };
    let led_bit = if update.led_on {
        PC13_LED_ON
    } else {
        PC13_LED_OFF
    };
    mode_bits | led_bit
}

/// Places all C64 bus pins in a safe quiescent state at power-on:
/// - Address bus (`PB0..PB15`) and Data bus (`PC0..PC7`) as inputs (no contention)
/// - `/GAME` (`PC14`), `/EXROM` (`PC15`), and status LED (`PC13`) preloaded with `initial_ctrl`
///   so `/EXROM`/`/GAME` are active from the moment outputs are enabled (required by FPGA C64s
///   such as the Commodore 64 Ultimate that disable external cartridge routing if both lines are
///   observed deasserted during cold boot)
/// - `/IRQ` (`PA9`) and `/NMI` (`PA10`) high open-drain
/// - `/RESET` (`PA15`) asserted (high drives reset transistor)
pub fn init_safe_pins(initial_ctrl: CartControlUpdate) {
    unsafe {
        // Address bus PB0..PB15: input, no pull, low speed.
        write_reg(gpio::GPIOB_BASE + gpio::MODER, 0);
        write_reg(gpio::GPIOB_BASE + gpio::ODR, 0);
        write_reg(gpio::GPIOB_BASE + gpio::OSPEEDR, 0);
        write_reg(gpio::GPIOB_BASE + gpio::PUPDR, 0);

        // Enable STM32F405 I/O compensation cell (RM0090 §9.2.7; SYSCFG clock enabled in
        // `clock::configure_system_clocks`) to suppress simultaneous-switching supply/ground
        // bounce on D0..D7 and SDIO pins.
        write_reg(syscfg::CMPCR, syscfg::CMPCR_CMP_PD);
        let mut cmp_guard = 10_000u32;
        while (read_reg(syscfg::CMPCR) & syscfg::CMPCR_READY) == 0 && cmp_guard > 0 {
            cmp_guard -= 1;
        }

        // Data bus PC0..PC7: input; Medium (25 MHz, 0b01) slew rate on PC0..PC7, /GAME (PC14),
        // /EXROM (PC15). Medium slew (~6–8 ns edges) is >30x faster than the 1 MHz C64 bus while
        // preventing simultaneous-switching ringing on low-capacitance FPGA expansion ports
        // (e.g., Commodore 64 Ultimate) from coupling glitches into PA8 (PHI2).
        modify_reg(gpio::GPIOC_BASE + gpio::MODER, 0x0000_FFFF, 0);
        modify_reg(gpio::GPIOC_BASE + gpio::OSPEEDR, 0xF000_FFFF, 0x5000_5555);

        // Control inputs PA0..PA3, PA6..PA7 as inputs; PA4..PA5 buttons as input with pull-down.
        modify_reg(
            gpio::GPIOA_BASE + gpio::MODER,
            0x0000_FFFF, // PA0..PA7
            0,
        );
        modify_reg(
            gpio::GPIOA_BASE + gpio::PUPDR,
            (0b11 << 8) | (0b11 << 10),
            (0b10 << 8) | (0b10 << 10), // Pull-down on PA4 & PA5
        );

        // Preload status LED (PC13), /GAME (PC14), and /EXROM (PC15) before enabling outputs.
        write_reg(gpio::GPIOC_BASE + gpio::BSRR, cart_control_bsrr(initial_ctrl));
        // PC14 & PC15 open-drain.
        modify_reg(gpio::GPIOC_BASE + gpio::OTYPER, 0, (1 << 14) | (1 << 15));
        // PC13..PC15 outputs.
        modify_reg(
            gpio::GPIOC_BASE + gpio::MODER,
            (0b11 << 26) | (0b11 << 28) | (0b11 << 30),
            (0b01 << 26) | (0b01 << 28) | (0b01 << 30),
        );

        // /IRQ (PA9 high), /NMI (PA10 high) open-drain outputs.
        write_reg(gpio::GPIOA_BASE + gpio::BSRR, PA9_IRQ_HIGH | PA10_NMI_HIGH);
        modify_reg(gpio::GPIOA_BASE + gpio::OTYPER, 0, (1 << 9) | (1 << 10));
        modify_reg(
            gpio::GPIOA_BASE + gpio::MODER,
            (0b11 << 18) | (0b11 << 20),
            (0b01 << 18) | (0b01 << 20),
        );

        // Hold C64 in reset (PA15 high = active).
        write_reg(gpio::GPIOA_BASE + gpio::BSRR, PA15_RESET_ASSERT);
        modify_reg(gpio::GPIOA_BASE + gpio::MODER, 0b11 << 30, 0b01 << 30);
    }
}

/// Turns the KungFuFlash status LED on (PC13 active low).
#[inline(always)]
pub fn led_on() {
    unsafe {
        write_reg(gpio::GPIOC_BASE + gpio::BSRR, PC13_LED_ON);
    }
}

/// Turns the KungFuFlash status LED off (PC13 active low).
#[inline(always)]
pub fn led_off() {
    unsafe {
        write_reg(gpio::GPIOC_BASE + gpio::BSRR, PC13_LED_OFF);
    }
}

/// Toggles the KungFuFlash status LED (PC13).
#[inline(always)]
pub fn led_toggle() {
    unsafe {
        let odr = read_reg(gpio::GPIOC_BASE + gpio::ODR);
        if (odr & PC13_LED_OFF) != 0 {
            led_on();
        } else {
            led_off();
        }
    }
}
