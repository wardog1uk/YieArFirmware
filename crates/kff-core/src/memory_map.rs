//! Exact STM32F405RGT6 memory map, flash geometry, and KungFuFlash layout constants.
//!
//! Pinned to ST RM0090 and KungFuFlash commit `c531db3779295cda2582294aabb6c3ff654b1e48`.

/// Internal Flash physical base address (1 MB total).
pub const FLASH_BASE: u32 = 0x0800_0000;
pub const FLASH_TOTAL_SIZE: usize = 1024 * 1024;

/// Firmware occupies Flash Sectors 0..=2 (3 x 16 KB = 48 KB), copied to SRAM1 at boot.
pub const FIRMWARE_SIZE: usize = 48 * 1024;

/// C64 Launcher ROM occupies Flash Sector 3 (16 KB).
pub const LAUNCHER_BASE: u32 = FLASH_BASE + FIRMWARE_SIZE as u32;
pub const LAUNCHER_SIZE: usize = 16 * 1024;

/// Total `.upd` image size (Sectors 0..=3 = 64 KB).
pub const UPD_SIZE: usize = FIRMWARE_SIZE + LAUNCHER_SIZE;

/// SRAM1 (112 KB, DMA-accessible, aliased to `0x0000_0000` when `SYSCFG->MEMRMP = 3`).
pub const SRAM1_BASE: u32 = 0x2000_0000;
pub const SRAM1_SIZE: usize = 112 * 1024;

/// Upper 64 KB of SRAM1: `dat_buffer` (CRT banks 0..3, PRG load, `.upd` staging).
pub const SRAM1_DAT_BASE: u32 = SRAM1_BASE + FIRMWARE_SIZE as u32;
pub const SRAM1_DAT_SIZE: usize = 64 * 1024;

/// SRAM2 (16 KB, DMA-accessible, NOT aliased at `0x0000_0000`): `scratch_buf` & DMA bounce.
pub const SRAM2_BASE: u32 = 0x2001_C000;
pub const SRAM2_SIZE: usize = 16 * 1024;

/// CCMRAM (64 KB, CPU D-bus only, NOT DMA-accessible).
pub const CCMRAM_BASE: u32 = 0x1000_0000;
pub const CCMRAM_SIZE: usize = 64 * 1024;

/// Lower 32 KB of CCMRAM: `.uninit` `crt_ram_buf` (cartridge/freezer RAM).
pub const CCMRAM_CRT_SIZE: usize = 32 * 1024;

/// Initial Main Stack Pointer at top of CCMRAM.
pub const ESTACK: u32 = CCMRAM_BASE + CCMRAM_SIZE as u32;

/// Minimum guaranteed stack headroom asserted at link time.
pub const MIN_STACK_SIZE: usize = 8 * 1024;

/// STM32F405 Flash sector descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlashSector {
    pub index: u8,
    pub offset: u32,
    pub size: u32,
}

/// STM32F405RGT6 12-sector Flash layout (ST RM0090 Table 5).
pub const FLASH_SECTORS: [FlashSector; 12] = [
    FlashSector { index: 0, offset: 0x0000_0000, size: 16 * 1024 },
    FlashSector { index: 1, offset: 0x0000_4000, size: 16 * 1024 },
    FlashSector { index: 2, offset: 0x0000_8000, size: 16 * 1024 },
    FlashSector { index: 3, offset: 0x0000_C000, size: 16 * 1024 },
    FlashSector { index: 4, offset: 0x0001_0000, size: 64 * 1024 },
    FlashSector { index: 5, offset: 0x0002_0000, size: 128 * 1024 },
    FlashSector { index: 6, offset: 0x0004_0000, size: 128 * 1024 },
    FlashSector { index: 7, offset: 0x0006_0000, size: 128 * 1024 },
    FlashSector { index: 8, offset: 0x0008_0000, size: 128 * 1024 },
    FlashSector { index: 9, offset: 0x000A_0000, size: 128 * 1024 },
    FlashSector { index: 10, offset: 0x000C_0000, size: 128 * 1024 },
    FlashSector { index: 11, offset: 0x000E_0000, size: 128 * 1024 },
];

/// Maps a 16 KB CRT bank index (`4..=63`) to its physical STM32 Flash sector (`4..=11`).
///
/// Banks `0..=3` live in `SRAM1_DAT` (`dat_buffer`), not Flash.
/// Banks `4..=7` live in Sector 4 (64 KB).
/// Banks `8..=63` live in Sectors 5..=11 (8 banks per 128 KB sector).
pub const fn crt_bank_to_flash_sector(bank: u8) -> Option<u8> {
    if bank < 4 || bank >= 64 {
        return None;
    }
    Some((bank / 8) + 4)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flash_sectors_cover_exact_1mb_contiguously() {
        let mut expected_offset = 0u32;
        for (i, sector) in FLASH_SECTORS.iter().enumerate() {
            assert_eq!(sector.index as usize, i);
            assert_eq!(sector.offset, expected_offset);
            expected_offset += sector.size;
        }
        assert_eq!(expected_offset as usize, FLASH_TOTAL_SIZE);
    }

    #[test]
    fn sram_layout_is_contiguous_and_exact() {
        assert_eq!(FIRMWARE_SIZE + SRAM1_DAT_SIZE, SRAM1_SIZE);
        assert_eq!(SRAM1_DAT_BASE + SRAM1_DAT_SIZE as u32, SRAM2_BASE);
        assert_eq!(SRAM1_SIZE + SRAM2_SIZE + CCMRAM_SIZE, 192 * 1024);
    }

    #[test]
    fn crt_bank_sector_mapping_matches_kff_geometry() {
        assert_eq!(crt_bank_to_flash_sector(0), None);
        assert_eq!(crt_bank_to_flash_sector(3), None);
        assert_eq!(crt_bank_to_flash_sector(4), Some(4));
        assert_eq!(crt_bank_to_flash_sector(7), Some(4));
        assert_eq!(crt_bank_to_flash_sector(8), Some(5));
        assert_eq!(crt_bank_to_flash_sector(15), Some(5));
        assert_eq!(crt_bank_to_flash_sector(56), Some(11));
        assert_eq!(crt_bank_to_flash_sector(63), Some(11));
        assert_eq!(crt_bank_to_flash_sector(64), None);
    }
}
