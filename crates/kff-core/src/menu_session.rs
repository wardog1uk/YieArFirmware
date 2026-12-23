//! Cartridge-side **Menu Session** driving the **Launcher** over the real **Mailbox**.
//!
//! Owns the full Milestone 2 lifecycle:
//! - Initial `CMD_SYNC` handshake with the C64 **Launcher**
//! - Storage initialization and FAT16/FAT32 mount retry with error deduplication
//! - Paged directory browser with 8-level subdirectory traversal and screen-code framing
//! - Hardware diagnostics screen (`CMD_STATUS` + interactive `PING` echo)
//! - Two-pass `.upd` validation, confirmation, bus suspension, and Flash commit gating

use crate::bus::VideoStandard;
use crate::fat::{BlockDevice, DirEntry, DirId, FatError, FatType, FatVolume, FileKind};
use crate::mappers::kff_menu::{Mailbox, PendingReply};
use crate::memory_map::UPD_SIZE;
use crate::petscii::ascii_to_screen_code;
use crate::protocol::{
    cmd, dir_flags, reply, StatusPacket, FW_VERSION_BYTE, MAX_BANNER_LEN, PAGE_ENTRIES,
    PATH_DISPLAY_WIDTH, ROW_WIDTH, TXT_PAGE_ROWS,
};
use crate::shared_buffer::DatBuffer;
use crate::text::TextPager;
use crate::upd::{validate_upd, UpdError, FW_NAME_SIZE};

const MAX_DIR_DEPTH: usize = 8;
const MOUNT_RETRY_DELAY_MS: u32 = 600;

/// Snapshot of C64 bus timing and video standard supplied by the host adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BusInfo {
    pub video_standard: VideoStandard,
    pub phi2_ticks: u16,
    pub phi2_offset: i8,
}

impl Default for BusInfo {
    fn default() -> Self {
        Self {
            video_standard: VideoStandard::Pal,
            phi2_ticks: 170,
            phi2_offset: 0,
        }
    }
}

/// Zero-cost proof token constructible only inside `menu_session` after Pass-1 validation,
/// user confirmation, `CMD_UPD_FLASHING` park, `assert_c64_reset()`, `disable_bus()`,
/// Pass-2 re-read and re-validation, and `storage_deinit()`.
#[repr(transparent)]
pub struct VerifiedUpd<'a>(&'a DatBuffer);

impl<'a> VerifiedUpd<'a> {
    #[inline(always)]
    pub fn dat(&self) -> &'a DatBuffer {
        self.0
    }

    #[inline(always)]
    pub fn as_ptr(&self) -> *const u8 {
        self.0.as_ptr()
    }
}

/// Single static hardware seam injected into [`MenuSession`] (`ports & adapters`).
///
/// Extends [`BlockDevice`] for 512-byte sector reads and never diverges (`-> !`); terminal
/// reset and fault policy belong to the caller interpreting [`MenuExit`].
pub trait MenuHost: BlockDevice {
    /// Initializes block storage (e.g. 4-bit SDIO @ 12 MHz). Returns `true` when ready.
    fn storage_init(&mut self) -> bool;

    /// Deinitializes block storage after a failed FAT mount or before Flash programming.
    fn storage_deinit(&mut self);

    /// Hardware diagnostic status word sampled immediately after `FatError::IoError` and
    /// before `storage_deinit()` (STM32 `SDIO->STA`). Defaults to `0`.
    fn storage_error_code(&self) -> u32 {
        0
    }

    /// Returns C64 video standard, live `PHI2` period ticks, and configured offset.
    fn bus_info(&self) -> BusInfo {
        BusInfo::default()
    }

    /// Masks C64 bus IRQs so `DAT_BUFFER` is exclusive to the MCU during `.upd` Pass 2.
    /// Called only after [`Self::assert_c64_reset`] so the C64 never executes ROM without bus service.
    fn disable_bus(&mut self);

    /// Restores Ultimax cartridge mode, re-enables C64 bus IRQs, and releases `/RESET`
    /// after a safe Pass-2 abort (zero Flash sectors erased) so the **Launcher** reboots
    /// cleanly and re-syncs over the **Mailbox**.
    fn restore_bus(&mut self);

    /// Asserts C64 `/RESET` before disabling the cartridge bus for `.upd` Pass 2 and Flash programming.
    fn assert_c64_reset(&mut self);

    /// Erases Flash Sectors `0..=3`, programs 65,536 bytes from `image`, and verifies readback.
    /// Returns `true` iff erase, program, and readback verification all succeed.
    fn program_upd(&mut self, image: VerifiedUpd<'_>) -> bool;

    /// Sleeps `ms` milliseconds (invoked only by [`MenuSession::run`] on [`SessionStep::MountRetry`]).
    fn delay_ms(&mut self, _ms: u32) {}

    /// Re-measures live `PHI2` and updates `TIM1`/`DWT` bus timing at discrete lifecycle
    /// boundaries (post-sync, post-reset resync, and HW Diagnostics entry/refresh), avoiding
    /// continuous idle `TIM1`/`APB2` polling.
    fn recalibrate_bus_clock(&mut self) {}
}

/// Outcome of one non-blocking [`MenuSession::step`] advancement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStep {
    /// Posted `cmd` on `$DE01` and awaiting a **Launcher** reply.
    WaitingReply(u8),
    /// Storage mount failed and requests a backoff of `delay_ms` before retrying.
    MountRetry { delay_ms: u32 },
    /// Session reached a terminal lifecycle exit.
    Exited(MenuExit),
}

/// Typed terminal outcome of a [`MenuSession`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuExit {
    /// **Launcher** sent `reply::RESET` from the directory browser or status screen.
    RebootToMenu,
    /// Two-pass `.upd` validation and Flash Sector `0..=3` programming + readback succeeded.
    FlashComplete,
    /// Flash erase, program, or readback verification failed.
    FlashFailed,
}

#[derive(Clone, Copy)]
enum Phase {
    Start,
    WaitSync(PendingReply),
    WaitResync(PendingReply),
    WaitRecoverySync {
        pending: PendingReply,
        warning: &'static [u8],
    },
    Mounting {
        last_state: u8,
    },
    WaitMountBanner {
        pending: PendingReply,
        last_state: u8,
    },
    WaitDirPage {
        pending: PendingReply,
        row0_is_parent: bool,
        fat_count: u8,
        has_more: bool,
    },
    WaitStatus {
        pending: PendingReply,
        ping_count: u16,
    },
    WaitTxtPage {
        pending: PendingReply,
        entry_idx: u8,
        page: u16,
        has_more: bool,
    },
    WaitUpdConfirm {
        pending: PendingReply,
        entry_idx: u8,
    },
    WaitUpdFlashing {
        pending: PendingReply,
        entry_idx: u8,
    },
    WaitWarning {
        pending: PendingReply,
    },
    Exited(MenuExit),
}

/// Cartridge-side **Menu Session** driving the real **Mailbox** and 64 KB [`DatBuffer`].
pub struct MenuSession<'a> {
    mailbox: Mailbox<'a>,
    phase: Phase,
    volume: Option<FatVolume>,
    dir_stack: [DirId; MAX_DIR_DEPTH + 1],
    dir_names: [[u8; 12]; MAX_DIR_DEPTH],
    dir_name_lens: [u8; MAX_DIR_DEPTH],
    depth: usize,
    page: usize,
    selected: u8,
    entries: [DirEntry; PAGE_ENTRIES],
}

impl<'a> MenuSession<'a> {
    /// Creates a new **Menu Session** bound to `mailbox`. Does not perform I/O until stepped.
    pub fn new(mailbox: Mailbox<'a>) -> Self {
        Self {
            mailbox,
            phase: Phase::Start,
            volume: None,
            dir_stack: [DirId::Fat16Root; MAX_DIR_DEPTH + 1],
            dir_names: [[0u8; 12]; MAX_DIR_DEPTH],
            dir_name_lens: [0u8; MAX_DIR_DEPTH],
            depth: 0,
            page: 0,
            selected: 0,
            entries: [DirEntry::empty(); PAGE_ENTRIES],
        }
    }

    /// Drives [`Self::step`] until a [`MenuExit`] is reached, delegating mount backoffs to
    /// [`MenuHost::delay_ms`].
    pub fn run<H: MenuHost>(&mut self, host: &mut H) -> MenuExit {
        loop {
            match self.step(host) {
                SessionStep::WaitingReply(_) => {}
                SessionStep::MountRetry { delay_ms } => host.delay_ms(delay_ms),
                SessionStep::Exited(exit) => return exit,
            }
        }
    }

