//! Minimal 32-bit little-endian ARM ELF parser for raw binary extraction and section sizing.

use kff_core::memory_map::FIRMWARE_SIZE;

const ELF_MAGIC: [u8; 4] = [0x7F, b'E', b'L', b'F'];
const ELFCLASS32: u8 = 1;
const ELFDATA2LSB: u8 = 1;
const EM_ARM: u16 = 40;
const PT_LOAD: u32 = 1;
const SHT_NOBITS: u32 = 8;

#[derive(Debug, Clone)]
pub struct SectionSummary {
    pub name: String,
    pub vma: u32,
    pub size: u32,
    pub is_nobits: bool,
}

#[derive(Debug, Clone)]
pub struct ExtractedFirmware {
    /// Exact 48 KB image padded with 0xFF.
    pub padded_48k: Vec<u8>,
    /// Actual highest populated byte offset (firmware footprint in Flash).
    pub used_bytes: usize,
    pub sections: Vec<SectionSummary>,
}

fn read_u16(buf: &[u8], off: usize) -> Result<u16, String> {
    let slice = buf
        .get(off..off + 2)
        .ok_or_else(|| format!("ELF truncated reading u16 at 0x{off:x}"))?;
    Ok(u16::from_le_bytes([slice[0], slice[1]]))
}

