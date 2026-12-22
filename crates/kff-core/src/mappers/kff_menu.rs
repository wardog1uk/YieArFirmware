//! Pure, host-testable KungFuFlash/YieArFirmware Launcher & Mailbox cartridge mapper.
//!
//! Uses `AtomicU8` / `AtomicU16` interior mutability for the Mailbox RAM and FIFO pointers,
//! and [`DatBuffer`] (`SharedBuffer<65536>`) volatile byte accesses for the 64 KB `dat_buffer`,
//! so thread-mode firmware code and the priority-0 `TIM1_CC` bus ISR share `&KffMenuState` and
//! `&DatBuffer` with zero `unsafe` at call sites and zero bounds checks in the bus ISR.
//!
//! Serves:
//! - `/ROML` or `/ROMH` low: 16 KB Launcher ROM (`launcher_rom[addr & 0x3FFF]`)
//! - `/IO1` (`$DE00..$DEFF`): `$DE00` auto-incrementing FIFO into `dat_buffer`,
//!   `$DE02` cartridge mode switch, `$DE04..$DE07` atomic 16-bit FIFO pointers,
//!   read-only `$DE09` cartridge ID, and Mailbox RAM (`kff_ram`).

use core::sync::atomic::{compiler_fence, AtomicBool, AtomicU16, AtomicU8, Ordering};

use crate::bus::{ctrl, CartControlUpdate, CartMode};
use crate::memory_map::LAUNCHER_SIZE;
use crate::protocol::{cmd, reg, KFF_ID_VALUE};
use crate::shared_buffer::DatBuffer;
use crate::upd::FW_NAME_SIZE;

/// Byte offset inside the 16 KB Launcher ROM where the 9-byte virtual `CBM80` header sits
/// immediately after the 20-byte `.upd` PETSCII compatibility marker (`0x0000..0x0013`).
pub const CBM80_HEADER_OFFSET: usize = FW_NAME_SIZE;
/// Length of a standard C64 `CBM80` cartridge autostart header (`$8000..$8008`).
pub const CBM80_HEADER_LEN: usize = 9;
/// PETSCII `"CBM80"` signature checked by C64 KERNAL `$FD02` at `$8004..$8008`.
pub const CBM80_SIGNATURE: [u8; 5] = [0xC3, 0xC2, 0xCD, 0x38, 0x30];

/// Interrupt-safe stateful Mailbox backing the C64 Launcher over `$DE00..$DEFF`.
#[repr(C)]
pub struct KffMenuState {
    kff_ram: [AtomicU8; 256],
    read_ptr: AtomicU16,
    write_ptr: AtomicU16,
    in_16k_mode: AtomicBool,
    resync_requested: AtomicBool,
}

impl Default for KffMenuState {
    fn default() -> Self {
        Self::new()
    }
}

impl KffMenuState {
    /// Byte offset of `kff_ram` within [`KffMenuState`] (guaranteed 0 by `#[repr(C)]`).
    pub const KFF_RAM_OFFSET: usize = core::mem::offset_of!(Self, kff_ram);
    /// Byte offset of `read_ptr` within [`KffMenuState`] (`256`).
    pub const READ_PTR_OFFSET: usize = core::mem::offset_of!(Self, read_ptr);

    pub const fn new() -> Self {
        #[allow(clippy::declare_interior_mutable_const)]
        const ZERO: AtomicU8 = AtomicU8::new(0);
        Self {
            kff_ram: [ZERO; 256],
            read_ptr: AtomicU16::new(0),
            write_ptr: AtomicU16::new(0),
            in_16k_mode: AtomicBool::new(false),
            resync_requested: AtomicBool::new(false),
        }
    }

    /// Initializes the Mailbox registers for Launcher startup (`KFF_ID = 0x2A`, `CMD_NONE`).
    pub fn init(&self) {
        for slot in &self.kff_ram {
            slot.store(0, Ordering::Relaxed);
        }
        self.kff_ram[reg::ID as usize].store(KFF_ID_VALUE, Ordering::Relaxed);
        self.reset_mode_to_ultimax();
        self.set_command(cmd::NONE);
    }

