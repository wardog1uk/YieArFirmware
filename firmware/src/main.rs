#![no_std]
#![no_main]

mod boot;
mod memory;

use core::panic::PanicInfo;
use kff_core::bus::{CartControlUpdate, CartMode, VideoStandard};
use kff_core::fat::{DirEntry, DirId, FatError, FatType, FatVolume, FileKind};
use kff_core::mappers::kff_menu::KffMenuState;
use kff_core::memory_map::UPD_SIZE;
use kff_core::petscii::ascii_to_screen_code;
use kff_core::protocol::{
    cmd, dir_flags, dir_page_window, format_dir_row, format_parent_row, format_screen_padded,
    reply, StatusPacket, FW_VERSION_BYTE, PAGE_ENTRIES, PATH_DISPLAY_WIDTH,
};
use kff_core::upd::{validate_upd_ptr, UpdError, FW_NAME_SIZE};
use kff_hal::{c64_bus, clock, flash, gpio, regs, sdio::SdioCard};

const MAX_DIR_DEPTH: usize = 8;

/// Interrupt-safe mailbox state residing in zero-wait-state CCMRAM `.bss` (256 bytes).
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
        let (byte, advance) = unsafe { self.menu.on_read_fast(control, addr, self.rom, self.dat) }?;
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
        (control & kff_core::bus::ctrl::IO1) == 0
    }

    #[inline(always)]
    fn on_write(&mut self, control: u32, addr: u16, data: u8) {
        if let Some(update) = unsafe { self.menu.on_write(control, addr, data, self.dat) } {
            c64_bus::set_cart_control(update);
        }
    }
}

/// Priority-0 `TIM1_CC_IRQHandler` serving the 16 KB Launcher ROM and `$DE00..$DEFF` mailbox.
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

fn send_screen_banner(menu: &KffMenuState, dat: *mut u8, command: u8, msg_ascii: &[u8]) {
    let len = msg_ascii.len().min(120);
    let mut buf = [0x20u8; 121];
    buf[0] = len as u8;
    for (i, &b) in msg_ascii[..len].iter().enumerate() {
        buf[1 + i] = ascii_to_screen_code(b);
    }
    menu.set_write_ptr(0);
    unsafe { menu.stm_write_fifo(dat, &buf[..1 + len]) };
    menu.set_command(command);
    let _ = wait_for_reply(menu, command);
}

fn format_path_display(names: &[[u8; 12]; MAX_DIR_DEPTH], lens: &[u8; MAX_DIR_DEPTH], depth: usize) -> [u8; PATH_DISPLAY_WIDTH] {
    let mut ascii = [b' '; PATH_DISPLAY_WIDTH];
    let mut pos = 0usize;
    ascii[pos] = b'/';
    pos += 1;
    for d in 0..depth {
        let len = lens[d] as usize;
        if pos + len + 1 >= PATH_DISPLAY_WIDTH {
            break;
        }
        ascii[pos..pos + len].copy_from_slice(&names[d][..len]);
        pos += len;
        ascii[pos] = b'/';
        pos += 1;
    }
    format_screen_padded::<PATH_DISPLAY_WIDTH>(&ascii[..pos])
}

fn upd_error_message(err: UpdError) -> &'static [u8] {
    match err {
        UpdError::InvalidLength(_) => b"UPD error: file must be 64 KB",
        UpdError::InvalidStackPointer(_) => b"UPD error: bad ARM stack ptr",
        UpdError::InvalidResetHandler(_) => b"UPD error: bad ARM reset vec",
        UpdError::InvalidC64ResetVector(_) => b"UPD error: bad C64 reset vec",
        UpdError::MissingCompatMarker => b"UPD error: missing KFF marker",
        UpdError::IncompatibleNtscStockVersion => b"Blocked: PAL-only v1.0/v1.1",
    }
}

