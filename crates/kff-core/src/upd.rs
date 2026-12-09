//! Bidirectional `.upd` firmware image validation.
//!
//! Validates both:
//! 1. Stock KungFuFlash compatibility marker (`0xC000`, 20-byte PETSCII `"Kung Fu Flash..."`)
//!    and NTSC v1.0/v1.1 safety policy (pinned `firmware/loader.c:413-436`).
//! 2. Structural integrity of the ARM Cortex-M4 vector table (`0x0000..0x0007`) and
//!    6502 Ultimax launcher vectors (`0xFFFA..0xFFFF`) before erasing any Flash sector.

use crate::memory_map::{
    CCMRAM_BASE, CCMRAM_SIZE, FIRMWARE_SIZE, FLASH_BASE, SRAM1_BASE, SRAM1_SIZE, SRAM2_SIZE,
    UPD_SIZE,
};
use crate::petscii::convert_to_ascii;

/// Length of the PETSCII firmware name field at offset `0xC000`.
pub const FW_NAME_SIZE: usize = 20;

/// Required 13-byte ASCII prefix after PETSCII decoding for stock KFF compatibility.
pub const STOCK_COMPAT_PREFIX: &[u8; 13] = b"Kung Fu Flash";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdError {
    InvalidLength(usize),
    InvalidStackPointer(u32),
    InvalidResetHandler(u32),
    InvalidC64ResetVector(u16),
    MissingCompatMarker,
    IncompatibleNtscStockVersion,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdInfo {
    /// Decoded NUL-terminated ASCII firmware identifier from `.upd` offset `0xC000`.
    pub name: [u8; FW_NAME_SIZE],
    pub name_len: usize,
    pub initial_sp: u32,
    pub reset_handler: u32,
    pub c64_reset_vector: u16,
}

impl UpdInfo {
    pub fn name_bytes(&self) -> &[u8] {
        &self.name[..self.name_len]
    }
}

/// Validates a complete 64 KB `.upd` image in RAM before any Flash erase occurs.
pub fn validate_upd(image: &[u8], is_ntsc: bool) -> Result<UpdInfo, UpdError> {
    if image.len() != UPD_SIZE {
        return Err(UpdError::InvalidLength(image.len()));
    }
    let mut arm_vec = [0u8; 8];
    arm_vec.copy_from_slice(&image[0..8]);
    let mut marker = [0u8; FW_NAME_SIZE];
    marker.copy_from_slice(&image[FIRMWARE_SIZE..FIRMWARE_SIZE + FW_NAME_SIZE]);
    let c64_vec = [image[0xFFFC], image[0xFFFD]];
    validate_upd_fields(&arm_vec, &marker, &c64_vec, is_ntsc)
}

/// Validates a 64 KB `.upd` image directly from a raw pointer (using volatile reads,
/// avoiding creating slice references to interrupt-shared `DAT_BUFFER`).
///
/// # Safety
/// If `len == UPD_SIZE`, `ptr` must be valid for reads of 65,536 bytes.
pub unsafe fn validate_upd_ptr(ptr: *const u8, len: usize, is_ntsc: bool) -> Result<UpdInfo, UpdError> {
    if len != UPD_SIZE {
        return Err(UpdError::InvalidLength(len));
    }
    let mut arm_vec = [0u8; 8];
    for (i, slot) in arm_vec.iter_mut().enumerate() {
        *slot = core::ptr::read_volatile(ptr.add(i));
    }
    let mut marker = [0u8; FW_NAME_SIZE];
    for (i, slot) in marker.iter_mut().enumerate() {
        *slot = core::ptr::read_volatile(ptr.add(FIRMWARE_SIZE + i));
    }
    let c64_vec = [
        core::ptr::read_volatile(ptr.add(0xFFFC)),
        core::ptr::read_volatile(ptr.add(0xFFFD)),
    ];
    validate_upd_fields(&arm_vec, &marker, &c64_vec, is_ntsc)
}

fn validate_upd_fields(
    arm_vec: &[u8; 8],
    marker_slice: &[u8; FW_NAME_SIZE],
    c64_vec: &[u8; 2],
    is_ntsc: bool,
) -> Result<UpdInfo, UpdError> {
    // 1. Validate Cortex-M4 initial SP (4-byte aligned, inside CCMRAM or SRAM1+SRAM2).
    let initial_sp = u32::from_le_bytes([arm_vec[0], arm_vec[1], arm_vec[2], arm_vec[3]]);
    let in_ccm = initial_sp > CCMRAM_BASE && initial_sp <= CCMRAM_BASE + CCMRAM_SIZE as u32;
    let in_sram =
        initial_sp > SRAM1_BASE && initial_sp <= SRAM1_BASE + (SRAM1_SIZE + SRAM2_SIZE) as u32;
    if (initial_sp & 0x3) != 0 || (!in_ccm && !in_sram) {
        return Err(UpdError::InvalidStackPointer(initial_sp));
    }

    // 2. Validate Cortex-M4 Reset_Handler (Thumb bit set, inside 48 KB remapped SRAM1 or Flash).
    let reset_handler = u32::from_le_bytes([arm_vec[4], arm_vec[5], arm_vec[6], arm_vec[7]]);
    let reset_addr = reset_handler & !1;
    let in_remapped_fw = reset_addr >= 0x0000_0008 && reset_addr < FIRMWARE_SIZE as u32;
    let in_flash_fw = reset_addr >= FLASH_BASE + 8 && reset_addr < FLASH_BASE + FIRMWARE_SIZE as u32;
    if (reset_handler & 1) == 0 || (!in_remapped_fw && !in_flash_fw) {
        return Err(UpdError::InvalidResetHandler(reset_handler));
    }

    // 3. Validate 6502 Ultimax Reset vector at `$FFFC..$FFFD` (`.upd` offset `0xFFFC..0xFFFD`).
    let c64_reset_vector = u16::from_le_bytes([c64_vec[0], c64_vec[1]]);
    let valid_c64_reset = (0xE000..=0xFFF9).contains(&c64_reset_vector);
    if !valid_c64_reset {
        return Err(UpdError::InvalidC64ResetVector(c64_reset_vector));
    }

    // 4. Decode and verify the 20-byte PETSCII stock compatibility marker at `0xC000`.
    let (name, name_len) = convert_to_ascii::<FW_NAME_SIZE>(marker_slice);
    if name_len < STOCK_COMPAT_PREFIX.len() || &name[..13] != STOCK_COMPAT_PREFIX {
        return Err(UpdError::MissingCompatMarker);
    }

    // 5. Preserve stock NTSC safety policy blocking PAL-only stock v1.0/v1.1 on NTSC machines.
    if is_ntsc
        && name_len >= 18
        && &name[13..17] == b" v1."
        && (name[17] == b'0' || name[17] == b'1')
    {
        return Err(UpdError::IncompatibleNtscStockVersion);
    }

    Ok(UpdInfo {
        name,
        name_len,
        initial_sp,
        reset_handler,
        c64_reset_vector,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory_map::ESTACK;
    use crate::petscii::ascii_to_petscii_shifted;
    use std::vec;
    use std::vec::Vec;

    fn make_valid_upd(marker_ascii: &[u8]) -> Vec<u8> {
        let mut buf = vec![0xFFu8; UPD_SIZE];
        buf[0..4].copy_from_slice(&ESTACK.to_le_bytes());
        buf[4..8].copy_from_slice(&0x0000_0195u32.to_le_bytes());
        for (i, &b) in marker_ascii.iter().take(FW_NAME_SIZE - 1).enumerate() {
            buf[FIRMWARE_SIZE + i] = ascii_to_petscii_shifted(b);
        }
        buf[FIRMWARE_SIZE + marker_ascii.len().min(FW_NAME_SIZE - 1)] = 0;
        buf[0xFFFC..0xFFFE].copy_from_slice(&0xFB00u16.to_le_bytes());
        buf
    }

    #[test]
    fn accepts_valid_yiearfirmware_and_stock_images() {
        let yiear = make_valid_upd(b"Kung Fu Flash Y0.1 ");
        let info = validate_upd(&yiear, true).expect("YieArFirmware .upd must pass on NTSC");
        assert_eq!(info.name_bytes(), b"Kung Fu Flash Y0.1 ");
        assert_eq!(info.initial_sp, ESTACK);
        assert_eq!(info.reset_handler, 0x0000_0195);
        assert_eq!(info.c64_reset_vector, 0xFB00);

        let stock_modern = make_valid_upd(b"Kung Fu Flash 1.50 ");
        assert!(validate_upd(&stock_modern, true).is_ok());
        assert!(validate_upd(&stock_modern, false).is_ok());
    }

    #[test]
    fn enforces_stock_ntsc_pal_only_policy() {
        let stock_v10 = make_valid_upd(b"Kung Fu Flash v1.09");
        assert!(validate_upd(&stock_v10, false).is_ok());
        assert_eq!(
            validate_upd(&stock_v10, true),
            Err(UpdError::IncompatibleNtscStockVersion)
        );

        let stock_v11 = make_valid_upd(b"Kung Fu Flash v1.12");
        assert_eq!(
            validate_upd(&stock_v11, true),
            Err(UpdError::IncompatibleNtscStockVersion)
        );
    }

    #[test]
    fn rejects_corrupt_structure_before_erase() {
        let mut buf = make_valid_upd(b"Kung Fu Flash Y0.1 ");
        assert_eq!(
            validate_upd(&buf[..1024], false),
            Err(UpdError::InvalidLength(1024))
        );

        // Unaligned / out-of-range SP
        buf[0..4].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        assert_eq!(
            validate_upd(&buf, false),
            Err(UpdError::InvalidStackPointer(0xFFFF_FFFF))
        );

        // Missing Thumb bit in Reset_Handler
        let mut buf = make_valid_upd(b"Kung Fu Flash Y0.1 ");
        buf[4..8].copy_from_slice(&0x0000_0194u32.to_le_bytes());
        assert_eq!(
            validate_upd(&buf, false),
            Err(UpdError::InvalidResetHandler(0x0000_0194))
        );

        // Erased 6502 reset vector
        let mut buf = make_valid_upd(b"Kung Fu Flash Y0.1 ");
        buf[0xFFFC..0xFFFE].copy_from_slice(&0xFFFFu16.to_le_bytes());
        assert_eq!(
            validate_upd(&buf, false),
            Err(UpdError::InvalidC64ResetVector(0xFFFF))
        );

        // Wrong compatibility marker
        let buf = make_valid_upd(b"Not A Valid Marker ");
        assert_eq!(validate_upd(&buf, false), Err(UpdError::MissingCompatMarker));
    }
}