    /// Resets cartridge mode tracking back to Ultimax boot before releasing C64 `/RESET`.
    pub fn reset_mode_to_ultimax(&self) {
        self.in_16k_mode.store(false, Ordering::Relaxed);
        self.resync_requested.store(false, Ordering::Release);
    }

    /// Atomically checks and clears whether the C64 Launcher restarted while already in 16K mode
    /// (for example after an internal reset on a Commodore 64 Ultimate or a C64-side reset).
    ///
    /// Uses a relaxed load fast path so steady-state idle polling avoids `dmb`/`ldrexb`/`strexb`
    /// traffic unless a 16K-mode restart has actually occurred.
    #[inline(always)]
    pub fn take_resync_requested(&self) -> bool {
        if !self.resync_requested.load(Ordering::Relaxed) {
            return false;
        }
        self.resync_requested.swap(false, Ordering::AcqRel)
    }

    #[inline(always)]
    pub fn read_ptr(&self) -> u16 {
        self.read_ptr.load(Ordering::Relaxed)
    }

    #[inline(always)]
    pub fn set_read_ptr(&self, val: u16) {
        self.read_ptr.store(val, Ordering::Relaxed);
    }

    #[inline(always)]
    pub fn write_ptr(&self) -> u16 {
        self.write_ptr.load(Ordering::Relaxed)
    }

    #[inline(always)]
    pub fn set_write_ptr(&self, val: u16) {
        self.write_ptr.store(val, Ordering::Relaxed);
    }

    /// STM32 side: resets FIFO pointers and posts a new command byte to `$DE01`.
    pub fn set_command(&self, command: u8) {
        self.set_read_ptr(0);
        self.set_write_ptr(0);
        // Ensure prior FIFO writes and pointer resets are visible to the ISR before `$DE01` changes.
        compiler_fence(Ordering::Release);
        self.kff_ram[reg::COMMAND as usize].store(command, Ordering::Relaxed);
    }

    /// STM32 side: polls `$DE01` for a C64 reply differing from `expected_cmd`.
    /// When a reply arrives, resets FIFO pointers to 0 so STM32 can read any reply payload.
    pub fn poll_reply(&self, expected_cmd: u8) -> Option<u8> {
        let cur = self.kff_ram[reg::COMMAND as usize].load(Ordering::Relaxed);
        if cur != expected_cmd {
            // Pair with ISR's write to `$DE01` before reading FIFO payload or resetting pointers.
            compiler_fence(Ordering::Acquire);
            self.set_read_ptr(0);
            self.set_write_ptr(0);
            Some(cur)
        } else {
            None
        }
    }

    /// STM32 side: queues outgoing bytes into the 64 KB `dat_buffer` starting at `write_ptr`.
    pub fn stm_write_fifo(&self, dat: &DatBuffer, data: &[u8]) {
        let mut ptr = self.write_ptr();
        for &b in data {
            dat.write_u16(ptr, b);
            ptr = ptr.wrapping_add(1);
        }
        self.set_write_ptr(ptr);
    }

    /// STM32 side: reads incoming bytes written by C64 from the 64 KB `dat_buffer` starting at `read_ptr`.
    pub fn stm_read_fifo(&self, dat: &DatBuffer, out: &mut [u8]) {
        let mut ptr = self.read_ptr();
        for slot in out.iter_mut() {
            *slot = dat.read_u16(ptr);
            ptr = ptr.wrapping_add(1);
        }
        self.set_read_ptr(ptr);
    }

    /// Fast C64 `/IO1` (`$DE00..$DEFF`) read callback returning `(byte, advance_read_fifo)`
    /// without advancing `read_ptr` yet so the bus ISR can drive `D0..D7` first.
    #[inline(always)]
    pub fn on_read_io1_fast(&self, reg_off: u8, dat: &DatBuffer) -> (u8, bool) {
        if reg_off == reg::DATA {
            let ptr = self.read_ptr();
            return (dat.read_u16(ptr), true);
        }
        let byte = if !(reg::READ_PTR_LO..=reg::WRITE_PTR_HI).contains(&reg_off) {
            self.kff_ram[reg_off as usize].load(Ordering::Relaxed)
        } else {
            match reg_off {
                reg::READ_PTR_LO => self.read_ptr() as u8,
                reg::READ_PTR_HI => (self.read_ptr() >> 8) as u8,
                reg::WRITE_PTR_LO => self.write_ptr() as u8,
                _ => (self.write_ptr() >> 8) as u8,
            }
        };
        (byte, false)
    }