fn handle_status_screen(menu: &KffMenuState, dat: *mut u8, is_ntsc: bool, phi2_offset: i8) {
    let mut ping_count: u16 = 0;
    let mut last_echo: u8 = 0x00;

    loop {
        let pkt = StatusPacket {
            is_ntsc,
            phi2_ticks: c64_bus::phi2_period_ticks(),
            phi2_offset,
            ping_count,
            last_echo,
            fw_version: FW_VERSION_BYTE,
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
            _ => break,
        }
    }
}

fn handle_upd_selection(
    menu: &KffMenuState,
    dat: *mut u8,
    sd: &mut SdioCard,
    vol: &FatVolume,
    entry: &DirEntry,
    is_ntsc: bool,
) {
    if entry.size as usize != UPD_SIZE {
        send_screen_banner(menu, dat, cmd::WARNING, b"UPD error: file must be 64 KB");
        return;
    }

    // Pass 1: Read full 64 KB into DAT_BUFFER and validate structure + compat marker in RAM.
    let read_res = unsafe { vol.read_file_into_ptr(sd, entry, dat, UPD_SIZE) };
    let read_len = match read_res {
        Ok(n) => n,
        Err(_) => {
            send_screen_banner(menu, dat, cmd::WARNING, b"SD read error loading UPD");
            return;
        }
    };

    let info = match unsafe { validate_upd_ptr(dat, read_len, is_ntsc) } {
        Ok(info) => info,
        Err(err) => {
            send_screen_banner(menu, dat, cmd::WARNING, upd_error_message(err));
            return;
        }
    };

    // Prompt user on C64 with decoded firmware name (uses DAT_BUFFER[0..21] for FIFO transfer).
    let mut confirm_payload = [0x20u8; 1 + FW_NAME_SIZE];
    confirm_payload[0] = info.name_len as u8;
    let screen_name = format_screen_padded::<FW_NAME_SIZE>(info.name_bytes());
    confirm_payload[1..1 + FW_NAME_SIZE].copy_from_slice(&screen_name);

    menu.set_write_ptr(0);
    unsafe { menu.stm_write_fifo(dat, &confirm_payload) };
    menu.set_command(cmd::UPD_CONFIRM);

    if wait_for_reply(menu, cmd::UPD_CONFIRM) != reply::CONFIRM_OK {
        return;
    }

    // Notify C64 that flashing is starting and wait for C64 to park cleanly.
    menu.set_command(cmd::UPD_FLASHING);
    let _ = wait_for_reply(menu, cmd::UPD_FLASHING);

    // Disable C64 bus IRQ before Pass 2 load so DAT_BUFFER is 100% exclusive to STM32.
    c64_bus::disable_bus();

    // Pass 2: Re-read clean 64 KB `.upd` image from SD into DAT_BUFFER and re-verify before erase.
    let reread_ok = match unsafe { vol.read_file_into_ptr(sd, entry, dat, UPD_SIZE) } {
        Ok(n) => unsafe { validate_upd_ptr(dat, n, is_ntsc).is_ok() },
        Err(_) => false,
    };

    if !reread_ok {
        // Safe abort: no Flash sector was erased yet.
        let _ = c64_bus::enable_bus_and_release_reset(0);
        send_screen_banner(menu, dat, cmd::WARNING, b"UPD verify failed before erase");
        return;
    }

    sd.deinit();
    c64_bus::set_reset(true);

    // Erase Sectors 0..=3, program all 65,536 bytes from SRAM1, and verify readback.
    let flashed = unsafe { flash::program_upd_sectors(dat) };
    if flashed {
        gpio::led_off();
        memory::set_menu_signature();
        regs::system_reset();
    } else {
        // Flash write/verify failed: signal hard fault via rapid LED blink.
        loop {
            gpio::led_toggle();
            clock::delay_ms(60);
        }
    }
}

fn hex_nibble(n: u8) -> u8 {
    if n < 10 {
        b'0' + n
    } else {
        b'A' + (n - 10)
    }
}

fn format_sdio_err(sta: u32) -> [u8; 32] {
    let mut msg = *b"SDIO read error  STA=$00000000  ";
    for i in 0..8 {
        let shift = (7 - i) * 4;
        msg[22 + i] = hex_nibble(((sta >> shift) & 0xF) as u8);
    }
    msg
}

