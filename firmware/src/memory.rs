//! Static DMA-classified memory pools placed in exact STM32F405 linker regions.
//!
//! All buffers are `NOLOAD` so they consume zero bytes of the 48 KB Flash firmware image.

use core::mem::MaybeUninit;
use kff_core::memory_map::{
    CCMRAM_CRT_SIZE, LAUNCHER_BASE, LAUNCHER_SIZE, SRAM1_DAT_SIZE, SRAM2_SIZE,
};
use kff_core::protocol::MENU_RAM_SIGNATURE;

/// 64 KB DMA-accessible data buffer in upper SRAM1 (`0x2000_C000..0x2001_BFFF`).
/// Holds CRT banks 0..3, PRG payloads, `.upd` staging image, and EAPI sector backups.
#[used]
#[link_section = ".sram1_dat"]
pub static mut DAT_BUFFER: MaybeUninit<[u8; SRAM1_DAT_SIZE]> = MaybeUninit::uninit();

/// 16 KB DMA-accessible scratch and warm-boot buffer in SRAM2 (`0x2001_C000..0x2001_FFFF`).
#[used]
#[link_section = ".sram2_scratch"]
pub static mut SCRATCH_BUF: MaybeUninit<[u8; SRAM2_SIZE]> = MaybeUninit::uninit();

/// 32 KB non-DMA cartridge/freezer RAM in lower CCMRAM (`0x1000_0000..0x1000_7FFF`).
#[used]
#[link_section = ".ccm_crt"]
pub static mut CRT_RAM_BUF: MaybeUninit<[u8; CCMRAM_CRT_SIZE]> = MaybeUninit::uninit();

/// Returns a reference to the 16 KB C64 Launcher ROM in Flash Sector 3 (`0x0800_C000`).
#[inline(always)]
pub fn launcher_rom() -> &'static [u8; LAUNCHER_SIZE] {
    unsafe { &*(LAUNCHER_BASE as *const [u8; LAUNCHER_SIZE]) }
}

/// Returns a mutable pointer to the 64 KB `DAT_BUFFER` in SRAM1.
#[inline(always)]
pub unsafe fn dat_buffer_mut() -> &'static mut [u8; SRAM1_DAT_SIZE] {
    &mut *(*core::ptr::addr_of_mut!(DAT_BUFFER)).as_mut_ptr()
}

/// Writes the warm-boot menu signature into the start of `SRAM2_SCRATCH`.
pub fn set_menu_signature() {
    unsafe {
        let ptr = (*core::ptr::addr_of_mut!(SCRATCH_BUF)).as_mut_ptr() as *mut u8;
        for (i, &b) in MENU_RAM_SIGNATURE.iter().enumerate() {
            core::ptr::write_volatile(ptr.add(i), b);
        }
    }
}

/// Checks for the warm-boot menu signature in `SRAM2_SCRATCH` and clears it if present.
pub fn take_menu_signature() -> bool {
    unsafe {
        let ptr = (*core::ptr::addr_of_mut!(SCRATCH_BUF)).as_mut_ptr() as *mut u8;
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