    /// Fast C64 bus read callback returning `(byte, advance_read_fifo)` without modifying
    /// `read_ptr` yet, allowing the bus ISR to drive `D0..D7` immediately and call
    /// [`Self::advance_read_ptr`] during the `phi2_low` hold window.
    #[inline(always)]
    pub fn on_read_fast(
        &self,
        control: u32,
        addr: u16,
        launcher_rom: &[u8; LAUNCHER_SIZE],
        dat: &DatBuffer,
    ) -> Option<(u8, bool)> {
        if (control & (ctrl::ROML | ctrl::ROMH)) != (ctrl::ROML | ctrl::ROMH) {
            let mut off = (addr & 0x3FFF) as usize;
            // Remap C64 $8000..$8008 to the virtual CBM80 header at 0x0014..0x001C while keeping
            // Flash Sector 3 0x0000..0x0013 intact for bidirectional .upd compatibility.
            // /ROMH always has `off >= 0x2000`, so this only affects /ROML $8000..$8008.
            if off < CBM80_HEADER_LEN {
                off += CBM80_HEADER_OFFSET;
            }
            return Some((launcher_rom[off], false));
        }

        if (control & ctrl::IO1) == 0 {
            return Some(self.on_read_io1_fast((addr & 0xFF) as u8, dat));
        }

        None
    }

    /// Advances the `$DE00` FIFO read pointer by one byte (intended to run after driving `D0..D7`).
    #[inline(always)]
    pub fn advance_read_ptr(&self) {
        let ptr = self.read_ptr();
        self.set_read_ptr(ptr.wrapping_add(1));
    }

    /// C64 bus read cycle callback. Returns `Some(byte)` when the cartridge drives the data bus.
    #[inline(always)]
    pub fn on_read(
        &self,
        control: u32,
        addr: u16,
        launcher_rom: &[u8; LAUNCHER_SIZE],
        dat: &DatBuffer,
    ) -> Option<u8> {
        let (byte, advance) = self.on_read_fast(control, addr, launcher_rom, dat)?;
        if advance {
            self.advance_read_ptr();
        }
        Some(byte)
    }

    /// C64 bus write cycle callback. Returns `Some(CartControlUpdate)` when `$DE02` changes mode.
    #[inline(always)]
    pub fn on_write(
        &self,
        control: u32,
        addr: u16,
        data: u8,
        dat: &DatBuffer,
    ) -> Option<CartControlUpdate> {
        if (control & ctrl::IO1) == 0 {
            let reg_off = (addr & 0xFF) as u8;
            match reg_off {
                reg::DATA => {
                    let ptr = self.write_ptr();
                    dat.write_u16(ptr, data);
                    self.set_write_ptr(ptr.wrapping_add(1));
                }
                reg::CONTROL => {
                    if (data & 0x01) != 0 {
                        let was_16k = self.in_16k_mode.swap(true, Ordering::Relaxed);
                        if was_16k
                            && self.kff_ram[reg::COMMAND as usize].load(Ordering::Relaxed)
                                != cmd::SYNC
                        {
                            self.resync_requested.store(true, Ordering::Release);
                        }
                        return Some(CartControlUpdate {
                            mode: CartMode::Mode16k,
                            led_on: true,
                        });
                    } else {
                        self.in_16k_mode.store(false, Ordering::Relaxed);
                        return Some(CartControlUpdate {
                            mode: CartMode::None,
                            led_on: false,
                        });
                    }
                }
                reg::READ_PTR_LO => {
                    let cur = self.read_ptr();
                    self.set_read_ptr((cur & 0xFF00) | (data as u16));
                }
                reg::READ_PTR_HI => {
                    let cur = self.read_ptr();
                    self.set_read_ptr((cur & 0x00FF) | ((data as u16) << 8));
                }
                reg::WRITE_PTR_LO => {
                    let cur = self.write_ptr();
                    self.set_write_ptr((cur & 0xFF00) | (data as u16));
                }
                reg::WRITE_PTR_HI => {
                    let cur = self.write_ptr();
                    self.set_write_ptr((cur & 0x00FF) | ((data as u16) << 8));
                }
                reg::ID => {}
                _ => {
                    if reg_off == reg::COMMAND {
                        // Publish prior `$DE00` FIFO writes before updating `$DE01`.
                        compiler_fence(Ordering::Release);
                    }
                    self.kff_ram[reg_off as usize].store(data, Ordering::Relaxed);
                }
            }
        }
        None
    }
}

