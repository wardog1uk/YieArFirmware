#![no_std]
#![no_main]

mod boot;
mod memory;

use core::panic::PanicInfo;
use kff_core::bus::{CartControlUpdate, CartMode, ClockStandardTracker};
use kff_core::fat::{BlockDevice, FatError};
use kff_core::mappers::kff_menu::{KffMenuState, Mailbox};
use kff_core::memory_map::LAUNCHER_SIZE;
use kff_core::menu_session::{BusInfo, MenuExit, MenuHost, MenuSession, VerifiedUpd};
use kff_hal::{c64_bus, clock, flash, gpio, regs, sdio::SdioCard};

/// Interrupt-safe Mailbox state residing in zero-wait-state CCMRAM `.bss` (260 bytes).
static KFF_MENU: KffMenuState = KffMenuState::new();

/// Canonical pairing of CCMRAM Mailbox state and upper-SRAM1 64 KB `DAT_BUFFER`.
const MAILBOX: Mailbox<'static> = Mailbox::new(&KFF_MENU, &memory::DAT_BUFFER);

/// Cartridge control state required to boot or recover the C64 **Launcher** via Ultimax reset.
const LAUNCHER_CART_CTRL: CartControlUpdate = CartControlUpdate {
    mode: CartMode::Ultimax,
    led_on: true,
};

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    c64_bus::disable_and_reset();
    loop {
        gpio::led_toggle();
        clock::delay_ms(80);
    }
}

fn reboot_to_menu(disable_bus: bool) -> ! {
    if disable_bus {
        c64_bus::disable_and_reset();
    }
    gpio::led_off();
    memory::set_menu_signature();
    regs::system_reset();
}

/// Physical Menu button (`PA4` rising edge, NVIC priority 15): cleanly resets C64 and STM32 back to menu.
#[no_mangle]
pub unsafe extern "C" fn EXTI4_IRQHandler() {
    if c64_bus::take_menu_button_irq() {
        reboot_to_menu(true);
    }
}

struct LauncherBusContext {
    rom: &'static [u8; LAUNCHER_SIZE],
    advance_fifo: bool,
}

impl c64_bus::CpuBusMapper for LauncherBusContext {
    #[inline(always)]
    fn on_read(&mut self, control: u32, addr: u16) -> Option<u8> {
        let (byte, advance) = MAILBOX.on_read_fast(control, addr, self.rom)?;
        self.advance_fifo = advance;
        Some(byte)
    }

    #[inline(always)]
    fn on_read_complete(&mut self, _control: u32, _addr: u16) {
        if self.advance_fifo {
            MAILBOX.advance_read_ptr();
        }
    }

    #[inline(always)]
    fn accepts_write(&self, control: u32, _addr: u16) -> bool {
        (control & kff_core::bus::ctrl::IO1) == 0
    }

    #[inline(always)]
    fn on_write(&mut self, control: u32, addr: u16, data: u8) {
        if let Some(update) = MAILBOX.on_write(control, addr, data) {
            c64_bus::set_cart_control(update);
        }
    }
}

/// Priority-0 `TIM1_CC_IRQHandler` serving the 16 KB Launcher ROM and `$DE00..$DEFF` Mailbox.
#[no_mangle]
pub unsafe extern "C" fn kff_menu_bus_handler() {
    let mut ctx = LauncherBusContext {
        rom: memory::launcher_rom(),
        advance_fifo: false,
    };
    c64_bus::run_cpu_bus_cycle(&mut ctx);
}

struct Stm32Host {
    sd: SdioCard,
    clock_tracker: ClockStandardTracker,
    phi2_offset: i8,
}

impl BlockDevice for Stm32Host {
    fn read_sector(&mut self, lba: u32, buf: &mut [u8; 512]) -> Result<(), FatError> {
        gpio::led_toggle();
        let res = self.sd.read_sector(lba, buf);
        gpio::led_on();
        res
    }
}

impl MenuHost for Stm32Host {
    fn storage_init(&mut self) -> bool {
        self.sd.init().is_ok()
    }

    fn storage_deinit(&mut self) {
        self.sd.deinit();
    }

    fn storage_error_code(&self) -> u32 {
        self.sd.last_sta()
    }

    fn bus_info(&self) -> BusInfo {
        BusInfo {
            video_standard: self.clock_tracker.current(),
            phi2_ticks: c64_bus::phi2_period_ticks(),
            phi2_offset: self.phi2_offset,
        }
    }

    fn disable_bus(&mut self) {
        c64_bus::disable_bus();
    }

    fn restore_bus(&mut self) {
        c64_bus::set_cart_control(LAUNCHER_CART_CTRL);
        let std = c64_bus::enable_bus_and_release_reset(self.phi2_offset);
        self.clock_tracker.reset(std);
    }

    fn assert_c64_reset(&mut self) {
        c64_bus::set_reset(true);
    }

    fn program_upd(&mut self, image: VerifiedUpd<'_>) -> bool {
        // Mask EXTI4 before erasing Sectors 0..=3 so a latched or subsequent Menu button press
        // cannot trigger a reboot during 64 KB readback verification or the FlashFailed loop.
        c64_bus::disable_menu_button_irq();
        // SAFETY: Firmware executes from remapped SRAM1; `VerifiedUpd` guarantees a Pass-2
        // validated 64 KB image in `DAT_BUFFER` with C64 bus disabled and `/RESET` asserted.
        unsafe { flash::program_upd_sectors(image.as_ptr()) }
    }

    fn delay_ms(&mut self, ms: u32) {
        clock::delay_ms(ms);
    }

    fn recalibrate_bus_clock(&mut self) {
        if let Some(std) = c64_bus::sample_video_standard_live() {
            self.clock_tracker.reset(std);
            c64_bus::apply_bus_timing_live(std, self.phi2_offset);
        }
    }

    fn poll_idle(&mut self) {
        if let Some(new_std) = self.clock_tracker.observe(c64_bus::phi2_period_ticks()) {
            c64_bus::apply_bus_timing_live(new_std, self.phi2_offset);
        }
    }
}

/// Milestone 2 entrypoint:
/// - Configures 168 MHz clocks, safe pins, `TIM1` `PHI2` tracking, and `EXTI4` Menu button
/// - Boots C64 Launcher and runs the `kff_core::menu_session::MenuSession`
/// - Executes terminal warm reboot or Flash-fault indication based on `MenuExit`
#[no_mangle]
pub extern "C" fn kff_main() -> ! {
    clock::configure_system_clocks();
    gpio::init_safe_pins(LAUNCHER_CART_CTRL);

    let _warm_menu_boot = memory::take_menu_signature();
    memory::stage_launcher_rom_in_ccmram();

    MAILBOX.init();
    c64_bus::init_interface(kff_menu_bus_handler, LAUNCHER_CART_CTRL);
    c64_bus::enable_menu_button_irq();

    let phi2_offset: i8 = 0;
    let video_standard = c64_bus::enable_bus_and_release_reset(phi2_offset);
    let mut host = Stm32Host {
        sd: SdioCard::new(),
        clock_tracker: ClockStandardTracker::new(video_standard),
        phi2_offset,
    };

    match MenuSession::new(MAILBOX).run(&mut host) {
        MenuExit::RebootToMenu => reboot_to_menu(true),
        MenuExit::FlashComplete => reboot_to_menu(false),
        MenuExit::FlashFailed => loop {
            gpio::led_toggle();
            clock::delay_ms(60);
        },
    }
}
