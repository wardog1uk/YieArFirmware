//! C64 <-> STM32 mailbox protocol over `/IO1` (`$DE00..$DEFF`).
//!
//! Register map (compatible with KungFuFlash launcher protocol):
//! - `$DE00`: Auto-incrementing FIFO data byte into 64 KB `dat_buffer`
//! - `$DE01`: Command / Reply register
//! - `$DE02`: Cartridge mode control (`bit 0`: 1 = 16K+LED, 0 = Off)
//! - `$DE03`: RAM read/write scratch test register
//! - `$DE04..$DE05`: 16-bit LE read pointer into `dat_buffer`
//! - `$DE06..$DE07`: 16-bit LE write pointer into `dat_buffer`
//! - `$DE09`: Cartridge ID register (`0x2A`)

use crate::fat::DirEntry;
use crate::petscii::ascii_to_screen_code;

/// Fixed KFF / Yie Ar Firmware presence ID at `$DE09`.
pub const KFF_ID_VALUE: u8 = 0x2A;

const fn parse_u8(s: &str) -> u8 {
    let bytes = s.as_bytes();
    assert!(!bytes.is_empty(), "version component must not be empty");
    let mut val: u16 = 0;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        assert!(b >= b'0' && b <= b'9', "version component must be numeric");
        val = val * 10 + (b - b'0') as u16;
        assert!(val <= u8::MAX as u16, "version component overflows u8");
        i += 1;
    }
    val as u8
}

/// Firmware version components derived from workspace `Cargo.toml` (`[workspace.package].version`).
pub const FW_VERSION_MAJOR: u8 = parse_u8(env!("CARGO_PKG_VERSION_MAJOR"));
pub const FW_VERSION_MINOR: u8 = parse_u8(env!("CARGO_PKG_VERSION_MINOR"));
pub const FW_VERSION_PATCH: u8 = parse_u8(env!("CARGO_PKG_VERSION_PATCH"));

/// Packed nibble version byte sent in `StatusPacket` (high nibble = major, low nibble = minor).
pub const FW_VERSION_BYTE: u8 = {
    assert!(
        FW_VERSION_MAJOR <= 0x0F && FW_VERSION_MINOR <= 0x0F,
        "major/minor version must fit in 4 bits (0..=15)"
    );
    (FW_VERSION_MAJOR << 4) | FW_VERSION_MINOR
};

/// Concise display/filename version string (`"0.2"` when patch is 0 and no prerelease, else full semver).
pub const FW_VERSION_SHORT: &str =
    if FW_VERSION_PATCH == 0 && env!("CARGO_PKG_VERSION_PRE").is_empty() {
        concat!(
            env!("CARGO_PKG_VERSION_MAJOR"),
            ".",
            env!("CARGO_PKG_VERSION_MINOR")
        )
    } else {
        env!("CARGO_PKG_VERSION")
    };

/// Warm-boot RAM signature stored at start of `SRAM2_SCRATCH` across `NVIC_SystemReset()`
/// to force entry into the launcher menu (e.g., when the physical Menu button is pressed).
pub const MENU_RAM_SIGNATURE: [u8; 12] = *b"YieAr:Menu!\0";

/// Directory browser layout constants shared between STM32 firmware and C64 launcher.
pub const PAGE_ENTRIES: usize = 16;
pub const ROW_WIDTH: usize = 38;
pub const PATH_DISPLAY_WIDTH: usize = 32;

/// Bitflags in the `CMD_DIR_PAGE` header byte.
pub mod dir_flags {
    pub const HAS_PREV: u8 = 1 << 0;
    pub const HAS_NEXT: u8 = 1 << 1;
    pub const IN_SUBDIR: u8 = 1 << 2;
    pub const IS_NTSC: u8 = 1 << 3;
    pub const IS_FAT32: u8 = 1 << 4;
}

