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

/// Directory browser, text viewer & banner layout constants shared between STM32 firmware and C64 Launcher.
pub const PAGE_ENTRIES: usize = 16;
pub const TXT_PAGE_ROWS: usize = 18;
pub const ROW_WIDTH: usize = 38;
pub const PATH_DISPLAY_WIDTH: usize = 32;
pub const MAX_BANNER_LEN: usize = 120;

macro_rules! define_u8_consts {
    (
        $(#[$mod_meta:meta])*
        pub mod $mod_name:ident {
            $(
                $(#[$meta:meta])*
                $name:ident = $val:expr;
            )*
        }
    ) => {
        $(#[$mod_meta])*
        pub mod $mod_name {
            $(
                $(#[$meta])*
                pub const $name: u8 = $val;
            )*

            /// Exhaustive `(name, value)` table used by `xtask` to emit C protocol headers.
            pub const ALL: &[(&str, u8)] = &[
                $(
                    (stringify!($name), $name),
                )*
            ];
        }
    };
}

define_u8_consts! {
    /// Bitflags in the `CMD_DIR_PAGE` header byte.
    pub mod dir_flags {
        HAS_PREV = 1 << 0;
        HAS_NEXT = 1 << 1;
        IN_SUBDIR = 1 << 2;
        IS_NTSC = 1 << 3;
        IS_FAT32 = 1 << 4;
    }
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

define_u8_consts! {
    /// Commands sent from STM32 -> C64 via `$DE01`.
    pub mod cmd {
        NONE = 0x00;
        /// Non-blocking banner message (`[len, screen_codes...]`); C64 replies `REPLY_OK` immediately.
        MESSAGE = 0x01;
        /// Blocking warning dialog (`[len, screen_codes...]`); C64 waits for key then replies `REPLY_OK`.
        WARNING = 0x02;
        /// Flashing progress screen; C64 displays warning, replies `REPLY_OK`, and waits for reset.
        UPD_FLASHING = 0x03;
        /// Directory browser page (`[flags, count, selected, page_no, path[32], rows[count][38]]`).
        DIR_PAGE = 0x0A;
        /// `.upd` confirmation dialog (`[name_len, name_screen_codes[20]]`).
        UPD_CONFIRM = 0x0B;
        /// Text file viewer page (`[flags, row_count, page_lo, page_hi, title[32], rows[row_count][38]]`).
        TXT_PAGE = 0x0C;
        SYNC = 0x55;
        /// Status/diagnostic packet (`[is_ntsc, ccr1_lo, ccr1_hi, phi2_offset, ping_lo, ping_hi, echo, fw_ver]`).
        STATUS = 0x56;
    }
}

define_u8_consts! {
    /// Replies sent from C64 -> STM32 via `$DE01`.
    pub mod reply {
        OK = 0x80;
        CANCEL = 0x81;
        CONFIRM_OK = 0x82;
        DIR_UP = 0x84;
        DIR_PREV = 0x85;
        SELECT = 0x86;
        DIR_NEXT = 0x87;
        RESET = 0x8C;
        PING = 0x8D;
        STATUS = 0x8E;
    }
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

#[cfg(test)]
mod tests {
    use super::*;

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
}
