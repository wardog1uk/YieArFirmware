//! Pure, host-testable KungFuFlash/YieArFirmware Launcher & Mailbox cartridge mapper.
//!
//! Uses `AtomicU8` interior mutability for the 256-byte mailbox RAM and raw-pointer
//! volatile byte accesses for the 64 KB `dat_buffer`, so thread-mode firmware code and
//! the priority-0 `TIM1_CC` bus ISR can share `&KffMenuState` without overlapping `&mut`
//! references (avoiding Rust aliasing UB while compiling to single `ldrb`/`strb` ops).
//!
//! Serves:
//! - `/ROML` or `/ROMH` low: 16 KB Launcher ROM (`launcher_rom[addr & 0x3FFF]`)
//! - `/IO1` (`$DE00..$DEFF`): `$DE00` auto-incrementing FIFO into `dat_buffer`,
//!   `$DE02` cartridge mode switch, and 256-byte mailbox RAM (`kff_ram`).

use core::sync::atomic::{compiler_fence, AtomicU8, Ordering};

use crate::bus::{ctrl, CartControlUpdate, CartMode};
use crate::memory_map::LAUNCHER_SIZE;
use crate::protocol::{cmd, reg, KFF_ID_VALUE};

/// Interrupt-safe stateful mailbox backing the C64 launcher over `$DE00..$DEFF`.
pub struct KffMenuState {
    kff_ram: [AtomicU8; 256],
}

impl Default for KffMenuState {
    fn default() -> Self {
        Self::new()
    }
}

impl KffMenuState {
    pub const fn new() -> Self {
        #[allow(clippy::declare_interior_mutable_const)]
        const ZERO: AtomicU8 = AtomicU8::new(0);
        Self {
            kff_ram: [ZERO; 256],
        }
    }

    /// Initializes the mailbox registers for launcher startup (`KFF_ID = 0x2A`, `CMD_NONE`).
    pub fn init(&self) {
        for slot in &self.kff_ram {
            slot.store(0, Ordering::Relaxed);
        }
        self.kff_ram[reg::ID as usize].store(KFF_ID_VALUE, Ordering::Relaxed);
        self.set_command(cmd::NONE);
    }

    #[inline(always)]
    pub fn read_ptr(&self) -> u16 {
        u16::from_le_bytes([
            self.kff_ram[reg::READ_PTR_LO as usize].load(Ordering::Relaxed),
            self.kff_ram[reg::READ_PTR_HI as usize].load(Ordering::Relaxed),
        ])
    }

    #[inline(always)]
    pub fn set_read_ptr(&self, val: u16) {
        let [lo, hi] = val.to_le_bytes();
        self.kff_ram[reg::READ_PTR_LO as usize].store(lo, Ordering::Relaxed);
        self.kff_ram[reg::READ_PTR_HI as usize].store(hi, Ordering::Relaxed);
    }

    #[inline(always)]
    pub fn write_ptr(&self) -> u16 {
        u16::from_le_bytes([
            self.kff_ram[reg::WRITE_PTR_LO as usize].load(Ordering::Relaxed),
            self.kff_ram[reg::WRITE_PTR_HI as usize].load(Ordering::Relaxed),
        ])
    }