fn read_u32(buf: &[u8], off: usize) -> Result<u32, String> {
    let slice = buf
        .get(off..off + 4)
        .ok_or_else(|| format!("ELF truncated reading u32 at 0x{off:x}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub fn parse_and_extract(elf: &[u8]) -> Result<ExtractedFirmware, String> {
    if elf.len() < 52 {
        return Err("ELF file smaller than 52-byte header".into());
    }
    if elf[0..4] != ELF_MAGIC {
        return Err("Invalid ELF magic".into());
    }
    if elf[4] != ELFCLASS32 || elf[5] != ELFDATA2LSB {
        return Err("Expected 32-bit little-endian ELF".into());
    }
    let machine = read_u16(elf, 18)?;
    if machine != EM_ARM {
        return Err(format!("Expected EM_ARM (40), got {machine}"));
    }

    let phoff = read_u32(elf, 28)? as usize;
    let shoff = read_u32(elf, 32)? as usize;
    let phentsize = read_u16(elf, 42)? as usize;
    let phnum = read_u16(elf, 44)? as usize;
    let shentsize = read_u16(elf, 46)? as usize;
    let shnum = read_u16(elf, 48)? as usize;
    let shstrndx = read_u16(elf, 50)? as usize;

    let mut image = vec![0xFFu8; FIRMWARE_SIZE];
    let mut used_bytes = 0usize;

    for i in 0..phnum {
        let base = i
            .checked_mul(phentsize)
            .and_then(|o| phoff.checked_add(o))
            .ok_or("Program header offset overflow")?;
        let p_type = read_u32(elf, base)?;
        if p_type != PT_LOAD {
            continue;
        }
        let p_offset = read_u32(elf, base + 4)? as usize;
        let p_paddr = read_u32(elf, base + 12)? as usize;
        let p_filesz = read_u32(elf, base + 16)? as usize;
        if p_filesz == 0 {
            continue;
        }

        let end_paddr = p_paddr
            .checked_add(p_filesz)
            .ok_or("Program header physical address overflow")?;
        if end_paddr > FIRMWARE_SIZE {
            return Err(format!(
                "PT_LOAD segment [0x{p_paddr:08x}..0x{end_paddr:08x}] exceeds hard 48 KB firmware ceiling (0x{FIRMWARE_SIZE:x})"
            ));
        }

        let end_offset = p_offset
            .checked_add(p_filesz)
            .ok_or("PT_LOAD file offset overflow")?;
        let src = elf
            .get(p_offset..end_offset)
            .ok_or("PT_LOAD segment exceeds ELF file length")?;
        image[p_paddr..end_paddr].copy_from_slice(src);
        if end_paddr > used_bytes {
            used_bytes = end_paddr;
        }
    }

    let mut sections = Vec::new();
    if shoff != 0 && shnum > 0 && shstrndx < shnum {
        let strtab_hdr = shstrndx
            .checked_mul(shentsize)
            .and_then(|o| shoff.checked_add(o))
            .ok_or("Section string table header offset overflow")?;
        let strtab_off = read_u32(elf, strtab_hdr + 16)? as usize;
        let strtab_size = read_u32(elf, strtab_hdr + 20)? as usize;
        let strtab = strtab_off
            .checked_add(strtab_size)
            .and_then(|end| elf.get(strtab_off..end))
            .unwrap_or(&[]);

        for i in 0..shnum {
            let base = i
                .checked_mul(shentsize)
                .and_then(|o| shoff.checked_add(o))
                .ok_or("Section header offset overflow")?;
            let sh_name = read_u32(elf, base)? as usize;
            let sh_type = read_u32(elf, base + 4)?;
            let sh_addr = read_u32(elf, base + 12)?;
            let sh_size = read_u32(elf, base + 20)?;
            if sh_size == 0 {
                continue;
            }
            let name = if sh_name < strtab.len() {
                let tail = &strtab[sh_name..];
                let nul = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
                String::from_utf8_lossy(&tail[..nul]).into_owned()
            } else {
                String::new()
            };
            if !name.is_empty() {
                sections.push(SectionSummary {
                    name,
                    vma: sh_addr,
                    size: sh_size,
                    is_nobits: sh_type == SHT_NOBITS,
                });
            }
        }
    }

    Ok(ExtractedFirmware {
        padded_48k: image,
        used_bytes,
        sections,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_minimal_arm_elf_and_pads_to_48k() {
        let mut elf = vec![0u8; 256];
        elf[0..4].copy_from_slice(&ELF_MAGIC);
        elf[4] = ELFCLASS32;
        elf[5] = ELFDATA2LSB;
        elf[18..20].copy_from_slice(&EM_ARM.to_le_bytes());
        // phoff = 52, phentsize = 32, phnum = 1
        elf[28..32].copy_from_slice(&52u32.to_le_bytes());
        elf[42..44].copy_from_slice(&32u16.to_le_bytes());
        elf[44..46].copy_from_slice(&1u16.to_le_bytes());

        // PT_LOAD at file offset 128, paddr 0, filesz 16
        elf[52..56].copy_from_slice(&PT_LOAD.to_le_bytes());
        elf[56..60].copy_from_slice(&128u32.to_le_bytes());
        elf[64..68].copy_from_slice(&0u32.to_le_bytes());
        elf[68..72].copy_from_slice(&16u32.to_le_bytes());
        elf[128..144].copy_from_slice(&[0xAA; 16]);

        let extracted = parse_and_extract(&elf).expect("synthetic ELF must parse");
        assert_eq!(extracted.padded_48k.len(), FIRMWARE_SIZE);
        assert_eq!(extracted.used_bytes, 16);
        assert_eq!(&extracted.padded_48k[0..16], &[0xAA; 16]);
        assert_eq!(extracted.padded_48k[16], 0xFF);
        assert_eq!(extracted.padded_48k[FIRMWARE_SIZE - 1], 0xFF);
    }

    #[test]
    fn rejects_firmware_exceeding_48kb() {
        let mut elf = vec![0u8; 256];
        elf[0..4].copy_from_slice(&ELF_MAGIC);
        elf[4] = ELFCLASS32;
        elf[5] = ELFDATA2LSB;
        elf[18..20].copy_from_slice(&EM_ARM.to_le_bytes());
        elf[28..32].copy_from_slice(&52u32.to_le_bytes());
        elf[42..44].copy_from_slice(&32u16.to_le_bytes());
        elf[44..46].copy_from_slice(&1u16.to_le_bytes());

        // PT_LOAD overflows 48 KB by 4 bytes
        elf[52..56].copy_from_slice(&PT_LOAD.to_le_bytes());
        elf[56..60].copy_from_slice(&128u32.to_le_bytes());
        elf[64..68].copy_from_slice(&(FIRMWARE_SIZE as u32 - 4).to_le_bytes());
        elf[68..72].copy_from_slice(&8u32.to_le_bytes());

        let err = parse_and_extract(&elf).unwrap_err();
        assert!(err.contains("48 KB"));
    }

    #[test]
    fn rejects_truncated_or_overflowing_pt_load_file_range() {
        let mut elf = vec![0u8; 256];
        elf[0..4].copy_from_slice(&ELF_MAGIC);
        elf[4] = ELFCLASS32;
        elf[5] = ELFDATA2LSB;
        elf[18..20].copy_from_slice(&EM_ARM.to_le_bytes());
        elf[28..32].copy_from_slice(&52u32.to_le_bytes());
        elf[42..44].copy_from_slice(&32u16.to_le_bytes());
        elf[44..46].copy_from_slice(&1u16.to_le_bytes());

        // PT_LOAD with file offset near u32::MAX
        elf[52..56].copy_from_slice(&PT_LOAD.to_le_bytes());
        elf[56..60].copy_from_slice(&0xFFFF_FFF0u32.to_le_bytes());
        elf[64..68].copy_from_slice(&0u32.to_le_bytes());
        elf[68..72].copy_from_slice(&32u32.to_le_bytes());

        let err = parse_and_extract(&elf).unwrap_err();
        assert!(err.contains("exceeds") || err.contains("overflow"));
    }
}