    /// Advances the **Menu Session** by one non-blocking transition.
    ///
    /// Never sleeps (`host.delay_ms` is not called) and never spins waiting for `$DE01`.
    pub fn step<H: MenuHost>(&mut self, host: &mut H) -> SessionStep {
        // Handle C64-side resets that re-entered the Launcher via virtual CBM80 in 16K mode
        // (e.g. Commodore 64 Ultimate's post-release internal reset or a manual C64 reset).
        // `take_resync_requested()` clears the flag *before* `post(cmd::SYNC)` so a subsequent
        // reset preempting between the two simply triggers a harmless idempotent re-post.
        if !matches!(self.phase, Phase::Start | Phase::Exited(_))
            && self.mailbox.take_resync_requested()
        {
            // Recalibrate immediately so a cold-boot NTSC->PAL PLL switch on the C64 Ultimate
            // updates TIM1/DWT to PAL timing *before* the restarted Launcher polls CMD_SYNC.
            host.recalibrate_bus_clock();
            let pending = self.mailbox.post(cmd::SYNC);
            self.phase = match self.phase {
                Phase::WaitSync(_) => Phase::WaitSync(pending),
                Phase::WaitRecoverySync { warning, .. } => {
                    Phase::WaitRecoverySync { pending, warning }
                }
                _ => Phase::WaitResync(pending),
            };
            return SessionStep::WaitingReply(pending.command());
        }

        match self.phase {
            Phase::Start => {
                let _ = self.mailbox.take_resync_requested();
                let pending = self.mailbox.post(cmd::SYNC);
                self.phase = Phase::WaitSync(pending);
                SessionStep::WaitingReply(pending.command())
            }
            Phase::WaitSync(pending) => {
                if self.mailbox.poll_reply(pending).is_none() {
                    return SessionStep::WaitingReply(pending.command());
                }
                host.recalibrate_bus_clock();
                self.try_mount(host, 0)
            }
            Phase::WaitResync(pending) => {
                if self.mailbox.poll_reply(pending).is_none() {
                    return SessionStep::WaitingReply(pending.command());
                }
                if self.volume.is_some() {
                    self.load_dir_page(host)
                } else {
                    self.try_mount(host, 0)
                }
            }
            Phase::WaitRecoverySync { pending, warning } => {
                if self.mailbox.poll_reply(pending).is_none() {
                    return SessionStep::WaitingReply(pending.command());
                }
                self.post_warning(warning)
            }
            Phase::Mounting { last_state } => self.try_mount(host, last_state),
            Phase::WaitMountBanner {
                pending,
                last_state,
            } => {
                if self.mailbox.poll_reply(pending).is_none() {
                    return SessionStep::WaitingReply(pending.command());
                }
                self.phase = Phase::Mounting { last_state };
                SessionStep::MountRetry {
                    delay_ms: MOUNT_RETRY_DELAY_MS,
                }
            }
            Phase::WaitDirPage {
                pending,
                row0_is_parent,
                fat_count,
                has_more,
            } => {
                let Some(mut rep) = self.mailbox.poll_reply(pending) else {
                    return SessionStep::WaitingReply(pending.command());
                };
                match rep.code() {
                    reply::DIR_NEXT => {
                        if has_more {
                            self.page += 1;
                            self.selected = 0;
                        }
                        self.load_dir_page(host)
                    }
                    reply::DIR_PREV => {
                        if self.page > 0 {
                            self.page -= 1;
                            self.selected = 0;
                        }
                        self.load_dir_page(host)
                    }
                    reply::DIR_UP => {
                        if self.depth > 0 {
                            self.depth -= 1;
                            self.page = 0;
                            self.selected = 0;
                        }
                        self.load_dir_page(host)
                    }
                    reply::SELECT => {
                        let idx_u8 = rep.read_u8();
                        let idx = idx_u8 as usize;
                        self.selected = idx_u8;
                        if row0_is_parent && idx == 0 {
                            self.depth -= 1;
                            self.page = 0;
                            self.selected = 0;
                            self.load_dir_page(host)
                        } else {
                            let fat_idx = idx - usize::from(row0_is_parent);
                            if fat_idx < fat_count as usize {
                                let chosen = self.entries[fat_idx];
                                if chosen.is_dir {
                                    if self.depth < MAX_DIR_DEPTH && chosen.first_cluster >= 2 {
                                        let name = chosen.name_bytes();
                                        let nlen = name.len().min(12);
                                        self.dir_names[self.depth][..nlen]
                                            .copy_from_slice(&name[..nlen]);
                                        self.dir_name_lens[self.depth] = nlen as u8;
                                        self.depth += 1;
                                        self.dir_stack[self.depth] =
                                            DirId::Cluster(chosen.first_cluster);
                                        self.page = 0;
                                        self.selected = 0;
                                    }
                                    self.load_dir_page(host)
                                } else if chosen.kind == FileKind::Upd {
                                    self.begin_upd_selection(host, fat_idx as u8)
                                } else if chosen.kind == FileKind::Txt {
                                    self.load_txt_page(host, fat_idx as u8, 0)
                                } else {
                                    self.post_warning(b"Select a .UPD, .TXT, or DIR")
                                }
                            } else {
                                self.load_dir_page(host)
                            }
                        }
                    }
                    reply::STATUS => self.post_status(host, 0, 0),
                    reply::RESET => self.finish(MenuExit::RebootToMenu),
                    _ => self.load_dir_page(host),
                }
            }
            Phase::WaitStatus {
                pending,
                ping_count,
            } => {
                let Some(mut rep) = self.mailbox.poll_reply(pending) else {
                    return SessionStep::WaitingReply(pending.command());
                };
                match rep.code() {
                    reply::PING => {
                        let rx = rep.read_u8();
                        let next_ping = ping_count.wrapping_add(1);
                        let next_echo = rx ^ 0x5A;
                        self.post_status(host, next_ping, next_echo)
                    }
                    reply::RESET => self.finish(MenuExit::RebootToMenu),
                    _ => self.load_dir_page(host),
                }
            }
            Phase::WaitTxtPage {
                pending,
                entry_idx,
                page,
                has_more,
            } => {
                let Some(rep) = self.mailbox.poll_reply(pending) else {
                    return SessionStep::WaitingReply(pending.command());
                };
                match rep.code() {
                    reply::DIR_NEXT => {
                        let next_page = if has_more { page.saturating_add(1) } else { page };
                        self.load_txt_page(host, entry_idx, next_page)
                    }
                    reply::DIR_PREV => {
                        let prev_page = page.saturating_sub(1);
                        self.load_txt_page(host, entry_idx, prev_page)
                    }
                    reply::RESET => self.finish(MenuExit::RebootToMenu),
                    _ => self.load_dir_page(host),
                }
            }
            Phase::WaitUpdConfirm { pending, entry_idx } => {
                let Some(rep) = self.mailbox.poll_reply(pending) else {
                    return SessionStep::WaitingReply(pending.command());
                };
                if rep.code() != reply::CONFIRM_OK {
                    return self.load_dir_page(host);
                }
                let pending = self.mailbox.post(cmd::UPD_FLASHING);
                self.phase = Phase::WaitUpdFlashing { pending, entry_idx };
                SessionStep::WaitingReply(pending.command())
            }
            Phase::WaitUpdFlashing { pending, entry_idx } => {
                if self.mailbox.poll_reply(pending).is_none() {
                    return SessionStep::WaitingReply(pending.command());
                }
                self.execute_upd_pass2_and_flash(host, entry_idx)
            }
            Phase::WaitWarning { pending } => {
                if self.mailbox.poll_reply(pending).is_none() {
                    return SessionStep::WaitingReply(pending.command());
                }
                self.load_dir_page(host)
            }
            Phase::Exited(exit) => SessionStep::Exited(exit),
        }
    }

    fn finish(&mut self, exit: MenuExit) -> SessionStep {
        self.phase = Phase::Exited(exit);
        SessionStep::Exited(exit)
    }

    fn send_banner(&self, command: u8, msg_ascii: &[u8]) -> PendingReply {
        let len = msg_ascii.len().min(MAX_BANNER_LEN);
        let mut buf = [0x20u8; 1 + MAX_BANNER_LEN];
        buf[0] = len as u8;
        for (i, &b) in msg_ascii[..len].iter().enumerate() {
            buf[1 + i] = ascii_to_screen_code(b);
        }
        let mut tx = self.mailbox.begin_tx();
        tx.write(&buf[..1 + len]);
        tx.send(command)
    }

    fn post_warning(&mut self, msg_ascii: &[u8]) -> SessionStep {
        let pending = self.send_banner(cmd::WARNING, msg_ascii);
        self.phase = Phase::WaitWarning { pending };
        SessionStep::WaitingReply(pending.command())
    }

    fn post_status<H: MenuHost>(
        &mut self,
        host: &mut H,
        ping_count: u16,
        last_echo: u8,
    ) -> SessionStep {
        host.recalibrate_bus_clock();
        let bus = host.bus_info();
        let pkt = StatusPacket {
            is_ntsc: bus.video_standard == VideoStandard::Ntsc,
            phi2_ticks: bus.phi2_ticks,
            phi2_offset: bus.phi2_offset,
            ping_count,
            last_echo,
            fw_version: FW_VERSION_BYTE,
        };
        let mut tx = self.mailbox.begin_tx();
        tx.write(&pkt.to_bytes());
        let pending = tx.send(cmd::STATUS);
        self.phase = Phase::WaitStatus {
            pending,
            ping_count,
        };
        SessionStep::WaitingReply(pending.command())
    }

