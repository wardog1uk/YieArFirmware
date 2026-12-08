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

/// Fixed KFF/YieArFirmware presence ID at `$DE09`.
pub const KFF_ID_VALUE: u8 = 0x2A;

/// Warm-boot RAM signature stored at start of `SRAM2_SCRATCH` across `NVIC_SystemReset()`
/// to force entry into the launcher menu (e.g., when the physical Menu button is pressed).
pub const MENU_RAM_SIGNATURE: [u8; 12] = *b"YieAr:Menu!\0";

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
    pub const MESSAGE: u8 = 0x01;
    pub const WARNING: u8 = 0x02;
    pub const MENU: u8 = 0x08;
    pub const WAIT_RESET: u8 = 0x0C;
    pub const SYNC: u8 = 0x55;
    /// Milestone 1 status packet: `[is_ntsc, ccr1_lo, ccr1_hi, phi2_offset, ping_lo, ping_hi, last_echo, fw_version]`.
    pub const STATUS: u8 = 0x56;
}

/// Replies sent from C64 -> STM32 via `$DE01`.
pub mod reply {
    pub const OK: u8 = 0x80;
    pub const CANCEL: u8 = 0x81;
    pub const RESET: u8 = 0x8C;
    /// Milestone 1 interactive ping request (C64 sends 1 echo byte via `$DE00`).
    pub const PING: u8 = 0x8D;
}

/// Milestone 1 fixed 8-byte status payload transferred STM32 -> C64 via `$DE00`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusPacket {
    pub is_ntsc: bool,
    pub phi2_ticks: u16,
    pub phi2_offset: i8,
    pub ping_count: u16,
    pub last_echo: u8,
    pub fw_version: u8, // High nibble = major, low nibble = minor (e.g. 0x01 = v0.1)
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
            fw_version: 0x01,
        };
        let bytes = pkt.to_bytes();
        assert_eq!(StatusPacket::from_bytes(bytes), pkt);
    }
}