    #[inline(always)]
    pub fn set_write_ptr(&self, val: u16) {
        let [lo, hi] = val.to_le_bytes();
        self.kff_ram[reg::WRITE_PTR_LO as usize].store(lo, Ordering::Relaxed);
        self.kff_ram[reg::WRITE_PTR_HI as usize].store(hi, Ordering::Relaxed);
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
    ///
    /// # Safety
    /// `dat_buf` must point to a valid 65,536-byte buffer (`SRAM1_DAT_SIZE`).
    pub unsafe fn stm_write_fifo(&self, dat_buf: *mut u8, data: &[u8]) {
        let mut ptr = self.write_ptr();
        for &b in data {
            core::ptr::write_volatile(dat_buf.add(ptr as usize), b);
            ptr = ptr.wrapping_add(1);
        }
        self.set_write_ptr(ptr);
    }

    /// STM32 side: reads incoming bytes written by C64 from the 64 KB `dat_buffer` starting at `read_ptr`.
    ///
    /// # Safety
    /// `dat_buf` must point to a valid 65,536-byte buffer (`SRAM1_DAT_SIZE`).
    pub unsafe fn stm_read_fifo(&self, dat_buf: *const u8, out: &mut [u8]) {
        let mut ptr = self.read_ptr();
        for slot in out.iter_mut() {
            *slot = core::ptr::read_volatile(dat_buf.add(ptr as usize));
            ptr = ptr.wrapping_add(1);
        }
        self.set_read_ptr(ptr);
    }

    /// C64 bus read cycle callback. Returns `Some(byte)` when the cartridge drives the data bus.
    ///
    /// # Safety
    /// `dat_buf` must point to a valid 65,536-byte buffer (`SRAM1_DAT_SIZE`).
    #[inline(always)]
    pub unsafe fn on_read(
        &self,
        control: u32,
        addr: u16,
        launcher_rom: &[u8; LAUNCHER_SIZE],
        dat_buf: *const u8,
    ) -> Option<u8> {
        if (control & (ctrl::ROML | ctrl::ROMH)) != (ctrl::ROML | ctrl::ROMH) {
            return Some(launcher_rom[(addr & 0x3FFF) as usize]);
        }

        if (control & ctrl::IO1) == 0 {
            let reg_off = (addr & 0xFF) as u8;
            if reg_off == reg::DATA {
                let ptr = self.read_ptr();
                self.set_read_ptr(ptr.wrapping_add(1));
                return Some(core::ptr::read_volatile(dat_buf.add(ptr as usize)));
            }
            return Some(self.kff_ram[reg_off as usize].load(Ordering::Relaxed));
        }

        None
    }

    /// C64 bus write cycle callback. Returns `Some(CartControlUpdate)` when `$DE02` changes mode.
    ///
    /// # Safety
    /// `dat_buf` must point to a valid 65,536-byte buffer (`SRAM1_DAT_SIZE`).
    #[inline(always)]
    pub unsafe fn on_write(
        &self,
        control: u32,
        addr: u16,
        data: u8,
        dat_buf: *mut u8,
    ) -> Option<CartControlUpdate> {
        if (control & ctrl::IO1) == 0 {
            let reg_off = (addr & 0xFF) as u8;
            match reg_off {
                reg::DATA => {
                    let ptr = self.write_ptr();
                    core::ptr::write_volatile(dat_buf.add(ptr as usize), data);
                    self.set_write_ptr(ptr.wrapping_add(1));
                }
                reg::CONTROL => {
                    if (data & 0x01) != 0 {
                        return Some(CartControlUpdate {
                            mode: CartMode::Mode16k,
                            led_on: true,
                        });
                    } else {
                        return Some(CartControlUpdate {
                            mode: CartMode::None,
                            led_on: false,
                        });
                    }
                }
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_map::SRAM1_DAT_SIZE;
    use crate::protocol::reply;
    use core::cell::UnsafeCell;
    use std::boxed::Box;

    fn make_buffers() -> (Box<[u8; LAUNCHER_SIZE]>, Box<UnsafeCell<[u8; SRAM1_DAT_SIZE]>>) {
        let mut rom = Box::new([0xFFu8; LAUNCHER_SIZE]);
        rom[0x0000] = 0xCB; // First byte at $8000
        rom[0x3FFC] = 0x00; // 6502 RESET vector lo ($FFFC)
        rom[0x3FFD] = 0xFB; // 6502 RESET vector hi ($FFFD)
        (rom, Box::new(UnsafeCell::new([0u8; SRAM1_DAT_SIZE])))
    }

    #[test]
    fn serves_launcher_rom_in_16k_and_ultimax_windows() {
        let (rom, dat) = make_buffers();
        let dat_ptr = dat.get() as *const u8;
        let menu = KffMenuState::new();
        menu.init();

        // /ROML active (low), /ROMH high, /IO1 high
        let roml_ctrl = ctrl::WRITE | ctrl::ROMH | ctrl::IO1 | ctrl::IO2;
        assert_eq!(unsafe { menu.on_read(roml_ctrl, 0x8000, &rom, dat_ptr) }, Some(0xCB));

        // /ROMH active (low) at Ultimax $FFFC/$FFFD
        let romh_ctrl = ctrl::WRITE | ctrl::ROML | ctrl::IO1 | ctrl::IO2;
        assert_eq!(unsafe { menu.on_read(romh_ctrl, 0xFFFC, &rom, dat_ptr) }, Some(0x00));
        assert_eq!(unsafe { menu.on_read(romh_ctrl, 0xFFFD, &rom, dat_ptr) }, Some(0xFB));

        // No chip select active -> bus stays tri-stated
        let idle_ctrl = ctrl::WRITE | ctrl::ROML | ctrl::ROMH | ctrl::IO1 | ctrl::IO2;
        assert_eq!(unsafe { menu.on_read(idle_ctrl, 0x0400, &rom, dat_ptr) }, None);
    }

    #[test]
    fn performs_full_stm32_c64_mailbox_roundtrip() {
        let (rom, dat) = make_buffers();
        let dat_ptr = dat.get() as *mut u8;
        let menu = KffMenuState::new();
        menu.init();

        let io1_read = ctrl::WRITE | ctrl::ROML | ctrl::ROMH | ctrl::IO2;
        let io1_write = ctrl::ROML | ctrl::ROMH | ctrl::IO2;

        // C64 checks ID register at $DE09
        assert_eq!(
            unsafe { menu.on_read(io1_read, 0xDE09, &rom, dat_ptr) },
            Some(KFF_ID_VALUE)
        );

        // C64 switches from Ultimax -> 16K mode via $DE02
        let update = unsafe { menu.on_write(io1_write, 0xDE02, 0x87, dat_ptr) };
        assert_eq!(
            update,
            Some(CartControlUpdate {
                mode: CartMode::Mode16k,
                led_on: true,
            })
        );

        // STM32 stages 4 bytes in FIFO without touching $DE01, then posts CMD_STATUS
        menu.set_write_ptr(0);
        unsafe { menu.stm_write_fifo(dat_ptr, &[0x11, 0x22, 0x33, 0x44]) };
        menu.set_command(cmd::STATUS);

        // C64 polls $DE01, reads 4 bytes from $DE00
        assert_eq!(unsafe { menu.on_read(io1_read, 0xDE01, &rom, dat_ptr) }, Some(cmd::STATUS));
        assert_eq!(unsafe { menu.on_read(io1_read, 0xDE00, &rom, dat_ptr) }, Some(0x11));
        assert_eq!(unsafe { menu.on_read(io1_read, 0xDE00, &rom, dat_ptr) }, Some(0x22));
        assert_eq!(unsafe { menu.on_read(io1_read, 0xDE00, &rom, dat_ptr) }, Some(0x33));
        assert_eq!(unsafe { menu.on_read(io1_read, 0xDE00, &rom, dat_ptr) }, Some(0x44));

        // C64 writes 2 reply bytes to $DE00 and posts REPLY_PING to $DE01
        unsafe {
            menu.on_write(io1_write, 0xDE00, 0xDE, dat_ptr);
            menu.on_write(io1_write, 0xDE00, 0xAD, dat_ptr);
            menu.on_write(io1_write, 0xDE01, reply::PING, dat_ptr);
        }

        // STM32 receives REPLY_PING and reads back the 2 bytes from FIFO
        assert_eq!(menu.poll_reply(cmd::STATUS), Some(reply::PING));
        let mut rx = [0u8; 2];
        unsafe { menu.stm_read_fifo(dat_ptr, &mut rx) };
        assert_eq!(rx, [0xDE, 0xAD]);
    }
}
