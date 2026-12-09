#![no_std]
#![no_main]

mod boot;
mod memory;

use core::panic::PanicInfo;
use kff_core::bus::{ctrl, CartControlUpdate, CartMode, VideoStandard};
use kff_core::mappers::kff_menu::KffMenuState;
use kff_core::protocol::{cmd, reply, StatusPacket};
use kff_hal::{c64_bus, clock, gpio, regs};

/// Interrupt-safe mailbox state residing in zero-wait-state CCMRAM `.bss` (256 bytes).
/// Shared via `&KFF_MENU` (backed by `AtomicU8` interior mutability) between `kff_main`
/// and the priority-0 `TIM1_CC` bus ISR without overlapping `&mut` references.
static KFF_MENU: KffMenuState = KffMenuState::new();

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    c64_bus::disable_and_reset();
    loop {
        gpio::led_toggle();
        clock::delay_ms(80);
    }
}

/// Physical Menu button (`PA4` rising edge, NVIC priority 15): cleanly resets C64 and STM32 back to menu.
///
/// # Safety
/// Invoked directly by the Cortex-M4 NVIC vector table on `EXTI4` interrupts; must not be called manually.
#[no_mangle]
pub unsafe extern "C" fn EXTI4_IRQHandler() {
    if c64_bus::take_menu_button_irq() {
        c64_bus::disable_and_reset();
        gpio::led_off();
        memory::set_menu_signature();
        regs::system_reset();
    }
}

struct LauncherBusContext<'a> {
    menu: &'a KffMenuState,
    dat: *mut u8,
    rom: &'a [u8; kff_core::memory_map::LAUNCHER_SIZE],
    advance_fifo: bool,
}

impl c64_bus::CpuBusMapper for LauncherBusContext<'_> {
    #[inline(always)]
    fn on_read(&mut self, control: u32, addr: u16) -> Option<u8> {
        let (byte, advance) = unsafe { self.menu.on_read_fast(control, addr, self.rom, self.dat)? };
        self.advance_fifo = advance;
        Some(byte)
    }

    #[inline(always)]
    fn on_read_complete(&mut self, _control: u32, _addr: u16) {
        if self.advance_fifo {
            self.menu.advance_read_ptr();
        }
    }

    #[inline(always)]
    fn accepts_write(&self, control: u32, _addr: u16) -> bool {
        (control & ctrl::IO1) == 0
    }

    #[inline(always)]
    fn on_write(&mut self, control: u32, addr: u16, data: u8) {
        if let Some(update) = unsafe { self.menu.on_write(control, addr, data, self.dat) } {
            c64_bus::set_cart_control(update);
        }
    }
}

/// Priority-0 `TIM1_CC_IRQHandler` serving the 16 KB Launcher ROM and `$DE00..$DEFF` mailbox.
///
/// # Safety
/// Invoked directly by the Cortex-M4 NVIC vector table on `TIM1_CC` interrupts after
/// `KFF_MENU` and `c64_bus` initialization; must not be called manually.
#[no_mangle]
pub unsafe extern "C" fn kff_menu_bus_handler() {
    let mut ctx = LauncherBusContext {
        menu: &KFF_MENU,
        dat: memory::dat_buffer_ptr(),
        rom: memory::launcher_rom(),
        advance_fifo: false,
    };
    c64_bus::run_cpu_bus_cycle(&mut ctx);
}

fn wait_for_reply(menu: &KffMenuState, expected_cmd: u8) -> u8 {
    loop {
        if let Some(r) = menu.poll_reply(expected_cmd) {
            return r;
        }
    }
}

/// Milestone 1 entrypoint:
/// - Configures 168 MHz clocks, safe pins, `TIM1` `PHI2` tracking, and `EXTI4` Menu button
/// - Boots C64 in Ultimax mode -> Launcher switches to 16K mode and handshakes via `$DE00/$DE01`
/// - Streams live `StatusPacket` (PAL/NTSC, `PHI2` period, ping counter, echo byte) on request
#[no_mangle]
pub extern "C" fn kff_main() -> ! {
    clock::configure_system_clocks();
    gpio::init_safe_pins();
    c64_bus::init_interface();

    // Consume warm-boot menu signature (used in Milestone 2+ to bypass autoboot)
    let _warm_menu_boot = memory::take_menu_signature();

    // Anchor CCMRAM_CRT pool symbol for resource budget tracking
    let _ = core::hint::black_box(memory::CRT_RAM_BUF.as_ptr());

    let menu = &KFF_MENU;
    let dat = memory::dat_buffer_ptr();

    menu.init();
    // Stage CMD_SYNC before releasing C64 /RESET so `$DE01` is ready on the first bus cycle.
    menu.set_command(cmd::SYNC);
    c64_bus::set_cart_control(CartControlUpdate {
        mode: CartMode::Ultimax,
        led_on: true,
    });
    c64_bus::install_bus_handler(kff_menu_bus_handler);
    c64_bus::enable_menu_button_irq();

    // Lock onto C64 PHI2 clock, enable bus IRQ, and release /RESET
    let phi2_offset: i8 = 0;
    let std = c64_bus::enable_bus_and_release_reset(phi2_offset);
    let is_ntsc = std == VideoStandard::Ntsc;

    // 1. Wait for launcher to boot into 16K mode and acknowledge CMD_SYNC
    let _ = wait_for_reply(menu, cmd::SYNC);

    // 2. Serve interactive status & ping-echo verification loop
    let mut ping_count: u16 = 0;
    let mut last_echo: u8 = 0x00;

    loop {
        let pkt = StatusPacket {
            is_ntsc,
            phi2_ticks: c64_bus::phi2_period_ticks(),
            phi2_offset,
            ping_count,
            last_echo,
            fw_version: 0x01,
        };
        menu.set_write_ptr(0);
        unsafe { menu.stm_write_fifo(dat, &pkt.to_bytes()) };
        menu.set_command(cmd::STATUS);

        match wait_for_reply(menu, cmd::STATUS) {
            reply::PING => {
                let mut rx = [0u8; 1];
                unsafe { menu.stm_read_fifo(dat, &mut rx) };
                ping_count = ping_count.wrapping_add(1);
                last_echo = rx[0] ^ 0x5A;
            }
            reply::RESET => {
                c64_bus::disable_and_reset();
                gpio::led_off();
                memory::set_menu_signature();
                regs::system_reset();
            }
            _ => {}
        }
    }
}
