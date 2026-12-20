#![no_std]
#![no_main]

mod boot;
mod memory;

use core::arch::naked_asm;
use core::panic::PanicInfo;
use kff_core::bus::{ctrl, CartControlUpdate, CartMode, VideoStandard};
use kff_core::fat::{BlockDevice, FatError};
use kff_core::mappers::kff_menu::{
    KffMenuState, Mailbox, CBM80_HEADER_LEN, CBM80_HEADER_OFFSET,
};
use kff_core::memory_map::LAUNCHER_SIZE;
use kff_core::menu_session::{BusInfo, MenuExit, MenuHost, MenuSession, VerifiedUpd};
use kff_core::protocol::reg;
use kff_hal::{c64_bus, clock, flash, gpio, regs, sdio::SdioCard};

/// Interrupt-safe Mailbox state residing in zero-wait-state CCMRAM `.bss` (262 bytes).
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

const _: () = {
    assert!(regs::scs::DWT_CYCCNT == regs::scs::DWT_CTRL + 0x04);
    assert!(regs::scs::DWT_COMP0 == regs::scs::DWT_CTRL + 0x20);
    assert!(regs::tim1::CNT == regs::tim1::SR + 0x14);
    assert!(regs::gpio::GPIOB_BASE + regs::gpio::IDR == regs::tim1::SR + 0x10400);
    assert!(regs::gpio::GPIOA_BASE + regs::gpio::IDR == regs::tim1::SR + 0x10000);
    assert!(regs::gpio::GPIOC_BASE == (regs::gpio::GPIOA_BASE + regs::gpio::IDR) + 0x7F0);
    assert!(regs::gpio::MODER == 0x00);
    assert!(regs::gpio::ODR == 0x14);
    assert!(ctrl::WRITE == (1 << 0));
    assert!(ctrl::IO1 == (1 << 1));
    assert!((ctrl::ROML | ctrl::ROMH) == 0xC0);
    assert!(KffMenuState::KFF_RAM_OFFSET == 0);
    assert!(KffMenuState::READ_PTR_OFFSET == 256);
    assert!(LAUNCHER_SIZE == 0x4000);
    assert!(c64_bus::PHI2_FALL_TIMEOUT_TICKS <= 255);
    assert!(reg::DATA == 0);
    assert!(reg::READ_PTR_LO == 4);
    assert!(reg::READ_PTR_HI == 5);
    assert!(reg::WRITE_PTR_LO == 6);
    assert!(reg::WRITE_PTR_HI == 7);
};

#[inline(never)]
unsafe extern "C" fn kff_menu_io1_read_and_drive(reg_off: u32) {
    let (byte, advance) = MAILBOX.on_read_io1_fast(reg_off as u8);
    c64_bus::data_bus_write(byte);
    if advance {
        MAILBOX.advance_read_ptr();
    }
}

#[inline(never)]
unsafe extern "C" fn kff_menu_io1_write(control: u32, addr: u32) {
    let data = c64_bus::sample_cpu_write_data();
    if let Some(update) = MAILBOX.on_write(control, addr as u16, data) {
        c64_bus::set_cart_control(update);
    }
}

