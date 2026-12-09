//! PETSCII <-> ASCII conversion matching stock KungFuFlash `firmware/commands.c`
//! (commit `c531db3779295cda2582294aabb6c3ff654b1e48`).

/// Converts a single C64 PETSCII byte (shifted/mixed-case as emitted by `cc65 -t c64`) to ASCII.
#[inline]
pub const fn petscii_to_ascii(c: u8) -> u8 {
    if (c & 0x80) != 0 {
        c & 0x7f
    } else if c >= b'A' && c <= b'Z' {
        c + 0x20
    } else {
        c
    }
}

/// Converts a single ASCII byte to C64 PETSCII (shifted/mixed-case as emitted by `cc65 -t c64`).
#[inline]
pub const fn ascii_to_petscii_shifted(c: u8) -> u8 {
    if c >= b'A' && c <= b'Z' {
        c | 0x80
    } else if c >= b'a' && c <= b'z' {
        c - 0x20
    } else {
        c
    }
}

/// Converts a single ASCII byte to a C64 screen RAM code for the mixed-case charset (`$0E`).
#[inline]
pub const fn ascii_to_screen_code(c: u8) -> u8 {
    if c >= b'a' && c <= b'z' {
        c - b'a' + 1
    } else if c >= b'A' && c <= b'Z' {
        c - b'A' + 0x41
    } else if c >= 0x20 && c <= 0x3F {
        c
    } else if c == b'@' {
        0x00
    } else if c == b'[' {
        0x1B
    } else if c == b']' {
        0x1D
    } else if c == b'_' {
        0x64
    } else {
        0x2E // '.' fallback for unsupported glyphs
    }
}

/// Converts a PETSCII byte slice into a NUL-terminated ASCII buffer of length `N`.
/// Returns the number of non-NUL ASCII bytes written.
pub fn convert_to_ascii<const N: usize>(src: &[u8]) -> ([u8; N], usize) {
    let mut dest = [0u8; N];
    if N == 0 {
        return (dest, 0);
    }
    let max_chars = N - 1;
    let limit = if src.len() < max_chars {
        src.len()
    } else {
        max_chars
    };
    let mut len = 0;
    while len < limit {
        let c = src[len];
        if c == 0 {
            break;
        }
        dest[len] = petscii_to_ascii(c);
        len += 1;
    }
    dest[len] = 0;
    (dest, len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn petscii_roundtrip_matches_stock_kff_marker() {
        let ascii = b"Kung Fu Flash Y0.1 ";
        let mut petscii = [0u8; 20];
        for (i, &b) in ascii.iter().enumerate() {
            petscii[i] = ascii_to_petscii_shifted(b);
        }
        // 'K' -> 0xCB, 'u' -> 0x55 ('U'), ' ' -> 0x20
        assert_eq!(petscii[0], 0xCB);
        assert_eq!(petscii[1], 0x55);
        assert_eq!(petscii[4], 0x20);

        let (decoded, len) = convert_to_ascii::<20>(&petscii);
        assert_eq!(len, 19);
        assert_eq!(&decoded[..len], ascii);
        assert_eq!(decoded[19], 0);
    }
}