fn mount_sd_and_fat(menu: &KffMenuState, dat: *mut u8, sd: &mut SdioCard) -> FatVolume {
    let mut last_state: u8 = 0;
    loop {
        if sd.init().is_ok() {
            match FatVolume::mount(sd) {
                Ok(vol) => return vol,
                Err(FatError::UnsupportedExFat) => {
                    sd.deinit();
                    if last_state != 2 {
                        send_screen_banner(
                            menu,
                            dat,
                            cmd::MESSAGE,
                            b"exFAT not supported. Format SD as FAT32",
                        );
                        last_state = 2;
                    }
                }
                Err(FatError::IoError) => {
                    let sta = sd.last_sta();
                    sd.deinit();
                    if last_state != 4 {
                        let msg = format_sdio_err(sta);
                        send_screen_banner(menu, dat, cmd::MESSAGE, &msg);
                        last_state = 4;
                    }
                }
                Err(FatError::UnsupportedFat12) => {
                    sd.deinit();
                    if last_state != 5 {
                        send_screen_banner(
                            menu,
                            dat,
                            cmd::MESSAGE,
                            b"FAT12 not supported (use FAT16/FAT32)",
                        );
                        last_state = 5;
                    }
                }
                Err(FatError::UnsupportedSectorSize) => {
                    sd.deinit();
                    if last_state != 6 {
                        send_screen_banner(
                            menu,
                            dat,
                            cmd::MESSAGE,
                            b"Unsupported SD sector size (!= 512 B)",
                        );
                        last_state = 6;
                    }
                }
                Err(_) => {
                    sd.deinit();
                    if last_state != 3 {
                        send_screen_banner(
                            menu,
                            dat,
                            cmd::MESSAGE,
                            b"No FAT16/FAT32 volume found on SD card",
                        );
                        last_state = 3;
                    }
                }
            }
        } else if last_state != 1 {
            send_screen_banner(
                menu,
                dat,
                cmd::MESSAGE,
                b"Please insert a FAT16/FAT32 SD card...",
            );
            last_state = 1;
        }
        clock::delay_ms(600);
    }
}

