//! Static DMA-classified memory pools placed in exact STM32F405 linker regions.
//!
//! All buffers are `NOLOAD` so they consume zero bytes of the 48 KB Flash firmware image,
//! and are wrapped in `SharedPool` (`UnsafeCell`) so thread-mode code and ISRs access them
//! strictly via raw pointers rather than overlapping `&mut` references.

use core::cell::UnsafeCell;
use core::mem::MaybeUninit;
use kff_core::memory_map::{
    CCMRAM_CRT_SIZE, LAUNCHER_BASE, LAUNCHER_SIZE, SRAM1_DAT_SIZE, SRAM2_SIZE,
};
use kff_core::protocol::MENU_RAM_SIGNATURE;

/// Interrupt-shared static byte pool backed by `UnsafeCell<MaybeUninit<[u8; N]>>`.
#[repr(transparent)]
pub struct SharedPool<const N: usize>(UnsafeCell<MaybeUninit<[u8; N]>>);

// SAFETY: Concurrent access between single-core thread mode and ISRs is synchronized
// explicitly via volatile raw-pointer accesses, atomic handshakes, or masked IRQs.
unsafe impl<const N: usize> Sync for SharedPool<N> {}

impl<const N: usize> SharedPool<N> {
    pub const fn uninit() -> Self {
        Self(UnsafeCell::new(MaybeUninit::uninit()))
    }

    #[inline(always)]
    pub fn as_ptr(&self) -> *mut u8 {
        self.0.get() as *mut u8
    }
}

/// 64 KB DMA-accessible data buffer in upper SRAM1 (`0x2000_C000..0x2001_BFFF`).
/// Holds CRT banks 0..3, PRG payloads, `.upd` staging image, and EAPI sector backups.
#[used]
#[link_section = ".sram1_dat"]
pub static DAT_BUFFER: SharedPool<SRAM1_DAT_SIZE> = SharedPool::uninit();

/// 16 KB DMA-accessible scratch and warm-boot buffer in SRAM2 (`0x2001_C000..0x2001_FFFF`).
#[used]
#[link_section = ".sram2_scratch"]
pub static SCRATCH_BUF: SharedPool<SRAM2_SIZE> = SharedPool::uninit();

/// 32 KB non-DMA cartridge/freezer RAM in lower CCMRAM (`0x1000_0000..0x1000_7FFF`).
#[used]
#[link_section = ".ccm_crt"]
pub static CRT_RAM_BUF: SharedPool<CCMRAM_CRT_SIZE> = SharedPool::uninit();

/// Returns a reference to the 16 KB C64 Launcher ROM in Flash Sector 3 (`0x0800_C000`).
#[inline(always)]
pub fn launcher_rom() -> &'static [u8; LAUNCHER_SIZE] {
    unsafe { &*(LAUNCHER_BASE as *const [u8; LAUNCHER_SIZE]) }
}

/// Returns a raw pointer to the 64 KB `DAT_BUFFER` in SRAM1 (never creates overlapping `&mut`).
#[inline(always)]
pub fn dat_buffer_ptr() -> *mut u8 {
    DAT_BUFFER.as_ptr()
}

/// Writes the warm-boot menu signature into the start of `SRAM2_SCRATCH`.
pub fn set_menu_signature() {
    let ptr = SCRATCH_BUF.as_ptr();
    unsafe {
        for (i, &b) in MENU_RAM_SIGNATURE.iter().enumerate() {
            core::ptr::write_volatile(ptr.add(i), b);
        }
    }
}

/// Checks for the warm-boot menu signature in `SRAM2_SCRATCH` and clears it if present.
pub fn take_menu_signature() -> bool {
    let ptr = SCRATCH_BUF.as_ptr();
    unsafe {
        let mut matched = true;
        for (i, &b) in MENU_RAM_SIGNATURE.iter().enumerate() {
            if core::ptr::read_volatile(ptr.add(i)) != b {
                matched = false;
                break;
            }
        }
        if matched {
            core::ptr::write_volatile(ptr, 0);
        }
        matched
    }
}