    fn try_mount<H: MenuHost>(&mut self, host: &mut H, last_state: u8) -> SessionStep {
        let sdio_msg;
        let (state_code, msg): (u8, &[u8]) = if host.storage_init() {
            match FatVolume::mount(host) {
                Ok(vol) => {
                    self.dir_stack[0] = vol.root_dir();
                    self.depth = 0;
                    self.page = 0;
                    self.selected = 0;
                    self.volume = Some(vol);
                    return self.load_dir_page(host);
                }
                Err(FatError::UnsupportedExFat) => {
                    host.storage_deinit();
                    (2, b"exFAT not supported. Format SD as FAT32")
                }
                Err(FatError::IoError) => {
                    let sta = host.storage_error_code();
                    host.storage_deinit();
                    sdio_msg = format_sdio_err(sta);
                    (4, &sdio_msg)
                }
                Err(FatError::UnsupportedFat12) => {
                    host.storage_deinit();
                    (5, b"FAT12 not supported (use FAT16/FAT32)")
                }
                Err(FatError::UnsupportedSectorSize) => {
                    host.storage_deinit();
                    (6, b"Unsupported SD sector size (!= 512 B)")
                }
                Err(_) => {
                    host.storage_deinit();
                    (3, b"No FAT16/FAT32 volume found on SD card")
                }
            }
        } else {
            (1, b"Please insert a FAT16/FAT32 SD card...")
        };

        if last_state != state_code {
            let pending = self.send_banner(cmd::MESSAGE, msg);
            self.phase = Phase::WaitMountBanner {
                pending,
                last_state: state_code,
            };
            SessionStep::WaitingReply(pending.command())
        } else {
            self.phase = Phase::Mounting { last_state };
            SessionStep::MountRetry {
                delay_ms: MOUNT_RETRY_DELAY_MS,
            }
        }
    }

    fn load_dir_page<H: MenuHost>(&mut self, host: &mut H) -> SessionStep {
        let Some(vol) = self.volume else {
            return self.try_mount(host, 0);
        };

        let in_subdir = self.depth > 0;
        let (row0_is_parent, fat_skip, fat_cap) = dir_page_window(in_subdir, self.page);

        let (fat_count, has_more) = match vol.list_page(
            host,
            self.dir_stack[self.depth],
            fat_skip,
            &mut self.entries[..fat_cap],
        ) {
            Ok(res) => res,
            Err(_) => {
                self.volume = None;
                self.depth = 0;
                self.page = 0;
                self.selected = 0;
                host.storage_deinit();
                return self.post_warning(b"SD read error listing dir");
            }
        };

        let total_rows = usize::from(row0_is_parent) + fat_count;
        if total_rows == 0 {
            self.selected = 0;
        } else if (self.selected as usize) >= total_rows {
            self.selected = (total_rows - 1) as u8;
        }

        let bus = host.bus_info();
        let mut flags = 0u8;
        if self.page > 0 {
            flags |= dir_flags::HAS_PREV;
        }
        if has_more {
            flags |= dir_flags::HAS_NEXT;
        }
        if in_subdir {
            flags |= dir_flags::IN_SUBDIR;
        }
        if bus.video_standard == VideoStandard::Ntsc {
            flags |= dir_flags::IS_NTSC;
        }
        if vol.fat_type == FatType::Fat32 {
            flags |= dir_flags::IS_FAT32;
        }

        let path_screen = format_path_display(&self.dir_names, &self.dir_name_lens, self.depth);

        let mut tx = self.mailbox.begin_tx();
        tx.write(&[flags, total_rows as u8, self.selected, self.page as u8]);
        tx.write(&path_screen);
        if row0_is_parent {
            tx.write(&format_parent_row());
        }
        for entry in &self.entries[..fat_count] {
            tx.write(&format_dir_row(entry));
        }
        let pending = tx.send(cmd::DIR_PAGE);

        self.phase = Phase::WaitDirPage {
            pending,
            row0_is_parent,
            fat_count: fat_count as u8,
            has_more,
        };
        SessionStep::WaitingReply(pending.command())
    }

    fn load_txt_page<H: MenuHost>(
        &mut self,
        host: &mut H,
        entry_idx: u8,
        page: u16,
    ) -> SessionStep {
        let Some(vol) = self.volume else {
            return self.try_mount(host, 0);
        };
        let entry = self.entries[entry_idx as usize];
        let skip_lines = usize::from(page).saturating_mul(TXT_PAGE_ROWS);
        let mut pager = TextPager::new(skip_lines);

        if vol
            .stream_file(host, &entry, |chunk| pager.push_chunk(chunk))
            .is_err()
        {
            return self.post_warning(b"SD read error loading TXT");
        }

        let rendered = pager.finish();
        let bus = host.bus_info();
        let mut flags = 0u8;
        if page > 0 {
            flags |= dir_flags::HAS_PREV;
        }
        if rendered.has_more {
            flags |= dir_flags::HAS_NEXT;
        }
        if bus.video_standard == VideoStandard::Ntsc {
            flags |= dir_flags::IS_NTSC;
        }
        if vol.fat_type == FatType::Fat32 {
            flags |= dir_flags::IS_FAT32;
        }

        let title = format_screen_padded::<PATH_DISPLAY_WIDTH>(entry.name_bytes());
        let [page_lo, page_hi] = page.to_le_bytes();

        let mut tx = self.mailbox.begin_tx();
        tx.write(&[flags, rendered.row_count as u8, page_lo, page_hi]);
        tx.write(&title);
        for row in &rendered.rows[..rendered.row_count] {
            tx.write(row);
        }
        let pending = tx.send(cmd::TXT_PAGE);

        self.phase = Phase::WaitTxtPage {
            pending,
            entry_idx,
            page,
            has_more: rendered.has_more,
        };
        SessionStep::WaitingReply(pending.command())
    }

    fn begin_upd_selection<H: MenuHost>(&mut self, host: &mut H, entry_idx: u8) -> SessionStep {
        let Some(vol) = self.volume else {
            return self.try_mount(host, 0);
        };
        let entry = self.entries[entry_idx as usize];
        if entry.size as usize != UPD_SIZE {
            return self.post_warning(b"UPD error: file must be 64 KB");
        }

        // Pass 1: Read full 64 KB into DAT_BUFFER and validate structure + compat marker in RAM.
        let read_len = match vol.read_file(host, &entry, self.mailbox.dat()) {
            Ok(n) => n,
            Err(_) => return self.post_warning(b"SD read error loading UPD"),
        };

        let is_ntsc = host.bus_info().video_standard == VideoStandard::Ntsc;
        let info = match validate_upd(self.mailbox.dat().prefix(read_len), is_ntsc) {
            Ok(info) => info,
            Err(err) => return self.post_warning(upd_error_message(err)),
        };

        // Prompt user on C64 with decoded firmware name (uses DAT_BUFFER[0..21] for FIFO transfer).
        let mut confirm_payload = [0x20u8; 1 + FW_NAME_SIZE];
        confirm_payload[0] = info.name_len as u8;
        let screen_name = format_screen_padded::<FW_NAME_SIZE>(info.name_bytes());
        confirm_payload[1..1 + FW_NAME_SIZE].copy_from_slice(&screen_name);

        let mut tx = self.mailbox.begin_tx();
        tx.write(&confirm_payload);
        let pending = tx.send(cmd::UPD_CONFIRM);

        self.phase = Phase::WaitUpdConfirm { pending, entry_idx };
        SessionStep::WaitingReply(pending.command())
    }

