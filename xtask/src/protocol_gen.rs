//! Generates the C64 Launcher protocol & version header (`launcher/build/kff_protocol.h`)
//! directly from `kff-core::protocol` and `kff-core::upd`.

use std::fmt::Write;
use std::fs;
use std::path::Path;

use kff_core::protocol::{
    cmd, dir_flags, reply, StatusPacket, FW_VERSION_BYTE, FW_VERSION_MAJOR, FW_VERSION_MINOR,
    FW_VERSION_PATCH, FW_VERSION_SHORT, KFF_ID_VALUE, MAX_BANNER_LEN, PAGE_ENTRIES,
    PATH_DISPLAY_WIDTH, ROW_WIDTH, TXT_PAGE_ROWS,
};
use kff_core::upd::FW_NAME_SIZE;

/// Renders the complete C header declaring all Mailbox protocol and version constants.
pub fn render_c_header() -> String {
    let mut out = String::with_capacity(2048);
    writeln!(out, "#ifndef YIEARFIRMWARE_KFF_PROTOCOL_H").unwrap();
    writeln!(out, "#define YIEARFIRMWARE_KFF_PROTOCOL_H").unwrap();
    writeln!(
        out,
        "/* Auto-generated from kff-core::protocol by `cargo xtask gen-protocol`. Do not edit. */"
    )
    .unwrap();
    writeln!(out).unwrap();

    writeln!(out, "/* Firmware version (derived from Cargo.toml) */").unwrap();
    writeln!(out, "#define FW_VERSION_MAJOR    {FW_VERSION_MAJOR}").unwrap();
    writeln!(out, "#define FW_VERSION_MINOR    {FW_VERSION_MINOR}").unwrap();
    writeln!(out, "#define FW_VERSION_PATCH    {FW_VERSION_PATCH}").unwrap();
    writeln!(out, "#define FW_VERSION_STR      \"{FW_VERSION_SHORT}\"").unwrap();
    writeln!(out, "#define FW_VERSION_BYTE     0x{FW_VERSION_BYTE:02X}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "/* Cartridge presence ID ($DE09) */").unwrap();
    writeln!(out, "#define KFF_ID_VALUE        0x{KFF_ID_VALUE:02X}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "/* Commands (STM32 -> C64 via $DE01) */").unwrap();
    for &(name, val) in cmd::ALL {
        let macro_name = format!("CMD_{name}");
        writeln!(out, "#define {macro_name:<19} 0x{val:02X}").unwrap();
    }
    writeln!(out).unwrap();

    writeln!(out, "/* Replies (C64 -> STM32 via $DE01) */").unwrap();
    for &(name, val) in reply::ALL {
        let macro_name = format!("REPLY_{name}");
        writeln!(out, "#define {macro_name:<19} 0x{val:02X}").unwrap();
    }
    writeln!(out).unwrap();

    writeln!(out, "/* Directory page header bitflags (CMD_DIR_PAGE) */").unwrap();
    for &(name, val) in dir_flags::ALL {
        let macro_name = format!("DIR_FLAG_{name}");
        writeln!(out, "#define {macro_name:<19} 0x{val:02X}").unwrap();
    }
    writeln!(out).unwrap();

    writeln!(out, "/* Shared wire & screen layout sizes */").unwrap();
    writeln!(out, "#define PAGE_ENTRIES        {PAGE_ENTRIES}").unwrap();
    writeln!(out, "#define TXT_PAGE_ROWS       {TXT_PAGE_ROWS}").unwrap();
    writeln!(out, "#define ROW_WIDTH           {ROW_WIDTH}").unwrap();
    writeln!(out, "#define PATH_DISPLAY_WIDTH  {PATH_DISPLAY_WIDTH}").unwrap();
    writeln!(out, "#define MAX_BANNER_LEN      {MAX_BANNER_LEN}").unwrap();
    writeln!(out, "#define STATUS_PACKET_SIZE  {}", StatusPacket::SIZE).unwrap();
    writeln!(out, "#define FW_NAME_SIZE        {FW_NAME_SIZE}").unwrap();
    writeln!(out).unwrap();

    writeln!(out, "#endif").unwrap();
    out
}

/// Writes the generated header to `path` only if it does not exist or its contents changed,
/// preserving mtimes for incremental `make` builds. Returns `Ok(true)` if written.
pub fn write_if_changed(path: &Path) -> Result<bool, String> {
    let rendered = render_c_header();
    if let Ok(existing) = fs::read_to_string(path) {
        if existing == rendered {
            return Ok(false);
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;
    }
    fs::write(path, rendered)
        .map_err(|e| format!("Failed writing {}: {e}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn renders_all_protocol_constants_without_duplicates_or_cmd_reply_collisions() {
        let header = render_c_header();

        // Every #define macro name in the emitted header must be unique.
        let mut macro_names = HashSet::new();
        for line in header.lines() {
            if let Some(rest) = line.strip_prefix("#define ") {
                let name = rest.split_whitespace().next().unwrap();
                assert!(
                    macro_names.insert(name.to_string()),
                    "Duplicate macro emitted: {name}"
                );
            }
        }

        // Command values and reply values share `$DE01`, so they must be unique and disjoint.
        let mut cmd_vals = HashSet::new();
        for &(name, val) in cmd::ALL {
            assert!(cmd_vals.insert(val), "Duplicate cmd value 0x{val:02X} ({name})");
            let expected = format!("#define CMD_{name}");
            assert!(header.contains(&expected), "Missing {expected}");
            assert!(
                header.contains(&format!("0x{val:02X}")),
                "Missing value 0x{val:02X} for CMD_{name}"
            );
        }

        let mut reply_vals = HashSet::new();
        for &(name, val) in reply::ALL {
            assert!(
                reply_vals.insert(val),
                "Duplicate reply value 0x{val:02X} ({name})"
            );
            assert!(
                !cmd_vals.contains(&val),
                "Reply REPLY_{name} (0x{val:02X}) collides with a command byte"
            );
            assert!(header.contains(&format!("#define REPLY_{name}")));
        }

        let mut flag_bits = HashSet::new();
        for &(name, val) in dir_flags::ALL {
            assert!(
                val.is_power_of_two(),
                "DIR_FLAG_{name} (0x{val:02X}) must be a single bit"
            );
            assert!(
                flag_bits.insert(val),
                "Duplicate DIR_FLAG bit 0x{val:02X} ({name})"
            );
            assert!(header.contains(&format!("#define DIR_FLAG_{name}")));
        }

        // Version and shared size macros must match kff-core.
        assert!(header.contains(&format!("#define FW_VERSION_STR      \"{FW_VERSION_SHORT}\"")));
        assert!(header.contains(&format!("#define FW_VERSION_BYTE     0x{FW_VERSION_BYTE:02X}")));
        assert!(header.contains(&format!("#define TXT_PAGE_ROWS       {TXT_PAGE_ROWS}")));
        assert!(header.contains(&format!("#define MAX_BANNER_LEN      {MAX_BANNER_LEN}")));
        assert!(header.contains(&format!("#define STATUS_PACKET_SIZE  {}", StatusPacket::SIZE)));
        assert!(header.contains(&format!("#define FW_NAME_SIZE        {FW_NAME_SIZE}")));
    }
}