/// Zero-cost `Copy` pairing of [`KffMenuState`] (CCMRAM) and [`DatBuffer`] (SRAM1).
#[derive(Clone, Copy)]
pub struct Mailbox<'a> {
    state: &'a KffMenuState,
    dat: &'a DatBuffer,
}

/// Scoped outgoing FIFO transaction. Resets `write_ptr = 0` on creation; consuming
/// [`Self::send`] executes the `Release` fence, resets FIFO pointers, and writes `$DE01`.
#[must_use = "call .send(command) to publish staged FIFO bytes to the Launcher"]
pub struct FifoTx<'a> {
    mailbox: Mailbox<'a>,
}

/// Typed handle representing an in-flight command awaiting a Launcher reply on `$DE01`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub struct PendingReply {
    expected_cmd: u8,
}

/// Received Launcher reply with `Acquire` ordering complete and `read_ptr == 0`.
pub struct MailboxReply<'a> {
    code: u8,
    mailbox: Mailbox<'a>,
}

impl<'a> Mailbox<'a> {
    pub const fn new(state: &'a KffMenuState, dat: &'a DatBuffer) -> Self {
        Self { state, dat }
    }

    pub fn init(&self) {
        self.state.init();
    }

    /// Resets cartridge mode tracking back to Ultimax boot before releasing C64 `/RESET`.
    pub fn reset_mode_to_ultimax(&self) {
        self.state.reset_mode_to_ultimax();
    }

    /// Atomically checks and clears a pending C64-side 16K-mode restart resync request.
    #[inline(always)]
    pub fn take_resync_requested(&self) -> bool {
        self.state.take_resync_requested()
    }

    #[inline(always)]
    pub const fn state(&self) -> &'a KffMenuState {
        self.state
    }

    #[inline(always)]
    pub const fn dat(&self) -> &'a DatBuffer {
        self.dat
    }

    #[inline(always)]
    pub fn on_read_io1_fast(&self, reg_off: u8) -> (u8, bool) {
        self.state.on_read_io1_fast(reg_off, self.dat)
    }

    #[inline(always)]
    pub fn on_read_fast(
        &self,
        control: u32,
        addr: u16,
        launcher_rom: &[u8; LAUNCHER_SIZE],
    ) -> Option<(u8, bool)> {
        self.state.on_read_fast(control, addr, launcher_rom, self.dat)
    }

    #[inline(always)]
    pub fn advance_read_ptr(&self) {
        self.state.advance_read_ptr();
    }

    #[inline(always)]
    pub fn on_read(
        &self,
        control: u32,
        addr: u16,
        launcher_rom: &[u8; LAUNCHER_SIZE],
    ) -> Option<u8> {
        self.state.on_read(control, addr, launcher_rom, self.dat)
    }

    #[inline(always)]
    pub fn on_write(&self, control: u32, addr: u16, data: u8) -> Option<CartControlUpdate> {
        self.state.on_write(control, addr, data, self.dat)
    }

    /// Posts a zero-payload command (`CMD_SYNC`, `CMD_UPD_FLASHING`).
    pub fn post(&self, command: u8) -> PendingReply {
        self.state.set_command(command);
        PendingReply {
            expected_cmd: command,
        }
    }

    /// Begins a payload command transaction (resets `write_ptr = 0`).
    pub fn begin_tx(&self) -> FifoTx<'a> {
        self.state.set_write_ptr(0);
        FifoTx { mailbox: *self }
    }

    /// Non-blocking poll for a Launcher reply matching `pending`.
    pub fn poll_reply(&self, pending: PendingReply) -> Option<MailboxReply<'a>> {
        let code = self.state.poll_reply(pending.expected_cmd)?;
        Some(MailboxReply {
            code,
            mailbox: *self,
        })
    }
}