    fn execute_upd_pass2_and_flash<H: MenuHost>(
        &mut self,
        host: &mut H,
        entry_idx: u8,
    ) -> SessionStep {
        let Some(vol) = self.volume else {
            return self.try_mount(host, 0);
        };
        let entry = self.entries[entry_idx as usize];

        // Assert C64 /RESET before disabling bus IRQs so the 6510 never fetches open-bus
        // opcodes from cartridge ROM while DAT_BUFFER is 100% exclusive to the MCU.
        host.assert_c64_reset();
        host.disable_bus();

        let is_ntsc = host.bus_info().video_standard == VideoStandard::Ntsc;
        let reread_ok = match vol.read_file(host, &entry, self.mailbox.dat()) {
            Ok(n) => validate_upd(self.mailbox.dat().prefix(n), is_ntsc).is_ok(),
            Err(_) => false,
        };

        if !reread_ok {
            // Safe abort: zero Flash sectors were erased.
            // Reset Mailbox mode tracking back to Ultimax and post CMD_SYNC before releasing
            // C64 /RESET so the rebooting Launcher completes its initial sync handshake before
            // receiving the warning banner.
            self.mailbox.reset_mode_to_ultimax();
            let pending = self.mailbox.post(cmd::SYNC);
            host.restore_bus();
            self.phase = Phase::WaitRecoverySync {
                pending,
                warning: b"UPD verify failed before erase",
            };
            return SessionStep::WaitingReply(pending.command());
        }

        host.storage_deinit();

        let flashed = host.program_upd(VerifiedUpd(self.mailbox.dat()));
        if flashed {
            self.finish(MenuExit::FlashComplete)
        } else {
            self.finish(MenuExit::FlashFailed)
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

fn format_path_display(
    names: &[[u8; 12]; MAX_DIR_DEPTH],
    lens: &[u8; MAX_DIR_DEPTH],
    depth: usize,
) -> [u8; PATH_DISPLAY_WIDTH] {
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

/// Formats a `DirEntry` into a 38-byte C64 screen-code row: `[34-char name][space][3-char badge]`.
fn format_dir_row(entry: &DirEntry) -> [u8; ROW_WIDTH] {
    let mut row = [0x20u8; ROW_WIDTH];
    let name = entry.name_bytes();
    let max_name = 34;
    let copy_len = name.len().min(max_name);
    for (i, &b) in name[..copy_len].iter().enumerate() {
        row[i] = ascii_to_screen_code(b);
    }
    let badge = entry.kind.badge();
    for (i, &b) in badge.iter().enumerate() {
        row[35 + i] = ascii_to_screen_code(b);
    }
    row
}

/// Formats a synthetic `".."` parent-directory row (`[34-char name][space][DIR]`).
fn format_parent_row() -> [u8; ROW_WIDTH] {
    let mut row = [0x20u8; ROW_WIDTH];
    row[0] = ascii_to_screen_code(b'.');
    row[1] = ascii_to_screen_code(b'.');
    row[35] = ascii_to_screen_code(b'D');
    row[36] = ascii_to_screen_code(b'I');
    row[37] = ascii_to_screen_code(b'R');
    row
}

/// Computes the FAT slice parameters for a browser page: `(row0_is_parent, fat_skip, fat_cap)`.
const fn dir_page_window(in_subdir: bool, page: usize) -> (bool, usize, usize) {
    let row0_is_parent = in_subdir && page == 0;
    let fat_skip = if !in_subdir {
        page * PAGE_ENTRIES
    } else if page == 0 {
        0
    } else {
        (PAGE_ENTRIES - 1) + (page - 1) * PAGE_ENTRIES
    };
    let fat_cap = if row0_is_parent {
        PAGE_ENTRIES - 1
    } else {
        PAGE_ENTRIES
    };
    (row0_is_parent, fat_skip, fat_cap)
}

/// Formats an ASCII string into a fixed-width space-padded C64 screen-code array.
fn format_screen_padded<const N: usize>(ascii: &[u8]) -> [u8; N] {
    let mut out = [0x20u8; N];
    let copy_len = ascii.len().min(N);
    for (i, &b) in ascii[..copy_len].iter().enumerate() {
        out[i] = ascii_to_screen_code(b);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::ctrl;
    use crate::mappers::kff_menu::KffMenuState;
    use crate::memory_map::{ESTACK, FIRMWARE_SIZE, LAUNCHER_SIZE};
    use crate::petscii::ascii_to_petscii_shifted;
    use crate::protocol::{reg, KFF_ID_VALUE};
    use std::boxed::Box;
    use std::vec;
    use std::vec::Vec;

    const IO1_READ: u32 = ctrl::WRITE | ctrl::ROML | ctrl::ROMH | ctrl::IO2;
    const IO1_WRITE: u32 = ctrl::ROML | ctrl::ROMH | ctrl::IO2;

    fn screen_codes_to_ascii(codes: &[u8]) -> Vec<u8> {
        codes
            .iter()
            .map(|&sc| match sc {
                1..=26 => b'a' + (sc - 1),
                0x41..=0x5A => sc,
                0x20..=0x3F => sc,
                0x00 => b'@',
                0x1B => b'[',
                0x1D => b']',
                0x64 => b'_',
                _ => b'?',
            })
            .collect()
    }

    struct VirtualC64<'a> {
        mailbox: Mailbox<'a>,
        rom: Box<[u8; LAUNCHER_SIZE]>,
    }

    impl<'a> VirtualC64<'a> {
        fn new(mailbox: Mailbox<'a>) -> Self {
            Self {
                mailbox,
                rom: Box::new([0xEAu8; LAUNCHER_SIZE]),
            }
        }

        fn read_io1(&self, reg_off: u8) -> u8 {
            self.mailbox
                .on_read(IO1_READ, 0xDE00 | u16::from(reg_off), &self.rom)
                .expect("IO1 read must return byte")
        }

        fn write_io1(&self, reg_off: u8, val: u8) {
            let _ = self
                .mailbox
                .on_write(IO1_WRITE, 0xDE00 | u16::from(reg_off), val);
        }

        fn read_fifo(&self, len: usize) -> Vec<u8> {
            (0..len).map(|_| self.read_io1(reg::DATA)).collect()
        }

        fn read_banner_ascii(&self) -> Vec<u8> {
            let len = self.read_io1(reg::DATA) as usize;
            let codes = self.read_fifo(len);
            screen_codes_to_ascii(&codes)
        }

        fn read_dir_page(&self) -> (u8, u8, u8, u8, Vec<u8>, Vec<Vec<u8>>) {
            let hdr = self.read_fifo(4);
            let path = screen_codes_to_ascii(&self.read_fifo(PATH_DISPLAY_WIDTH));
            let count = hdr[1] as usize;
            let mut rows = Vec::with_capacity(count);
            for _ in 0..count {
                rows.push(screen_codes_to_ascii(&self.read_fifo(ROW_WIDTH)));
            }
            (hdr[0], hdr[1], hdr[2], hdr[3], path, rows)
        }

        fn read_txt_page(&self) -> (u8, u8, u16, Vec<u8>, Vec<Vec<u8>>) {
            let hdr = self.read_fifo(4);
            let page_no = u16::from_le_bytes([hdr[2], hdr[3]]);
            let title = screen_codes_to_ascii(&self.read_fifo(PATH_DISPLAY_WIDTH));
            let count = hdr[1] as usize;
            let mut rows = Vec::with_capacity(count);
            for _ in 0..count {
                rows.push(screen_codes_to_ascii(&self.read_fifo(ROW_WIDTH)));
            }
            (hdr[0], hdr[1], page_no, title, rows)
        }

        fn read_upd_confirm_name(&self) -> Vec<u8> {
            let len = self.read_io1(reg::DATA) as usize;
            let codes = self.read_fifo(FW_NAME_SIZE);
            screen_codes_to_ascii(&codes[..len.min(FW_NAME_SIZE)])
        }

        fn select_row(&self, row: u8) {
            self.write_io1(reg::DATA, row);
            self.write_io1(reg::COMMAND, reply::SELECT);
        }

        fn send_ping(&self, byte: u8) {
            self.write_io1(reg::DATA, byte);
            self.write_io1(reg::COMMAND, reply::PING);
        }
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum HostEvent {
        StorageInit(bool),
        StorageDeinit,
        ReadBatch,
        DisableBus,
        RestoreBus,
        AssertC64Reset,
        RecalibrateBusClock,
        ProgramUpd(bool),
    }

    struct FakeHost {
        sectors: Option<Vec<[u8; 512]>>,
        bus: BusInfo,
        error_code: u32,
        fail_reads: bool,
        corrupt_after_disable: bool,
        fail_after_disable: bool,
        bus_disabled: bool,
        c64_in_reset: bool,
        bus_disabled_without_reset: bool,
        flash_succeeds: bool,
        flashed_image: Option<Vec<u8>>,
        events: Vec<HostEvent>,
        delay_calls: Vec<u32>,
    }

    impl FakeHost {
        fn empty() -> Self {
            Self {
                sectors: None,
                bus: BusInfo::default(),
                error_code: 0,
                fail_reads: false,
                corrupt_after_disable: false,
                fail_after_disable: false,
                bus_disabled: false,
                c64_in_reset: false,
                bus_disabled_without_reset: false,
                flash_succeeds: true,
                flashed_image: None,
                events: Vec::new(),
                delay_calls: Vec::new(),
            }
        }

        fn with_disk(sectors: Vec<[u8; 512]>) -> Self {
            let mut h = Self::empty();
            h.sectors = Some(sectors);
            h
        }

        fn push_event(&mut self, ev: HostEvent) {
            if ev == HostEvent::ReadBatch && self.events.last() == Some(&HostEvent::ReadBatch) {
                return;
            }
            self.events.push(ev);
        }
    }

    impl BlockDevice for FakeHost {
        fn read_sector(&mut self, lba: u32, buf: &mut [u8; 512]) -> Result<(), FatError> {
            self.push_event(HostEvent::ReadBatch);
            if self.fail_reads || (self.bus_disabled && self.fail_after_disable) {
                return Err(FatError::IoError);
            }
            let Some(sectors) = &self.sectors else {
                return Err(FatError::IoError);
            };
            let idx = lba as usize;
            if idx >= sectors.len() {
                return Err(FatError::IoError);
            }
            buf.copy_from_slice(&sectors[idx]);
            if self.bus_disabled && self.corrupt_after_disable {
                buf[0] ^= 0xFF;
            }
            Ok(())
        }
    }

    impl MenuHost for FakeHost {
        fn storage_init(&mut self) -> bool {
            let ok = self.sectors.is_some();
            self.push_event(HostEvent::StorageInit(ok));
            ok
        }

        fn storage_deinit(&mut self) {
            self.push_event(HostEvent::StorageDeinit);
        }

        fn storage_error_code(&self) -> u32 {
            self.error_code
        }

        fn bus_info(&self) -> BusInfo {
            self.bus
        }

        fn disable_bus(&mut self) {
            if !self.c64_in_reset {
                self.bus_disabled_without_reset = true;
            }
            self.bus_disabled = true;
            self.push_event(HostEvent::DisableBus);
        }

        fn restore_bus(&mut self) {
            self.bus_disabled = false;
            self.c64_in_reset = false;
            self.push_event(HostEvent::RestoreBus);
        }

        fn assert_c64_reset(&mut self) {
            self.c64_in_reset = true;
            self.push_event(HostEvent::AssertC64Reset);
        }

        fn program_upd(&mut self, image: VerifiedUpd<'_>) -> bool {
            let mut captured = vec![0u8; UPD_SIZE];
            image.dat().read_slice(0, &mut captured);
            self.flashed_image = Some(captured);
            self.push_event(HostEvent::ProgramUpd(self.flash_succeeds));
            self.flash_succeeds
        }

        fn delay_ms(&mut self, ms: u32) {
            self.delay_calls.push(ms);
        }

        fn recalibrate_bus_clock(&mut self) {
            self.push_event(HostEvent::RecalibrateBusClock);
        }
    }

    fn write_sfn(slot: &mut [u8], name11: &[u8; 11], attr: u8, cluster: u32, size: u32) {
        slot[0..11].copy_from_slice(name11);
        slot[11] = attr;
        slot[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        slot[26..28].copy_from_slice(&((cluster & 0xFFFF) as u16).to_le_bytes());
        slot[28..32].copy_from_slice(&size.to_le_bytes());
    }

    fn make_valid_upd(marker_ascii: &[u8]) -> Vec<u8> {
        let mut buf = vec![0xA5u8; UPD_SIZE];
        buf[0..4].copy_from_slice(&ESTACK.to_le_bytes());
        buf[4..8].copy_from_slice(&0x0000_0195u32.to_le_bytes());
        for (i, &b) in marker_ascii.iter().take(FW_NAME_SIZE - 1).enumerate() {
            buf[FIRMWARE_SIZE + i] = ascii_to_petscii_shifted(b);
        }
        buf[FIRMWARE_SIZE + marker_ascii.len().min(FW_NAME_SIZE - 1)] = 0;
        buf[0xFFFC..0xFFFE].copy_from_slice(&0xFB00u16.to_le_bytes());
        buf
    }

    /// Builds a minimal FAT32 superfloppy image:
    /// - LBA 0: VBR (1 sector/cluster, 1 reserved, 1 FAT of 2 sectors)
    /// - LBA 1..=2: FAT32 table (256 cluster entries)
    /// - LBA 3: Cluster 2 (root dir)
    /// - LBA 4..=5: Cluster 3..=4 (subdir `SUBDIR` with 18 `.PRG` files across 2 sectors)
    /// - LBA 6..=133: Cluster 5..=132 (64 KB `YIEAR.UPD` file)
    fn build_fat32_disk(upd_image: &[u8]) -> Vec<[u8; 512]> {
        assert_eq!(upd_image.len(), UPD_SIZE);
        let mut sectors = vec![[0u8; 512]; 140];

        // VBR at LBA 0
        let vbr = &mut sectors[0];
        vbr[0] = 0xEB;
        vbr[11..13].copy_from_slice(&512u16.to_le_bytes());
        vbr[13] = 1; // 1 sector/cluster
        vbr[14..16].copy_from_slice(&1u16.to_le_bytes()); // reserved = 1
        vbr[16] = 1; // 1 FAT
        vbr[32..36].copy_from_slice(&70_000u32.to_le_bytes()); // total sectors (>= 65525 -> FAT32)
        vbr[36..40].copy_from_slice(&2u32.to_le_bytes()); // fat_size_32 = 2 sectors
        vbr[44..48].copy_from_slice(&2u32.to_le_bytes()); // root_cluster = 2
        vbr[510] = 0x55;
        vbr[511] = 0xAA;

        let set_fat = |secs: &mut Vec<[u8; 512]>, clus: u32, val: u32| {
            let fat_off = (clus as usize) * 4;
            let lba = 1 + (fat_off / 512);
            let off = fat_off % 512;
            secs[lba][off..off + 4].copy_from_slice(&val.to_le_bytes());
        };

        // Cluster 2 (root): EOC
        set_fat(&mut sectors, 2, 0x0FFF_FFFF);
        // Cluster 3 -> 4 (SUBDIR, 2 sectors = 32 dir slots):
        set_fat(&mut sectors, 3, 4);
        set_fat(&mut sectors, 4, 0x0FFF_FFFF);
        // Clusters 5..=132 (128 sectors = 65,536 bytes for YIEAR.UPD)
        for c in 5..132u32 {
            set_fat(&mut sectors, c, c + 1);
        }
        set_fat(&mut sectors, 132, 0x0FFF_FFFF);

        // Root dir entries at LBA 3 (cluster 2):
        // Row 0: SUBDIR (directory, cluster 3)
        // Row 1: YIEAR.UPD (65,536 bytes, cluster 5)
        // Row 2: DEMO.PRG (16 bytes, cluster 133)
        write_sfn(&mut sectors[3][0..32], b"SUBDIR     ", 0x10, 3, 0);
        write_sfn(&mut sectors[3][32..64], b"YIEAR   UPD", 0x20, 5, UPD_SIZE as u32);
        write_sfn(&mut sectors[3][64..96], b"DEMO    PRG", 0x20, 133, 16);

        // SUBDIR entries across LBA 4 (16 entries) and LBA 5 (2 entries) = 18 files total
        for i in 0..18usize {
            let lba = 4 + (i / 16);
            let off = (i % 16) * 32;
            let d1 = b'0' + ((i / 10) as u8);
            let d2 = b'0' + ((i % 10) as u8);
            let name = [b'F', d1, d2, b' ', b' ', b' ', b' ', b' ', b'P', b'R', b'G'];
            write_sfn(&mut sectors[lba][off..off + 32], &name, 0x20, 133, 16);
        }

        // Write 64 KB UPD payload into clusters 5..=132 (LBA 6..=133)
        for s in 0..128usize {
            sectors[6 + s].copy_from_slice(&upd_image[s * 512..(s + 1) * 512]);
        }

        sectors
    }

    fn build_exfat_disk() -> Vec<[u8; 512]> {
        let mut sectors = vec![[0u8; 512]; 4];
        sectors[0][3..11].copy_from_slice(b"EXFAT   ");
        sectors[0][510] = 0x55;
        sectors[0][511] = 0xAA;
        sectors
    }

    #[test]
    fn mount_retries_deduplicate_banners_and_report_exfat_and_sdio_errors() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let mut host = FakeHost::empty();
        let mut session = MenuSession::new(mailbox);

        // 1. Handshake CMD_SYNC
        assert_eq!(c64.read_io1(reg::ID), KFF_ID_VALUE);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        assert_eq!(c64.read_io1(reg::COMMAND), cmd::SYNC);
        c64.write_io1(reg::COMMAND, reply::OK);

        // 2. Missing card posts banner once, then yields 600 ms MountRetry
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::MESSAGE));
        assert_eq!(c64.read_banner_ascii(), b"Please insert a FAT16/FAT32 SD card...");
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(
            session.step(&mut host),
            SessionStep::MountRetry { delay_ms: 600 }
        );

        // Retry with still no card: deduplicated (no second CMD_MESSAGE!)
        assert_eq!(
            session.step(&mut host),
            SessionStep::MountRetry { delay_ms: 600 }
        );
        assert_eq!(c64.read_io1(reg::COMMAND), reply::OK);

        // 3. Insert exFAT disk -> posts exFAT banner and calls storage_deinit
        host.sectors = Some(build_exfat_disk());
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::MESSAGE));
        assert_eq!(c64.read_banner_ascii(), b"exFAT not supported. Format SD as FAT32");
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(
            session.step(&mut host),
            SessionStep::MountRetry { delay_ms: 600 }
        );

        // 4. SDIO read error -> formats STA=$DEADBEEF before deinit
        host.fail_reads = true;
        host.error_code = 0xDEAD_BEEF;
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::MESSAGE));
        assert_eq!(c64.read_banner_ascii(), b"SDIO read error  STA=$DEADBEEF  ");
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(
            session.step(&mut host),
            SessionStep::MountRetry { delay_ms: 600 }
        );

