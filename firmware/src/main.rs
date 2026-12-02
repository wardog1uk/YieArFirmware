#![no_std]
#![no_main]

mod boot;
mod memory;

use core::panic::PanicInfo;
use kff_hal::{clock, gpio};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    // Fast blink on panic to signal fatal fault without pulling in core::fmt strings.
    loop {
        gpio::led_toggle();
        clock::delay_ms(80);
    }
}

/// Milestone 0 entrypoint:
/// - Verifies SRAM1-remapped execution at 168 MHz (`SCB->VTOR = 0x0000_0000`)
/// - Places all C64 bus lines in safe quiescent state (`/RESET` asserted, data bus input)
/// - Blinks the KungFuFlash status LED (`PC13`) at 2 Hz as a hardware heartbeat
#[no_mangle]
pub extern "C" fn kff_main() -> ! {
    clock::configure_system_clocks();
    gpio::init_safe_pins();

    // Keep NOLOAD memory pool symbols anchored in the Milestone 0 baseline.
    let _ = core::hint::black_box(core::ptr::addr_of!(memory::DAT_BUFFER));
    let _ = core::hint::black_box(core::ptr::addr_of!(memory::SCRATCH_BUF));
    let _ = core::hint::black_box(core::ptr::addr_of!(memory::CRT_RAM_BUF));

    loop {
        gpio::led_on();
        clock::delay_ms(250);
        gpio::led_off();
        clock::delay_ms(250);
    }
}
