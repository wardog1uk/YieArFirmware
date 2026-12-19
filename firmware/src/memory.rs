//! Static DMA-classified memory pools placed in exact STM32F405 linker regions.
//!
//! All buffers are `NOLOAD` so they consume zero bytes of the 48 KB Flash firmware image,
//! and are wrapped in `kff_core::shared_buffer::SharedBuffer` so thread-mode code and ISRs
//! share them safely via volatile accesses rather than overlapping `&mut` references.

use kff_core::memory_map::{CCMRAM_CRT_SIZE, LAUNCHER_BASE, LAUNCHER_SIZE, SRAM2_SIZE};
use kff_core::protocol::MENU_RAM_SIGNATURE;
use kff_core::shared_buffer::{DatBuffer, SharedBuffer};

/// 64 KB DMA-accessible data buffer in upper SRAM1 (`0x2000_C000..0x2001_BFFF`).
/// Holds CRT banks 0..3, PRG payloads, `.upd` staging image, and EAPI sector backups.
#[used]
#[link_section = ".sram1_dat"]
// SAFETY: Hardware SRAM1 `NOLOAD` region has defined physical bit patterns; every byte
// exchanged over the Mailbox or Flash path is written before being read.
pub static DAT_BUFFER: DatBuffer = unsafe { SharedBuffer::uninit() };

/// 16 KB DMA-accessible scratch and warm-boot buffer in SRAM2 (`0x2001_C000..0x2001_FFFF`).
#[used]
#[link_section = ".sram2_scratch"]
// SAFETY: Hardware SRAM2 `NOLOAD` region has defined physical bit patterns across warm resets.
pub static SCRATCH_BUF: SharedBuffer<SRAM2_SIZE> = unsafe { SharedBuffer::uninit() };

/// 32 KB non-DMA cartridge/freezer RAM in lower CCMRAM (`0x1000_0000..0x1000_7FFF`).
#[used]
#[link_section = ".ccm_crt"]
// SAFETY: Hardware CCMRAM `NOLOAD` region has defined physical bit patterns.
pub static CRT_RAM_BUF: SharedBuffer<CCMRAM_CRT_SIZE> = unsafe { SharedBuffer::uninit() };

/// Copies the 16 KB C64 Launcher ROM from Flash Sector 3 (`0x0800_C000`) into the lower half of
/// zero-wait-state `CRT_RAM_BUF` (`0x1000_0000`, dedicated CPU D-bus CCMRAM) so `kff_menu_bus_handler`
/// never stalls on 5-wait-state Flash D-cache misses during C64 `/ROML`/`/ROMH` read cycles.
///
/// Must be called while `TIM1_CC_IRQn` is disabled (before starting the Launcher bus handler).
pub fn stage_launcher_rom_in_ccmram() {
    let src = unsafe { &*(LAUNCHER_BASE as *const [u8; LAUNCHER_SIZE]) };
    CRT_RAM_BUF.write_slice(0, src);
}

/// Returns a reference to the 16 KB C64 Launcher ROM staged in zero-wait-state CCMRAM (`0x1000_0000`).
#[inline(always)]
pub fn launcher_rom() -> &'static [u8; LAUNCHER_SIZE] {
    unsafe { &*(CRT_RAM_BUF.as_ptr() as *const [u8; LAUNCHER_SIZE]) }
}

/// Writes the warm-boot menu marker into the start of `SRAM2_SCRATCH`.
pub fn set_menu_signature() {
    SCRATCH_BUF.write_slice(0, &MENU_RAM_SIGNATURE);
}

/// Checks for the warm-boot menu marker in `SRAM2_SCRATCH` and clears it if present.
pub fn take_menu_signature() -> bool {
    let mut buf = [0u8; MENU_RAM_SIGNATURE.len()];
    SCRATCH_BUF.read_slice(0, &mut buf);
    if buf == MENU_RAM_SIGNATURE {
        SCRATCH_BUF.write_at(0, 0);
        true
    } else {
        false
    }
}