impl FifoTx<'_> {
    pub fn write(&mut self, bytes: &[u8]) -> &mut Self {
        self.mailbox.state.stm_write_fifo(self.mailbox.dat, bytes);
        self
    }

    pub fn write_u8(&mut self, byte: u8) -> &mut Self {
        self.write(&[byte])
    }

    /// Consumes the transaction and publishes `command` to `$DE01`.
    pub fn send(self, command: u8) -> PendingReply {
        self.mailbox.post(command)
    }
}

impl PendingReply {
    #[inline(always)]
    pub const fn command(self) -> u8 {
        self.expected_cmd
    }
}

impl MailboxReply<'_> {
    #[inline(always)]
    pub const fn code(&self) -> u8 {
        self.code
    }

    pub fn read_u8(&mut self) -> u8 {
        let mut b = [0u8; 1];
        self.read_bytes(&mut b);
        b[0]
    }

    pub fn read_bytes(&mut self, dst: &mut [u8]) {
        self.mailbox.state.stm_read_fifo(self.mailbox.dat, dst);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::reply;
    use std::boxed::Box;

    fn make_buffers() -> (Box<[u8; LAUNCHER_SIZE]>, Box<DatBuffer>) {
        let mut rom = Box::new([0xFFu8; LAUNCHER_SIZE]);
        rom[0x0000] = 0xCB; // First byte of .upd compatibility marker in Flash
        rom[0x0009] = 0x55; // First non-remapped byte at $8009
        // Virtual CBM80 header at 0x0014..0x001C: cold=$801D, warm=$8042, "CBM80"
        rom[CBM80_HEADER_OFFSET] = 0x1D;
        rom[CBM80_HEADER_OFFSET + 1] = 0x80;
        rom[CBM80_HEADER_OFFSET + 2] = 0x42;
        rom[CBM80_HEADER_OFFSET + 3] = 0x80;
        rom[CBM80_HEADER_OFFSET + 4..CBM80_HEADER_OFFSET + CBM80_HEADER_LEN]
            .copy_from_slice(&CBM80_SIGNATURE);
        rom[0x2000] = 0xA0; // First byte of /ROMH ($A000 in 16K / $E000 in Ultimax)
        rom[0x3FFC] = 0x00; // 6502 RESET vector lo ($FFFC)
        rom[0x3FFD] = 0xFB; // 6502 RESET vector hi ($FFFD)
        (rom, Box::new(DatBuffer::zeroed()))
    }

    #[test]
    fn serves_launcher_rom_and_virtual_cbm80_header() {
        let (rom, dat) = make_buffers();
        let menu = KffMenuState::new();
        let mailbox = Mailbox::new(&menu, &dat);
        mailbox.init();

        // /ROML active (low), /ROMH high, /IO1 high: $8000..$8008 serves virtual CBM80 header
        let roml_ctrl = ctrl::WRITE | ctrl::ROMH | ctrl::IO1 | ctrl::IO2;
        assert_eq!(mailbox.on_read(roml_ctrl, 0x8000, &rom), Some(0x1D));
        assert_eq!(mailbox.on_read(roml_ctrl, 0x8001, &rom), Some(0x80));
        assert_eq!(mailbox.on_read(roml_ctrl, 0x8002, &rom), Some(0x42));
        assert_eq!(mailbox.on_read(roml_ctrl, 0x8003, &rom), Some(0x80));
        for (i, &expected) in CBM80_SIGNATURE.iter().enumerate() {
            assert_eq!(
                mailbox.on_read(roml_ctrl, 0x8004 + i as u16, &rom),
                Some(expected)
            );
        }
        // Bytes past $8008 map directly without offset
        assert_eq!(mailbox.on_read(roml_ctrl, 0x8009, &rom), Some(0x55));

        // /ROMH active (low) at 16K $A000 and Ultimax $FFFC/$FFFD is never remapped
        let romh_ctrl = ctrl::WRITE | ctrl::ROML | ctrl::IO1 | ctrl::IO2;
        assert_eq!(mailbox.on_read(romh_ctrl, 0xA000, &rom), Some(0xA0));
        assert_eq!(mailbox.on_read(romh_ctrl, 0xFFFC, &rom), Some(0x00));
        assert_eq!(mailbox.on_read(romh_ctrl, 0xFFFD, &rom), Some(0xFB));

        // No chip select active -> bus stays tri-stated
        let idle_ctrl = ctrl::WRITE | ctrl::ROML | ctrl::ROMH | ctrl::IO1 | ctrl::IO2;
        assert_eq!(mailbox.on_read(idle_ctrl, 0x0400, &rom), None);
    }

    #[test]
    fn flags_resync_only_when_reentering_16k_mode_after_sync() {
        let (_rom, dat) = make_buffers();
        let menu = KffMenuState::new();
        let mailbox = Mailbox::new(&menu, &dat);
        mailbox.init();

        let io1_write = ctrl::ROML | ctrl::ROMH | ctrl::IO2;

        // Initial Ultimax -> 16K switch must not request a resync.
        let _ = mailbox.post(cmd::SYNC);
        let _ = mailbox.on_write(io1_write, 0xDE02, 0x87);
        assert!(!mailbox.take_resync_requested());

        // A second 16K write while CMD_SYNC is still pending does not need a resync either.
        let _ = mailbox.on_write(io1_write, 0xDE02, 0x87);
        assert!(!mailbox.take_resync_requested());

        // Once C64 has moved past CMD_SYNC (e.g., replied OK or STM32 posted DIR_PAGE),
        // a 16K-mode restart via CBM80 must raise the one-shot resync flag.
        let _ = mailbox.on_write(io1_write, 0xDE01, reply::OK);
        let _ = mailbox.on_write(io1_write, 0xDE02, 0x87);
        assert!(mailbox.take_resync_requested());
        assert!(!mailbox.take_resync_requested());

        // Resetting back to Ultimax clears 16K tracking so the next Ultimax boot is clean.
        mailbox.reset_mode_to_ultimax();
        let _ = mailbox.on_write(io1_write, 0xDE02, 0x87);
        assert!(!mailbox.take_resync_requested());
    }

    #[test]
    fn performs_full_stm32_c64_mailbox_roundtrip() {
        let (rom, dat) = make_buffers();
        let menu = KffMenuState::new();
        let mailbox = Mailbox::new(&menu, &dat);
        mailbox.init();

        let io1_read = ctrl::WRITE | ctrl::ROML | ctrl::ROMH | ctrl::IO2;
        let io1_write = ctrl::ROML | ctrl::ROMH | ctrl::IO2;

        // C64 checks ID register at $DE09
        assert_eq!(mailbox.on_read(io1_read, 0xDE09, &rom), Some(KFF_ID_VALUE));

        // C64 switches from Ultimax -> 16K mode via $DE02
        let update = mailbox.on_write(io1_write, 0xDE02, 0x87);
        assert_eq!(
            update,
            Some(CartControlUpdate {
                mode: CartMode::Mode16k,
                led_on: true,
            })
        );

        // STM32 stages 4 bytes in FIFO via transaction, then posts CMD_STATUS
        let mut tx = mailbox.begin_tx();
        tx.write(&[0x11, 0x22, 0x33, 0x44]);
        let pending = tx.send(cmd::STATUS);
        assert_eq!(pending.command(), cmd::STATUS);

        // C64 polls $DE01, reads 4 bytes from $DE00
        assert_eq!(mailbox.on_read(io1_read, 0xDE01, &rom), Some(cmd::STATUS));
        assert_eq!(mailbox.on_read(io1_read, 0xDE00, &rom), Some(0x11));
        assert_eq!(mailbox.on_read(io1_read, 0xDE00, &rom), Some(0x22));
        assert_eq!(mailbox.on_read(io1_read, 0xDE00, &rom), Some(0x33));
        assert_eq!(mailbox.on_read(io1_read, 0xDE00, &rom), Some(0x44));

        // C64 writes 2 reply bytes to $DE00 and posts REPLY_PING to $DE01
        mailbox.on_write(io1_write, 0xDE00, 0xDE);
        mailbox.on_write(io1_write, 0xDE00, 0xAD);
        mailbox.on_write(io1_write, 0xDE01, reply::PING);

        // STM32 receives REPLY_PING and reads back the 2 bytes from FIFO
        let mut rep = mailbox.poll_reply(pending).expect("reply must be ready");
        assert_eq!(rep.code(), reply::PING);
        let mut rx = [0u8; 2];
        rep.read_bytes(&mut rx);
        assert_eq!(rx, [0xDE, 0xAD]);
    }

    #[test]
    fn protects_id_register_and_exposes_atomic_fifo_pointers() {
        let (rom, dat) = make_buffers();
        let menu = KffMenuState::new();
        let mailbox = Mailbox::new(&menu, &dat);
        mailbox.init();

        let io1_read = ctrl::WRITE | ctrl::ROML | ctrl::ROMH | ctrl::IO2;
        let io1_write = ctrl::ROML | ctrl::ROMH | ctrl::IO2;

        // Stray C64 write to $DE09 must not corrupt KFF_ID_VALUE
        mailbox.on_write(io1_write, 0xDE09, 0xFF);
        assert_eq!(mailbox.on_read(io1_read, 0xDE09, &rom), Some(KFF_ID_VALUE));

        // C64 writes read/write pointers via $DE04..$DE07 and reads them back consistently
        mailbox.on_write(io1_write, 0xDE04, 0x34);
        mailbox.on_write(io1_write, 0xDE05, 0x12);
        mailbox.on_write(io1_write, 0xDE06, 0x78);
        mailbox.on_write(io1_write, 0xDE07, 0x56);
        assert_eq!(menu.read_ptr(), 0x1234);
        assert_eq!(menu.write_ptr(), 0x5678);
        assert_eq!(mailbox.on_read(io1_read, 0xDE04, &rom), Some(0x34));
        assert_eq!(mailbox.on_read(io1_read, 0xDE05, &rom), Some(0x12));
        assert_eq!(mailbox.on_read(io1_read, 0xDE06, &rom), Some(0x78));
        assert_eq!(mailbox.on_read(io1_read, 0xDE07, &rom), Some(0x56));
    }

    #[test]
    fn fast_read_defers_fifo_pointer_increment_until_advance() {
        let (rom, dat) = make_buffers();
        let menu = KffMenuState::new();
        let mailbox = Mailbox::new(&menu, &dat);
        mailbox.init();

        let io1_read = ctrl::WRITE | ctrl::ROML | ctrl::ROMH | ctrl::IO2;
        let mut tx = mailbox.begin_tx();
        tx.write(&[0xAB, 0xCD]);
        let _pending = tx.send(cmd::STATUS);

        // Peek $DE00 does not move read_ptr until advance_read_ptr() is called
        assert_eq!(mailbox.on_read_fast(io1_read, 0xDE00, &rom), Some((0xAB, true)));
        assert_eq!(menu.read_ptr(), 0);
        mailbox.advance_read_ptr();
        assert_eq!(menu.read_ptr(), 1);

        // Next $DE00 read fetches the second byte; non-FIFO reads do not request advance
        assert_eq!(mailbox.on_read_fast(io1_read, 0xDE00, &rom), Some((0xCD, true)));
        assert_eq!(mailbox.on_read_fast(io1_read, 0xDE01, &rom), Some((cmd::STATUS, false)));
        assert_eq!(mailbox.on_read_fast(io1_read, 0xDE09, &rom), Some((KFF_ID_VALUE, false)));
    }
}
