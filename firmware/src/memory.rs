//! Static DMA-classified memory pools placed in exact STM32F405 linker regions.
//!
//! All buffers are `NOLOAD` so they consume zero bytes of the 48 KB Flash firmware image.

use core::mem::MaybeUninit;
use kff_core::memory_map::{CCMRAM_CRT_SIZE, SRAM1_DAT_SIZE, SRAM2_SIZE};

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