/// Register offsets within `$DE00..$DEFF` (`/IO1`).
pub mod reg {
    pub const DATA: u8 = 0x00;
    pub const COMMAND: u8 = 0x01;
    pub const CONTROL: u8 = 0x02;
    pub const RAM_TEST: u8 = 0x03;
    pub const READ_PTR_LO: u8 = 0x04;
    pub const READ_PTR_HI: u8 = 0x05;
    pub const WRITE_PTR_LO: u8 = 0x06;
    pub const WRITE_PTR_HI: u8 = 0x07;
    pub const ID: u8 = 0x09;
}

/// Commands sent from STM32 -> C64 via `$DE01`.
pub mod cmd {
    pub const NONE: u8 = 0x00;
    /// Non-blocking banner message (`[len, screen_codes...]`); C64 replies `REPLY_OK` immediately.
    pub const MESSAGE: u8 = 0x01;
    /// Blocking warning dialog (`[len, screen_codes...]`); C64 waits for key then replies `REPLY_OK`.
    pub const WARNING: u8 = 0x02;
    /// Flashing progress screen; C64 displays warning, replies `REPLY_OK`, and waits for reset.
    pub const UPD_FLASHING: u8 = 0x03;
    /// Directory browser page (`[flags, count, selected, page_no, path[32], rows[count][38]]`).
    pub const DIR_PAGE: u8 = 0x0A;
    /// `.upd` confirmation dialog (`[name_len, name_screen_codes[20]]`).
    pub const UPD_CONFIRM: u8 = 0x0B;
    pub const WAIT_RESET: u8 = 0x0C;
    pub const SYNC: u8 = 0x55;
    /// Status/diagnostic packet (`[is_ntsc, ccr1_lo, ccr1_hi, phi2_offset, ping_lo, ping_hi, echo, fw_ver]`).
    pub const STATUS: u8 = 0x56;
}

/// Replies sent from C64 -> STM32 via `$DE01`.
pub mod reply {
    pub const OK: u8 = 0x80;
    pub const CANCEL: u8 = 0x81;
    pub const CONFIRM_OK: u8 = 0x82;
    pub const DIR_UP: u8 = 0x84;
    pub const DIR_PREV: u8 = 0x85;
    pub const SELECT: u8 = 0x86;
    pub const DIR_NEXT: u8 = 0x87;
    pub const RESET: u8 = 0x8C;
    pub const PING: u8 = 0x8D;
    pub const STATUS: u8 = 0x8E;
}

/// Milestone 1/2 fixed 8-byte status payload transferred STM32 -> C64 via `$DE00`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusPacket {
    pub is_ntsc: bool,
    pub phi2_ticks: u16,
    pub phi2_offset: i8,
    pub ping_count: u16,
    pub last_echo: u8,
    pub fw_version: u8, // High nibble = major, low nibble = minor (e.g. 0x02 = v0.2)
}

impl StatusPacket {
    pub const SIZE: usize = 8;

    pub const fn to_bytes(self) -> [u8; Self::SIZE] {
        let [t_lo, t_hi] = self.phi2_ticks.to_le_bytes();
        let [p_lo, p_hi] = self.ping_count.to_le_bytes();
        [
            if self.is_ntsc { 1 } else { 0 },
            t_lo,
            t_hi,
            self.phi2_offset as u8,
            p_lo,
            p_hi,
            self.last_echo,
            self.fw_version,
        ]
    }

    pub const fn from_bytes(b: [u8; Self::SIZE]) -> Self {
        Self {
            is_ntsc: b[0] != 0,
            phi2_ticks: u16::from_le_bytes([b[1], b[2]]),
            phi2_offset: b[3] as i8,
            ping_count: u16::from_le_bytes([b[4], b[5]]),
            last_echo: b[6],
            fw_version: b[7],
        }
    }
}