/// Milestone 2 entrypoint:
/// - Configures 168 MHz clocks, safe pins, `TIM1` `PHI2` tracking, and `EXTI4` Menu button
/// - Boots C64 launcher, handshakes `CMD_SYNC`, mounts 4-bit SDIO + read-only FAT16/FAT32
/// - Runs paged file browser with subdirectory traversal, hardware status screen, and `.upd` updater
#[no_mangle]
pub extern "C" fn kff_main() -> ! {
    clock::configure_system_clocks();
    gpio::init_safe_pins();
    c64_bus::init_interface();

    let _warm_menu_boot = memory::take_menu_signature();
    let _ = core::hint::black_box(memory::CRT_RAM_BUF.as_ptr());

    let menu = &KFF_MENU;
    let dat = memory::dat_buffer_ptr();

    menu.init();
    c64_bus::set_cart_control(CartControlUpdate {
        mode: CartMode::Ultimax,
        led_on: true,
    });
    c64_bus::install_bus_handler(kff_menu_bus_handler);
    c64_bus::enable_menu_button_irq();

    let phi2_offset: i8 = 0;
    let std = c64_bus::enable_bus_and_release_reset(phi2_offset);
    let is_ntsc = std == VideoStandard::Ntsc;

    // 1. Handshake with C64 Launcher
    menu.set_command(cmd::SYNC);
    let _ = wait_for_reply(menu, cmd::SYNC);

    // 2. Mount MicroSD (4-bit SDIO @ 12 MHz) and FAT16/FAT32 volume
    let mut sd = SdioCard::new();
    let vol = mount_sd_and_fat(menu, dat, &mut sd);

    // 3. Paged SD Browser Loop
    let mut dir_stack = [vol.root_dir(); MAX_DIR_DEPTH + 1];
    let mut dir_names = [[0u8; 12]; MAX_DIR_DEPTH];
    let mut dir_name_lens = [0u8; MAX_DIR_DEPTH];
    let mut depth: usize = 0;
    let mut page: usize = 0;
    let mut selected: u8 = 0;
    let mut entries = [DirEntry::empty(); PAGE_ENTRIES];

    loop {
        let in_subdir = depth > 0;
        let (row0_is_parent, fat_skip, fat_cap) = dir_page_window(in_subdir, page);

        let (fat_count, has_more) = match vol.list_page(
            &mut sd,
            dir_stack[depth],
            fat_skip,
            &mut entries[..fat_cap],
        ) {
            Ok(res) => res,
            Err(_) => {
                send_screen_banner(menu, dat, cmd::WARNING, b"SD read error listing dir");
                depth = 0;
                page = 0;
                selected = 0;
                continue;
            }
        };

        let total_rows = (if row0_is_parent { 1 } else { 0 }) + fat_count;
        if total_rows == 0 {
            selected = 0;
        } else if (selected as usize) >= total_rows {
            selected = (total_rows - 1) as u8;
        }

        let mut flags = 0u8;
        if page > 0 {
            flags |= dir_flags::HAS_PREV;
        }
        if has_more {
            flags |= dir_flags::HAS_NEXT;
        }
        if in_subdir {
            flags |= dir_flags::IN_SUBDIR;
        }
        if is_ntsc {
            flags |= dir_flags::IS_NTSC;
        }
        if vol.fat_type == FatType::Fat32 {
            flags |= dir_flags::IS_FAT32;
        }

        let path_screen = format_path_display(&dir_names, &dir_name_lens, depth);

        menu.set_write_ptr(0);
        unsafe {
            menu.stm_write_fifo(dat, &[flags, total_rows as u8, selected, page as u8]);
            menu.stm_write_fifo(dat, &path_screen);
            if row0_is_parent {
                menu.stm_write_fifo(dat, &format_parent_row());
            }
            for entry in &entries[..fat_count] {
                menu.stm_write_fifo(dat, &format_dir_row(entry));
            }
        }
        menu.set_command(cmd::DIR_PAGE);

        match wait_for_reply(menu, cmd::DIR_PAGE) {
            reply::DIR_NEXT => {
                if has_more {
                    page += 1;
                    selected = 0;
                }
            }
            reply::DIR_PREV => {
                if page > 0 {
                    page -= 1;
                    selected = 0;
                }
            }
            reply::DIR_UP => {
                if depth > 0 {
                    depth -= 1;
                    page = 0;
                    selected = 0;
                }
            }
            reply::SELECT => {
                let mut rx = [0u8; 1];
                unsafe { menu.stm_read_fifo(dat, &mut rx) };
                let idx = rx[0] as usize;
                selected = rx[0];
                if row0_is_parent && idx == 0 {
                    depth -= 1;
                    page = 0;
                    selected = 0;
                } else {
                    let fat_idx = idx - if row0_is_parent { 1 } else { 0 };
                    if fat_idx < fat_count {
                        let chosen = entries[fat_idx];
                        if chosen.is_dir {
                            if depth < MAX_DIR_DEPTH && chosen.first_cluster >= 2 {
                                let name = chosen.name_bytes();
                                let nlen = name.len().min(12);
                                dir_names[depth][..nlen].copy_from_slice(&name[..nlen]);
                                dir_name_lens[depth] = nlen as u8;
                                depth += 1;
                                dir_stack[depth] = DirId::Cluster(chosen.first_cluster);
                                page = 0;
                                selected = 0;
                            }
                        } else if chosen.kind == FileKind::Upd {
                            handle_upd_selection(menu, dat, &mut sd, &vol, &chosen, is_ntsc);
                        } else {
                            send_screen_banner(
                                menu,
                                dat,
                                cmd::WARNING,
                                b"Milestone 2: select a .UPD or DIR",
                            );
                        }
                    }
                }
            }
            reply::STATUS => {
                handle_status_screen(menu, dat, is_ntsc, phi2_offset);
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
