//! Safe GPIO initialization and status LED control for KungFuFlash Rev 1/2.
//!
//! Pinned to `firmware/stm32f4xx/c64_interface.{h,c}` @ `c531db3779295cda2582294aabb6c3ff654b1e48`.

use crate::regs::{gpio, modify_reg, read_reg, write_reg};

const PC13_SET: u32 = 1 << 13;
const PC13_RESET: u32 = 1 << (13 + 16);
const PC14_SET: u32 = 1 << 14;
const PC15_SET: u32 = 1 << 15;

const PA9_SET: u32 = 1 << 9;
const PA10_SET: u32 = 1 << 10;
const PA15_SET: u32 = 1 << 15;

/// Places all C64 bus pins in a safe quiescent state at power-on:
/// - Address bus (`PB0..PB15`) and Data bus (`PC0..PC7`) as inputs (no contention)
/// - `/GAME` (`PC14`), `/EXROM` (`PC15`), `/IRQ` (`PA9`), `/NMI` (`PA10`) high open-drain
/// - `/RESET` (`PA15`) asserted (high drives reset transistor)
/// - Status LED (`PC13`, active-low) configured as output, initially off
pub fn init_safe_pins() {
    unsafe {
        // Address bus PB0..PB15: input, no pull, low speed.
        write_reg(gpio::GPIOB_BASE + gpio::MODER, 0);
        write_reg(gpio::GPIOB_BASE + gpio::ODR, 0);
        write_reg(gpio::GPIOB_BASE + gpio::OSPEEDR, 0);
        write_reg(gpio::GPIOB_BASE + gpio::PUPDR, 0);

        // Data bus PC0..PC7: input; Fast (50 MHz, 0b10) slew rate on PC0..PC7, /GAME (PC14), /EXROM (PC15).
        modify_reg(gpio::GPIOC_BASE + gpio::MODER, 0x0000_FFFF, 0);
        modify_reg(gpio::GPIOC_BASE + gpio::OSPEEDR, 0xF000_FFFF, 0xA000_AAAA);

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

        // Status LED (PC13 off = high), /GAME (PC14 high), /EXROM (PC15 high).
        write_reg(gpio::GPIOC_BASE + gpio::BSRR, PC13_SET | PC14_SET | PC15_SET);
        // PC14 & PC15 open-drain.
        modify_reg(gpio::GPIOC_BASE + gpio::OTYPER, 0, (1 << 14) | (1 << 15));
        // PC13..PC15 outputs.
        modify_reg(
            gpio::GPIOC_BASE + gpio::MODER,
            (0b11 << 26) | (0b11 << 28) | (0b11 << 30),
            (0b01 << 26) | (0b01 << 28) | (0b01 << 30),
        );

        // /IRQ (PA9 high), /NMI (PA10 high) open-drain outputs.
        write_reg(gpio::GPIOA_BASE + gpio::BSRR, PA9_SET | PA10_SET);
        modify_reg(gpio::GPIOA_BASE + gpio::OTYPER, 0, (1 << 9) | (1 << 10));
        modify_reg(
            gpio::GPIOA_BASE + gpio::MODER,
            (0b11 << 18) | (0b11 << 20),
            (0b01 << 18) | (0b01 << 20),
        );

        // Hold C64 in reset (PA15 high = active).
        write_reg(gpio::GPIOA_BASE + gpio::BSRR, PA15_SET);
        modify_reg(gpio::GPIOA_BASE + gpio::MODER, 0b11 << 30, 0b01 << 30);
    }
}

/// Turns the KungFuFlash status LED on (PC13 active low).
#[inline(always)]
pub fn led_on() {
    unsafe {
        write_reg(gpio::GPIOC_BASE + gpio::BSRR, PC13_RESET);
    }
}

/// Turns the KungFuFlash status LED off (PC13 active low).
#[inline(always)]
pub fn led_off() {
    unsafe {
        write_reg(gpio::GPIOC_BASE + gpio::BSRR, PC13_SET);
    }
}

/// Toggles the KungFuFlash status LED (PC13).
#[inline(always)]
pub fn led_toggle() {
    unsafe {
        let odr = read_reg(gpio::GPIOC_BASE + gpio::ODR);
        if (odr & PC13_SET) != 0 {
            led_on();
        } else {
            led_off();
        }
    }
}