/// Priority-0 `TIM1_CC_IRQHandler` serving the 16 KB Launcher ROM and `$DE00..$DEFF` Mailbox.
///
/// Uses a zero-push Thumb-2 fast path over the hardware-stacked scratch registers (`r0..r3, r12`):
/// - Syncs `DWT->CYCCNT = TIM1->CNT` immediately and waits until `phi2_high + 4` (absorbing ~20
///   cycles of IRQ-entry jitter and ensuring `A0..A15` and `/IO1` have settled on both genuine
///   C64s and FPGA C64s such as the Commodore 64 Ultimate before sampling `control` then `addr`).
/// - Serves `/ROML`/`/ROMH` and hot `/IO1` (`$DE00` FIFO and `$DE01`/`$DE03`/`$DE09` Mailbox)
///   inline with zero `push`/`pop`, driving `D0..D7` at `TIM1->CNT ≈ 132–142` (~785–845 ns,
///   ~155–215 ns before `PHI2` falls) and holding across the `PHI2` (`PA8`) falling edge.
#[no_mangle]
#[unsafe(naked)]
pub unsafe extern "C" fn kff_menu_bus_handler() {
    naked_asm!(
        // 1. Clear TIM1->SR and latch TIM1->CNT into DWT->CYCCNT immediately.
        "ldr   r0, ={dwt_base}",          // 0xE000_1000 (CYCCNT=+4, COMP0=+0x20)
        "ldr   r1, ={tim1_sr}",           // 0x4001_0010 (SR=+0, CNT=+0x14)
        "movs  r2, #0",
        "str   r2, [r1]",                 // TIM1->SR = 0
        "ldr   r2, [r1, #0x14]",          // TIM1->CNT
        "str   r2, [r0, #0x04]",          // DWT->CYCCNT = cnt

        // 2. Load phi2_high + 4 (sample at real TIM1->CNT ≈ 114–116 PAL / 110–112 NTSC after
        //    A0..A15 and /IO1 settle) and preload GPIO IDR addresses before spinning.
        "ldr   r3, [r0, #0x20]",          // phi2_high = DWT->COMP0
        "adds  r3, #4",
        "add.w r12, r1, #0x10400",        // GPIOB->IDR (A0..A15)
        "add.w r1, r1, #0x10000",         // GPIOA->IDR (control + PA8 PHI2)

        // 3. Synchronize to sample point (absorbs ~20 cycles of IRQ-entry jitter).
        "1:",
        "ldr   r2, [r0, #0x04]",          // DWT->CYCCNT
        "cmp   r2, r3",
        "blo   1b",

        // 4. Sample control first (GPIOA->IDR), then address (GPIOB->IDR) matching stock KFF order.
        "ldr   r3, [r1]",                 // control = GPIOA->IDR
        "ldr   r2, [r12]",                // addr = GPIOB->IDR

        // 5. Fast-path READ (PA0 R/W == 1 falls through; write branches cold).
        "lsls  r12, r3, #31",
        "bpl   5f",

        // 6. Fast-path /ROML or /ROMH read (PA6/PA7 active-low falls through).
        "mvn   r12, r3",
        "tst   r12, #0xC0",
        "beq   4f",

        // 7. Serve 16 KB Launcher ROM from zero-wait-state CCMRAM (CRT_RAM_BUF),
        //    remapping $8000..$8008 to the virtual CBM80 header at +0x14.
        "bfc   r2, #14, #18",             // off = addr & 0x3FFF
        "cmp   r2, #{cbm80_len}",
        "it    lo",
        "addlo r2, #{cbm80_off}",
        "ldr   r3, ={crt_ram}",
        "ldrb  r2, [r3, r2]",             // byte = CRT_RAM_BUF[off]
        "add.w r12, r1, #0x7F0",          // GPIOC_BASE
        "strb  r2, [r12, #0x14]",         // GPIOC->ODR = byte
        "movw  r3, #0x5555",
        "strh  r3, [r12]",                // GPIOC->MODER = 0x5555 (drive D0..D7)

        // 8. Hold D0..D7 across the PHI2 (PA8) falling edge (16x unrolled 4-cycle
        //    poll spanning ~64 cycles before checking the 210-tick DWT timeout).
        "2:",
        "ldr   r2, [r0, #0x04]",          // start = DWT->CYCCNT
        "3:",
        ".rept 16",
        "ldr   r3, [r1]",                 // GPIOA->IDR
        "lsls  r3, r3, #23",              // bit 8 (PA8) -> N flag
        "bpl   6f",                       // PA8 == 0 -> release D0..D7 immediately
        ".endr",
        "ldr   r3, [r0, #0x04]",          // DWT->CYCCNT
        "subs  r3, r3, r2",
        "cmp   r3, #{phi2_timeout}",
        "blo   3b",

        "6:",
        "movs  r3, #0",
        "strh  r3, [r12]",                // GPIOC->MODER = 0x0000 (high-Z)
        "bx    lr",

        // Cold path: /IO1 ($DE00..$DEFF) read or non-cartridge read exit.
        "4:",
        "lsls  r12, r3, #30",             // bit 1 (/IO1, active-low) -> N flag
        "bmi   7f",
        "uxtb  r2, r2",                   // reg_off = addr & 0xFF
        "cbz   r2, 8f",                   // $DE00 (KFF_DATA FIFO) -> fast inline
        "subs  r3, r2, #4",
        "cmp   r3, #4",
        "blo   9f",                       // $DE04..$DE07 (FIFO ptrs) -> cold helper
        "ldr   r3, ={kff_menu}",
        "ldrb  r2, [r3, r2]",             // byte = KFF_MENU.kff_ram[reg_off]
        "add.w r12, r1, #0x7F0",          // GPIOC_BASE
        "strb  r2, [r12, #0x14]",         // GPIOC->ODR = byte
        "movw  r3, #0x5555",
        "strh  r3, [r12]",                // GPIOC->MODER = 0x5555 (drive D0..D7)
        "b     2b",

        // Fast inline $DE00 (KFF_DATA) FIFO read: drive D0..D7 first, advance read_ptr in hold window.
        "8:",
        "ldr   r3, ={kff_menu}",
        "ldrh  r2, [r3, #{read_ptr_off}]",// ptr = KFF_MENU.read_ptr
        "ldr   r12, ={dat_buf}",
        "ldrb  r2, [r12, r2]",            // byte = DAT_BUFFER[ptr]
        "add.w r12, r1, #0x7F0",          // GPIOC_BASE
        "strb  r2, [r12, #0x14]",         // GPIOC->ODR = byte
        "movw  r2, #0x5555",
        "strh  r2, [r12]",                // GPIOC->MODER = 0x5555 (drive D0..D7)
        "ldrh  r2, [r3, #{read_ptr_off}]",
        "adds  r2, #1",
        "strh  r2, [r3, #{read_ptr_off}]",// read_ptr = ptr.wrapping_add(1)
        "b     2b",

        // Rare $DE04..$DE07 FIFO pointer reads via Rust helper.
        "9:",
        "push  {{r0, r1, r4, lr}}",       // 8-byte aligned; preserves DWT_BASE, GPIOA_IDR, EXC_RETURN
        "mov   r0, r2",                   // arg0 = reg_off (already uxtb)
        "bl    {io1_read}",               // drives D0..D7
        "pop   {{r0, r1, r4, lr}}",
        "add.w r12, r1, #0x7F0",          // GPIOC_BASE
        "b     2b",

        // Cold path: /IO1 ($DE00..$DEFF) write or non-cartridge write exit.
        "5:",
        "lsls  r12, r3, #30",             // bit 1 (/IO1, active-low) -> N flag
        "bmi   7f",
        "mov   r0, r3",                   // arg0 = control
        "mov   r1, r2",                   // arg1 = addr
        "b     {io1_write}",              // tail-call; callee return triggers EXC_RETURN

        "7:",
        "bx    lr",

        dwt_base = const regs::scs::DWT_CTRL,
        tim1_sr = const regs::tim1::SR,
        cbm80_len = const CBM80_HEADER_LEN,
        cbm80_off = const CBM80_HEADER_OFFSET,
        read_ptr_off = const KffMenuState::READ_PTR_OFFSET,
        phi2_timeout = const c64_bus::PHI2_FALL_TIMEOUT_TICKS,
        crt_ram = sym memory::CRT_RAM_BUF,
        kff_menu = sym KFF_MENU,
        dat_buf = sym memory::DAT_BUFFER,
        io1_read = sym kff_menu_io1_read_and_drive,
        io1_write = sym kff_menu_io1_write,
    );
}

struct Stm32Host {
    sd: SdioCard,
    video_standard: VideoStandard,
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
            video_standard: self.video_standard,
            phi2_ticks: c64_bus::phi2_period_ticks(),
            phi2_offset: self.phi2_offset,
        }
    }

    fn disable_bus(&mut self) {
        c64_bus::disable_bus();
    }

    fn restore_bus(&mut self) {
        c64_bus::set_cart_control(LAUNCHER_CART_CTRL);
        self.video_standard = c64_bus::enable_bus_and_release_reset(self.phi2_offset);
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
            if std != self.video_standard {
                self.video_standard = std;
                c64_bus::apply_bus_timing_live(std, self.phi2_offset);
            }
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
        video_standard,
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