/// Formats a `DirEntry` into a 38-byte C64 screen-code row: `[34-char name][space][3-char badge]`.
pub fn format_dir_row(entry: &DirEntry) -> [u8; ROW_WIDTH] {
    let mut row = [0x20u8; ROW_WIDTH]; // 0x20 = space in C64 screen codes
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
pub fn format_parent_row() -> [u8; ROW_WIDTH] {
    let mut row = [0x20u8; ROW_WIDTH];
    row[0] = ascii_to_screen_code(b'.');
    row[1] = ascii_to_screen_code(b'.');
    row[35] = ascii_to_screen_code(b'D');
    row[36] = ascii_to_screen_code(b'I');
    row[37] = ascii_to_screen_code(b'R');
    row
}

/// Computes the FAT slice parameters for a browser page:
/// `(row0_is_parent, fat_skip, fat_cap)`.
///
/// - In root (`!in_subdir`), every page holds up to `PAGE_ENTRIES` (16) FAT entries.
/// - In a subdirectory, page 0 reserves row 0 for `".."` and holds `PAGE_ENTRIES - 1` (15)
///   FAT entries (`0..15`), while page `p >= 1` has no `".."` row, starts at FAT index
///   `15 + (p - 1) * 16`, and holds up to `PAGE_ENTRIES` (16) FAT entries.
pub const fn dir_page_window(in_subdir: bool, page: usize) -> (bool, usize, usize) {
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
pub fn format_screen_padded<const N: usize>(ascii: &[u8]) -> [u8; N] {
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
    use crate::fat::{FileKind, MAX_NAME_LEN};

    #[test]
    fn status_packet_roundtrip() {
        let pkt = StatusPacket {
            is_ntsc: true,
            phi2_ticks: 163,
            phi2_offset: -4,
            ping_count: 42,
            last_echo: 0xA5,
            fw_version: FW_VERSION_BYTE,
        };
        let bytes = pkt.to_bytes();
        assert_eq!(StatusPacket::from_bytes(bytes), pkt);
    }

    #[test]
    fn workspace_version_constants_are_consistent() {
        assert_eq!(FW_VERSION_BYTE, (FW_VERSION_MAJOR << 4) | FW_VERSION_MINOR);
        let expected_full = env!("CARGO_PKG_VERSION");
        if FW_VERSION_PATCH == 0 && env!("CARGO_PKG_VERSION_PRE").is_empty() {
            assert!(expected_full.starts_with(FW_VERSION_SHORT));
            assert_eq!(
                &expected_full[FW_VERSION_SHORT.len()..],
                ".0"
            );
        } else {
            assert_eq!(FW_VERSION_SHORT, expected_full);
        }
    }

    #[test]
    fn formats_dir_row_into_38_c64_screen_codes() {
        let mut name = [0u8; MAX_NAME_LEN];
        name[..11].copy_from_slice(b"KFF_150.UPD");
        let entry = DirEntry {
            name,
            name_len: 11,
            is_dir: false,
            first_cluster: 4,
            size: 65536,
            kind: FileKind::Upd,
        };
        let row = format_dir_row(&entry);
        assert_eq!(row[0], ascii_to_screen_code(b'K'));
        assert_eq!(row[11], 0x20);
        assert_eq!(row[35], ascii_to_screen_code(b'U'));
        assert_eq!(row[36], ascii_to_screen_code(b'P'));
        assert_eq!(row[37], ascii_to_screen_code(b'D'));
    }

    #[test]
    fn dir_page_window_covers_subdir_entries_with_zero_gaps_and_16_row_cap() {
        // Root directory: 0..16, 16..32, 32..48
        assert_eq!(dir_page_window(false, 0), (false, 0, 16));
        assert_eq!(dir_page_window(false, 1), (false, 16, 16));
        assert_eq!(dir_page_window(false, 2), (false, 32, 16));

        // Subdirectory: page 0 = ".." + 0..15 (16 rows); page 1 = 15..31 (16 rows); page 2 = 31..47
        let mut expected_next = 0usize;
        for page in 0..5 {
            let (has_parent, skip, cap) = dir_page_window(true, page);
            let total_rows = cap + usize::from(has_parent);
            assert_eq!(total_rows, PAGE_ENTRIES);
            assert_eq!(skip, expected_next);
            expected_next += cap;
        }
        assert_eq!(expected_next, 15 + 4 * 16);
    }
}