        // 5. Valid FAT32 card inserted -> mounts and posts CMD_DIR_PAGE
        host.fail_reads = false;
        host.sectors = Some(build_fat32_disk(&make_valid_upd(b"Kung Fu Flash/YieAr")));
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        assert_eq!(c64.read_io1(reg::COMMAND), cmd::DIR_PAGE);
    }

    #[test]
    fn browser_paginates_subdirectories_formats_rows_and_warns_on_non_upd() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let mut host = FakeHost::with_disk(build_fat32_disk(&make_valid_upd(
            b"Kung Fu Flash/YieAr",
        )));
        host.bus.video_standard = VideoStandard::Ntsc;
        let mut session = MenuSession::new(mailbox);

        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::COMMAND, reply::OK);

        // Root page: 3 rows (SUBDIR, YIEAR.UPD, DEMO.PRG), NTSC + FAT32 flags set
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let (flags, count, selected, page_no, path, rows) = c64.read_dir_page();
        assert_eq!(flags, dir_flags::IS_NTSC | dir_flags::IS_FAT32);
        assert_eq!((count, selected, page_no), (3, 0, 0));
        assert!(path.starts_with(b"/ "));
        assert!(rows[0].starts_with(b"SUBDIR ") && rows[0].ends_with(b"DIR"));
        assert!(rows[1].starts_with(b"YIEAR.UPD ") && rows[1].ends_with(b"UPD"));
        assert!(rows[2].starts_with(b"DEMO.PRG ") && rows[2].ends_with(b"PRG"));

        // Selecting DEMO.PRG shows unsupported-type warning and returns to browser
        c64.select_row(2);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::WARNING));
        assert_eq!(c64.read_banner_ascii(), b"Select a .UPD, .TXT, or DIR");
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();

        // Enter SUBDIR (row 0): page 0 has ".." at row 0 + F00..F14 (15 files) = 16 rows, HAS_NEXT
        c64.select_row(0);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let (flags, count, _sel, page_no, path, rows) = c64.read_dir_page();
        assert_ne!(flags & dir_flags::IN_SUBDIR, 0);
        assert_ne!(flags & dir_flags::HAS_NEXT, 0);
        assert_eq!(flags & dir_flags::HAS_PREV, 0);
        assert_eq!((count, page_no), (16, 0));
        assert!(path.starts_with(b"/SUBDIR/ "));
        assert!(rows[0].starts_with(b".. ") && rows[0].ends_with(b"DIR"));
        assert!(rows[1].starts_with(b"F00.PRG "));
        assert!(rows[15].starts_with(b"F14.PRG "));

        // Next page: F15..F17 (3 files, zero gaps, no ".." row, HAS_PREV set, HAS_NEXT clear)
        c64.write_io1(reg::COMMAND, reply::DIR_NEXT);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let (flags, count, _sel, page_no, _path, rows) = c64.read_dir_page();
        assert_ne!(flags & dir_flags::HAS_PREV, 0);
        assert_eq!(flags & dir_flags::HAS_NEXT, 0);
        assert_eq!((count, page_no), (3, 1));
        assert!(rows[0].starts_with(b"F15.PRG "));
        assert!(rows[2].starts_with(b"F17.PRG "));

        // Prev page -> select ".." (row 0) -> back in root "/"
        c64.write_io1(reg::COMMAND, reply::DIR_PREV);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();
        c64.select_row(0);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let (flags, count, _, _, path, _) = c64.read_dir_page();
        assert_eq!(flags & dir_flags::IN_SUBDIR, 0);
        assert_eq!(count, 3);
        assert!(path.starts_with(b"/ "));
    }

    #[test]
    fn status_screen_handles_live_phi2_ping_echo_and_reboot() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let mut host = FakeHost::with_disk(build_fat32_disk(&make_valid_upd(
            b"Kung Fu Flash/YieAr",
        )));
        host.bus = BusInfo {
            video_standard: VideoStandard::Ntsc,
            phi2_ticks: 164,
            phi2_offset: -2,
        };
        let mut session = MenuSession::new(mailbox);

        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();

        // Enter status screen
        c64.write_io1(reg::COMMAND, reply::STATUS);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::STATUS));
        let bytes: [u8; StatusPacket::SIZE] = c64.read_fifo(StatusPacket::SIZE).try_into().unwrap();
        let pkt = StatusPacket::from_bytes(bytes);
        assert_eq!(
            pkt,
            StatusPacket {
                is_ntsc: true,
                phi2_ticks: 164,
                phi2_offset: -2,
                ping_count: 0,
                last_echo: 0,
                fw_version: FW_VERSION_BYTE,
            }
        );

        // Send PING with 0xA5 and change live PHI2 ticks
        host.bus.phi2_ticks = 165;
        c64.send_ping(0xA5);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::STATUS));
        let bytes: [u8; StatusPacket::SIZE] = c64.read_fifo(StatusPacket::SIZE).try_into().unwrap();
        let pkt = StatusPacket::from_bytes(bytes);
        assert_eq!(pkt.phi2_ticks, 165);
        assert_eq!(pkt.ping_count, 1);
        assert_eq!(pkt.last_echo, 0xA5 ^ 0x5A);

        // Cancel returns to browser, then RESET exits cleanly and idempotently
        c64.write_io1(reg::COMMAND, reply::CANCEL);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();

        c64.write_io1(reg::COMMAND, reply::RESET);
        assert_eq!(
            session.step(&mut host),
            SessionStep::Exited(MenuExit::RebootToMenu)
        );
        assert_eq!(
            session.step(&mut host),
            SessionStep::Exited(MenuExit::RebootToMenu)
        );
    }

    /// Drives a fresh session through `CMD_SYNC`, initial `CMD_DIR_PAGE`, selecting `YIEAR.UPD`
    /// (row 1), confirming `[Y]`, and acknowledging `CMD_UPD_FLASHING` so the next
    /// `session.step()` executes Pass 2. Returns the decoded name from `CMD_UPD_CONFIRM`.
    fn drive_to_upd_pass2(
        session: &mut MenuSession<'_>,
        host: &mut FakeHost,
        c64: &VirtualC64<'_>,
    ) -> Vec<u8> {
        assert_eq!(session.step(host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();

        // Select YIEAR.UPD (row 1) -> Pass 1 validates -> CMD_UPD_CONFIRM overwrites DAT_BUFFER[0..21]
        c64.select_row(1);
        assert_eq!(
            session.step(host),
            SessionStep::WaitingReply(cmd::UPD_CONFIRM)
        );
        let confirm_name = c64.read_upd_confirm_name();

        // Confirm -> CMD_UPD_FLASHING -> Launcher parks & acks
        c64.write_io1(reg::COMMAND, reply::CONFIRM_OK);
        assert_eq!(
            session.step(host),
            SessionStep::WaitingReply(cmd::UPD_FLASHING)
        );
        assert_eq!(c64.read_io1(reg::COMMAND), cmd::UPD_FLASHING);
        c64.write_io1(reg::COMMAND, reply::OK);

        confirm_name
    }

    #[test]
    fn upd_two_pass_happy_path_enforces_exact_ordering_and_clean_flash_bytes() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let upd = make_valid_upd(b"Kung Fu Flash/YieAr");
        let mut host = FakeHost::with_disk(build_fat32_disk(&upd));
        let mut session = MenuSession::new(mailbox);

        let confirm_name = drive_to_upd_pass2(&mut session, &mut host, &c64);
        assert_eq!(confirm_name, b"Kung Fu Flash/YieAr");

        // Launcher parked & acked -> assert reset -> disable bus -> Pass 2 re-reads clean 64 KB -> deinit -> flash
        assert_eq!(
            session.step(&mut host),
            SessionStep::Exited(MenuExit::FlashComplete)
        );
        assert_eq!(
            host.events,
            vec![
                HostEvent::RecalibrateBusClock,
                HostEvent::StorageInit(true),
                HostEvent::ReadBatch,
                HostEvent::AssertC64Reset,
                HostEvent::DisableBus,
                HostEvent::ReadBatch,
                HostEvent::StorageDeinit,
                HostEvent::ProgramUpd(true),
            ]
        );
        // Proves Pass 2 restored the overwritten DAT_BUFFER[0..21] before Flash programming
        assert_eq!(host.flashed_image.as_deref(), Some(upd.as_slice()));
    }

    #[test]
    fn upd_pass2_corruption_aborts_before_flash_erase_and_restores_bus() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let upd = make_valid_upd(b"Kung Fu Flash/YieAr");
        let mut host = FakeHost::with_disk(build_fat32_disk(&upd));
        host.corrupt_after_disable = true;
        let mut session = MenuSession::new(mailbox);

        let _ = drive_to_upd_pass2(&mut session, &mut host, &c64);

        // Pass 2 detects corrupted SP -> posts CMD_SYNC, restores bus to reboot Launcher, never erases Flash
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        assert_eq!(c64.read_io1(reg::COMMAND), cmd::SYNC);
        assert!(host.flashed_image.is_none());
        assert!(!host.bus_disabled);
        assert!(!host.c64_in_reset);
        assert_eq!(
            host.events,
            vec![
                HostEvent::RecalibrateBusClock,
                HostEvent::StorageInit(true),
                HostEvent::ReadBatch,
                HostEvent::AssertC64Reset,
                HostEvent::DisableBus,
                HostEvent::ReadBatch,
                HostEvent::RestoreBus,
            ]
        );

        // Rebooted Launcher completes CMD_SYNC -> receives Pass-2 abort warning -> returns to browser
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::WARNING));
        assert_eq!(c64.read_banner_ascii(), b"UPD verify failed before erase");

        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
    }

    #[test]
    fn upd_blocks_pal_only_stock_on_ntsc_and_reports_flash_failure() {
        // 1. NTSC blocks PAL-only stock v1.0 image before confirmation
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let stock_v10 = make_valid_upd(b"Kung Fu Flash v1.09");
        let mut host = FakeHost::with_disk(build_fat32_disk(&stock_v10));
        host.bus.video_standard = VideoStandard::Ntsc;
        let mut session = MenuSession::new(mailbox);

        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();
        c64.select_row(1);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::WARNING));
        assert_eq!(c64.read_banner_ascii(), b"Blocked: PAL-only v1.0/v1.1");
        assert!(host.flashed_image.is_none());

        // 2. PAL allows it, user cancels -> returns to browser; confirm with flash failure -> FlashFailed
        c64.write_io1(reg::COMMAND, reply::OK);
        host.bus.video_standard = VideoStandard::Pal;
        host.flash_succeeds = false;
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();
        c64.select_row(1);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::UPD_CONFIRM));
        c64.write_io1(reg::COMMAND, reply::CANCEL);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();

        c64.select_row(1);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::UPD_CONFIRM));
        c64.write_io1(reg::COMMAND, reply::CONFIRM_OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::UPD_FLASHING));
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(
            session.step(&mut host),
            SessionStep::Exited(MenuExit::FlashFailed)
        );
    }

    #[test]
    fn dir_read_error_unmounts_deinits_and_recovers_on_card_reinsert() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let disk = build_fat32_disk(&make_valid_upd(b"Kung Fu Flash/YieAr"));
        let mut host = FakeHost::with_disk(disk.clone());
        let mut session = MenuSession::new(mailbox);

        // 1. Sync, mount, and navigate into SUBDIR (depth = 1)
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();
        c64.select_row(0);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let (flags, _, _, _, path, _) = c64.read_dir_page();
        assert_ne!(flags & dir_flags::IN_SUBDIR, 0);
        assert!(path.starts_with(b"/SUBDIR/ "));
        host.events.clear();

        // 2. Card removed during browsing -> directory read fails, warns, and deinits storage
        host.sectors = None;
        c64.write_io1(reg::COMMAND, reply::DIR_NEXT);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::WARNING));
        assert_eq!(c64.read_banner_ascii(), b"SD read error listing dir");
        assert!(
            host.events.contains(&HostEvent::StorageDeinit),
            "SD read error must deinitialize storage; events={:?}",
            host.events
        );

        // 3. Dismissing warning drops back to mount-retry lifecycle (with banner deduplication)
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::MESSAGE));
        assert_eq!(
            c64.read_banner_ascii(),
            b"Please insert a FAT16/FAT32 SD card..."
        );
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(
            session.step(&mut host),
            SessionStep::MountRetry { delay_ms: 600 }
        );
        // Retry while card is still absent stays deduplicated (no second CMD_MESSAGE)
        assert_eq!(
            session.step(&mut host),
            SessionStep::MountRetry { delay_ms: 600 }
        );
        assert_eq!(c64.read_io1(reg::COMMAND), reply::OK);

        // 4. Reinsert valid FAT32 card -> re-initializes storage, remounts, and resumes at root "/"
        host.events.clear();
        host.sectors = Some(disk);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        assert_eq!(host.events.first(), Some(&HostEvent::StorageInit(true)));
        let (flags, count, selected, page_no, path, _) = c64.read_dir_page();
        assert_eq!(flags & dir_flags::IN_SUBDIR, 0);
        assert_eq!((count, selected, page_no), (3, 0, 0));
        assert!(path.starts_with(b"/ "));
    }

    #[test]
    fn upd_pass2_asserts_c64_reset_before_disabling_bus() {
        for corrupt_pass2 in [false, true] {
            let state = KffMenuState::new();
            let dat = Box::new(DatBuffer::zeroed());
            let mailbox = Mailbox::new(&state, &dat);
            mailbox.init();
            let c64 = VirtualC64::new(mailbox);

            let upd = make_valid_upd(b"Kung Fu Flash/YieAr");
            let mut host = FakeHost::with_disk(build_fat32_disk(&upd));
            host.corrupt_after_disable = corrupt_pass2;
            let mut session = MenuSession::new(mailbox);

            let _ = drive_to_upd_pass2(&mut session, &mut host, &c64);
            let _ = session.step(&mut host);

            assert!(
                !host.bus_disabled_without_reset,
                "disable_bus() must never run while C64 /RESET is deasserted (corrupt_pass2={corrupt_pass2}); events={:?}",
                host.events
            );
            let reset_pos = host
                .events
                .iter()
                .position(|&ev| ev == HostEvent::AssertC64Reset)
                .expect("AssertC64Reset must be called");
            let disable_pos = host
                .events
                .iter()
                .position(|&ev| ev == HostEvent::DisableBus)
                .expect("DisableBus must be called");
            assert!(
                reset_pos < disable_pos,
                "AssertC64Reset must precede DisableBus (corrupt_pass2={corrupt_pass2}); events={:?}",
                host.events
            );
            assert_eq!(host.c64_in_reset, !corrupt_pass2);
        }
    }

    #[test]
    fn upd_pass2_abort_resyncs_rebooted_launcher_before_warning() {
        /// Faithful model of `launcher/src/main.c` across reset and `CMD_UPD_FLASHING`:
        /// - `BootSync`: spins in `do { cmd = kff_wait_cmd(CMD_NONE); } while (cmd != CMD_SYNC);`
        /// - `DispatchLoop`: handles normal commands in the main loop
        /// - `ParkedForever`: `for (;;) {}` — never polls `$DE01` again until C64 resets
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        enum LauncherState {
            BootSync,
            DispatchLoop,
            ParkedForever,
        }

        let poll_launcher = |state: &mut LauncherState, c64: &VirtualC64<'_>| -> Option<Vec<u8>> {
            match *state {
                LauncherState::BootSync => {
                    if c64.read_io1(reg::COMMAND) == cmd::SYNC {
                        c64.write_io1(reg::COMMAND, reply::OK);
                        *state = LauncherState::DispatchLoop;
                    }
                    None
                }
                LauncherState::DispatchLoop => {
                    if c64.read_io1(reg::COMMAND) == cmd::WARNING {
                        let msg = c64.read_banner_ascii();
                        c64.write_io1(reg::COMMAND, reply::OK);
                        Some(msg)
                    } else {
                        None
                    }
                }
                LauncherState::ParkedForever => None,
            }
        };

        for (corrupt_pass2, fail_pass2) in [(true, false), (false, true)] {
            let state = KffMenuState::new();
            let dat = Box::new(DatBuffer::zeroed());
            let mailbox = Mailbox::new(&state, &dat);
            mailbox.init();
            let c64 = VirtualC64::new(mailbox);

            let upd = make_valid_upd(b"Kung Fu Flash/YieAr");
            let mut host = FakeHost::with_disk(build_fat32_disk(&upd));
            host.corrupt_after_disable = corrupt_pass2;
            host.fail_after_disable = fail_pass2;
            let mut session = MenuSession::new(mailbox);

            // 1. Drive through CMD_SYNC -> DIR_PAGE -> UPD_CONFIRM -> CMD_UPD_FLASHING
            let _ = drive_to_upd_pass2(&mut session, &mut host, &c64);
            let mut launcher = LauncherState::ParkedForever;
            assert_eq!(poll_launcher(&mut launcher, &c64), None);

            // 2. Pass-2 fails before erase -> STM32 resets C64 and restores bus, rebooting Launcher
            let step_after_abort = session.step(&mut host);
            assert!(host.flashed_image.is_none());
            assert!(!host.bus_disabled);
            assert!(!host.c64_in_reset);
            if host.events.contains(&HostEvent::AssertC64Reset)
                && host.events.last() == Some(&HostEvent::RestoreBus)
            {
                launcher = LauncherState::BootSync;
            }
            assert_eq!(launcher, LauncherState::BootSync);

            // Before the rebooted Launcher replies, polling step() remains waiting on CMD_SYNC
            assert_eq!(step_after_abort, SessionStep::WaitingReply(cmd::SYNC));
            assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));

            // 3. Rebooted Launcher in BootSync completes CMD_SYNC -> enters DispatchLoop
            assert_eq!(poll_launcher(&mut launcher, &c64), None);
            assert_eq!(launcher, LauncherState::DispatchLoop);

            // 4. MenuSession delivers warning -> Launcher displays it & replies OK -> returns to browser
            assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::WARNING));
            assert_eq!(
                poll_launcher(&mut launcher, &c64).as_deref(),
                Some(b"UPD verify failed before erase".as_slice())
            );

            assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
            let (_flags, count, _sel, _page, path, _) = c64.read_dir_page();
            assert_eq!(count, 3);
            assert!(path.starts_with(b"/ "));
        }
    }

    #[test]
    fn c64_ultimate_internal_reset_resyncs_cleanly_from_active_menu() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let upd = make_valid_upd(b"Kung Fu Flash/YieAr");
        let mut host = FakeHost::with_disk(build_fat32_disk(&upd));
        let mut session = MenuSession::new(mailbox);

        // Initial cold boot: Ultimax writes $87 -> 16K mode, syncs, mounts SD, displays root dir.
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::CONTROL, 0x87);
        assert_eq!(c64.read_io1(reg::COMMAND), cmd::SYNC);
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();
        let init_calls_before_reset = host
            .events
            .iter()
            .filter(|ev| matches!(ev, HostEvent::StorageInit(_)))
            .count();

        // 750-1000 ms post-release: C64 Ultimate issues an internal reset while KFF is in 16K mode.
        // KERNAL matches virtual CBM80 -> cbm80_cold_start writes $87 to $DE02 -> Launcher waits for CMD_SYNC.
        c64.write_io1(reg::CONTROL, 0x87);

        // MenuSession must immediately recalibrate the bus clock (updating TIM1/DWT before
        // the restarted Launcher polls CMD_SYNC) and re-post CMD_SYNC, then redraw DIR_PAGE
        // once acknowledged without needlessly re-initializing SD storage.
        let recalibrations_before = host
            .events
            .iter()
            .filter(|&&ev| ev == HostEvent::RecalibrateBusClock)
            .count();
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        let recalibrations_after = host
            .events
            .iter()
            .filter(|&&ev| ev == HostEvent::RecalibrateBusClock)
            .count();
        assert_eq!(recalibrations_after, recalibrations_before + 1);
        assert_eq!(c64.read_io1(reg::COMMAND), cmd::SYNC);
        c64.write_io1(reg::COMMAND, reply::OK);

        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let init_calls_after_reset = host
            .events
            .iter()
            .filter(|ev| matches!(ev, HostEvent::StorageInit(_)))
            .count();
        assert_eq!(init_calls_after_reset, init_calls_before_reset);
        let (_flags, count, _sel, _page, path, _) = c64.read_dir_page();
        assert_eq!(count, 3);
        assert!(path.starts_with(b"/ "));
    }

    #[test]
    fn c64_reset_right_after_sync_reply_discards_stale_ok_and_resyncs() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let upd = make_valid_upd(b"Kung Fu Flash/YieAr");
        let mut host = FakeHost::with_disk(build_fat32_disk(&upd));
        let mut session = MenuSession::new(mailbox);

        // Boot #1 enters 16K mode and writes REPLY_OK to CMD_SYNC.
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::CONTROL, 0x87);
        c64.write_io1(reg::COMMAND, reply::OK);

        // Before STM32 polls WaitSync, an internal reset hits and Boot #2 hits cbm80_cold_start.
        c64.write_io1(reg::CONTROL, 0x87);

        // STM32 must discard Boot #1's stale REPLY_OK and post a fresh CMD_SYNC for Boot #2.
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        assert_eq!(c64.read_io1(reg::COMMAND), cmd::SYNC);
        assert!(!host.events.contains(&HostEvent::StorageInit(true)));

        // Boot #2 acknowledges CMD_SYNC and proceeds to mount + DIR_PAGE.
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        assert_eq!(
            host.events
                .iter()
                .filter(|ev| matches!(ev, HostEvent::StorageInit(true)))
                .count(),
            1
        );
    }

    #[test]
    fn c64_reset_during_no_sd_retry_redraws_insert_sd_banner() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let mut host = FakeHost::empty();
        let mut session = MenuSession::new(mailbox);

        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::CONTROL, 0x87);
        c64.write_io1(reg::COMMAND, reply::OK);

        // Initial "insert SD card" banner displayed, then session enters deduplicated MountRetry.
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::MESSAGE));
        assert_eq!(c64.read_banner_ascii(), b"Please insert a FAT16/FAT32 SD card...");
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(
            session.step(&mut host),
            SessionStep::MountRetry {
                delay_ms: MOUNT_RETRY_DELAY_MS
            }
        );

        // Internal reset wipes C64 screen; cbm80_cold_start signals STM32.
        c64.write_io1(reg::CONTROL, 0x87);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::COMMAND, reply::OK);

        // After resync, last_state resets to 0 so the banner is re-sent onto the fresh C64 screen.
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::MESSAGE));
        assert_eq!(c64.read_banner_ascii(), b"Please insert a FAT16/FAT32 SD card...");
    }

    #[test]
    fn c64_reset_during_upd_confirm_cancels_safely_and_returns_to_browser() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let upd = make_valid_upd(b"Kung Fu Flash/YieAr");
        let mut host = FakeHost::with_disk(build_fat32_disk(&upd));
        let mut session = MenuSession::new(mailbox);

        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::CONTROL, 0x87);
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();

        // Select the .UPD file (row 1) -> enters WaitUpdConfirm.
        c64.select_row(1);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::UPD_CONFIRM));

        // C64 resets before confirming -> must resync and return to DIR_PAGE without flashing.
        c64.write_io1(reg::CONTROL, 0x87);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        assert!(host.flashed_image.is_none());
    }

    #[test]
    fn txt_viewer_paginates_handles_empty_and_preserves_dir_selection() {
        let state = KffMenuState::new();
        let dat = Box::new(DatBuffer::zeroed());
        let mailbox = Mailbox::new(&state, &dat);
        mailbox.init();
        let c64 = VirtualC64::new(mailbox);

        let upd = make_valid_upd(b"Kung Fu Flash/YieAr");
        let mut disk = build_fat32_disk(&upd);

        // Build a 21-line multi-sector text file across clusters 134..=135 (LBA 135..=136)
        let mut txt_bytes = Vec::new();
        for i in 1..=21usize {
            txt_bytes.extend_from_slice(
                std::format!("Line {:02}: Yie Ar Firmware text test!\r\n", i).as_bytes(),
            );
        }
        assert!(txt_bytes.len() > 512 && txt_bytes.len() <= 1024);
        let set_fat = |secs: &mut Vec<[u8; 512]>, clus: u32, val: u32| {
            let fat_off = (clus as usize) * 4;
            let lba = 1 + (fat_off / 512);
            let off = fat_off % 512;
            secs[lba][off..off + 4].copy_from_slice(&val.to_le_bytes());
        };
        set_fat(&mut disk, 134, 135);
        set_fat(&mut disk, 135, 0x0FFF_FFFF);
        disk[135].copy_from_slice(&txt_bytes[..512]);
        disk[136][..txt_bytes.len() - 512].copy_from_slice(&txt_bytes[512..]);

        // Root row 3: README.TXT (cluster 134), row 4: EMPTY.TXT (size 0)
        write_sfn(
            &mut disk[3][96..128],
            b"README  TXT",
            0x20,
            134,
            txt_bytes.len() as u32,
        );
        write_sfn(&mut disk[3][128..160], b"EMPTY   TXT", 0x20, 0, 0);

        let mut host = FakeHost::with_disk(disk);
        let mut session = MenuSession::new(mailbox);

        // Sync -> mount -> root DIR_PAGE (5 entries)
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::SYNC));
        c64.write_io1(reg::COMMAND, reply::OK);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let (_flags, count, _, _, _, rows) = c64.read_dir_page();
        assert_eq!(count, 5);
        assert!(rows[3].starts_with(b"README.TXT ") && rows[3].ends_with(b"TXT"));

        // Open README.TXT (row 3) -> page 0 has 18 lines and HAS_NEXT
        c64.select_row(3);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::TXT_PAGE));
        let (flags, rcount, page_no, title, trows) = c64.read_txt_page();
        assert_ne!(flags & dir_flags::HAS_NEXT, 0);
        assert_eq!(flags & dir_flags::HAS_PREV, 0);
        assert_eq!((rcount as usize, page_no), (TXT_PAGE_ROWS, 0));
        assert!(title.starts_with(b"README.TXT "));
        assert!(trows[0].starts_with(b"Line 01:"));
        assert!(trows[TXT_PAGE_ROWS - 1].starts_with(b"Line 18:"));

        // Page forward -> page 1 has lines 19..=21 and HAS_PREV (no HAS_NEXT)
        c64.write_io1(reg::COMMAND, reply::DIR_NEXT);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::TXT_PAGE));
        let (flags, rcount, page_no, _, trows) = c64.read_txt_page();
        assert_ne!(flags & dir_flags::HAS_PREV, 0);
        assert_eq!(flags & dir_flags::HAS_NEXT, 0);
        assert_eq!((rcount, page_no), (3, 1));
        assert!(trows[0].starts_with(b"Line 19:"));
        assert!(trows[2].starts_with(b"Line 21:"));

        // Page back -> page 0 again
        c64.write_io1(reg::COMMAND, reply::DIR_PREV);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::TXT_PAGE));
        let (_flags, rcount, page_no, _, _) = c64.read_txt_page();
        assert_eq!((rcount as usize, page_no), (TXT_PAGE_ROWS, 0));

        // Exit back to directory -> selection remains on row 3 (README.TXT)
        c64.write_io1(reg::COMMAND, reply::CANCEL);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let (_flags, _count, selected, _, _, _) = c64.read_dir_page();
        assert_eq!(selected, 3);

        // Open EMPTY.TXT (row 4) -> 0 rows, neither HAS_PREV nor HAS_NEXT
        c64.select_row(4);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::TXT_PAGE));
        let (flags, rcount, page_no, title, _) = c64.read_txt_page();
        assert_eq!(flags & (dir_flags::HAS_PREV | dir_flags::HAS_NEXT), 0);
        assert_eq!((rcount, page_no), (0, 0));
        assert!(title.starts_with(b"EMPTY.TXT "));

        // SD read error while turning page on README.TXT -> warning -> back to browser
        c64.write_io1(reg::COMMAND, reply::CANCEL);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::DIR_PAGE));
        let _ = c64.read_dir_page();
        host.fail_reads = true;
        c64.select_row(3);
        assert_eq!(session.step(&mut host), SessionStep::WaitingReply(cmd::WARNING));
        assert_eq!(c64.read_banner_ascii(), b"SD read error loading TXT");
    }
}
