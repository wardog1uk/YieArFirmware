//! Zero-allocation `no_std` read-only FAT16/FAT32 filesystem with VFAT LFN support.
//!
//! Supported subset (Milestone 2):
//! - 512-byte sectors only
//! - MBR partition table (FAT16/FAT32 types) and superfloppy volumes
//! - Explicit exFAT detection and rejection (`FatError::UnsupportedExFat`)
//! - VFAT Long File Names (LFN) with checksum verification and 8.3 fallback
//! - Bounded paged directory listing (`list_page`) using a single 512-byte sector buffer
//! - Sequential file reads across cluster chains with cycle guards

/// Maximum decoded filename length retained for C64 browser display & extension matching.
pub const MAX_NAME_LEN: usize = 36;

/// Hardware-independent 512-byte sector block device trait.
pub trait BlockDevice {
    fn read_sector(&mut self, lba: u32, buf: &mut [u8; 512]) -> Result<(), FatError>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FatError {
    IoError,
    InvalidBootSector,
    UnsupportedSectorSize,
    UnsupportedFat12,
    UnsupportedExFat,
    CorruptClusterChain,
    UnexpectedEof,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FatType {
    Fat16,
    Fat32,
}

/// Identifies a directory on a mounted FAT volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DirId {
    /// Fixed root directory area on FAT16 volumes.
    Fat16Root,
    /// Cluster-chained directory (all FAT32 directories and FAT16 subdirectories).
    Cluster(u32),
}

/// High-level file classification derived from attributes & extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Directory,
    Upd,
    Prg,
    P00,
    Crt,
    D64,
    T64,
    Txt,
    Other,
}

impl FileKind {
    /// 3-character uppercase ASCII badge for the C64 file browser.
    pub const fn badge(self) -> &'static [u8; 3] {
        match self {
            Self::Directory => b"DIR",
            Self::Upd => b"UPD",
            Self::Prg => b"PRG",
            Self::P00 => b"P00",
            Self::Crt => b"CRT",
            Self::D64 => b"D64",
            Self::T64 => b"T64",
            Self::Txt => b"TXT",
            Self::Other => b"   ",
        }
    }
}

/// A decoded directory entry with bounded ASCII filename.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirEntry {
    pub name: [u8; MAX_NAME_LEN],
    pub name_len: u8,
    pub is_dir: bool,
    pub first_cluster: u32,
    pub size: u32,
    pub kind: FileKind,
}

impl DirEntry {
    pub const fn empty() -> Self {
        Self {
            name: [0; MAX_NAME_LEN],
            name_len: 0,
            is_dir: false,
            first_cluster: 0,
            size: 0,
            kind: FileKind::Other,
        }
    }

    pub fn name_bytes(&self) -> &[u8] {
        &self.name[..self.name_len as usize]
    }
}

/// Mounted read-only FAT16/FAT32 volume geometry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FatVolume {
    pub fat_type: FatType,
    pub partition_lba: u32,
    pub sectors_per_cluster: u8,
    pub fat_start_lba: u32,
    pub root_dir_lba: u32,
    pub root_dir_sectors: u32,
    pub data_start_lba: u32,
    pub root_cluster: u32,
    pub total_clusters: u32,
}

fn read_u16_le(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn read_u32_le(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn is_exfat_vbr(sec: &[u8; 512]) -> bool {
    &sec[3..11] == b"EXFAT   "
}

fn has_vbr_jump_opcode(sec: &[u8; 512]) -> bool {
    matches!(sec[0], 0xEB | 0xE9 | 0xE8)
}

fn lfn_checksum(short_name: &[u8]) -> u8 {
    let mut sum = 0u8;
    for &b in &short_name[..11] {
        sum = sum.rotate_right(1).wrapping_add(b);
    }
    sum
}

fn classify_extension(name: &[u8], is_dir: bool) -> FileKind {
    if is_dir {
        return FileKind::Directory;
    }
    let dot = match name.iter().rposition(|&b| b == b'.') {
        Some(pos) => pos,
        None => return FileKind::Other,
    };
    let ext = &name[dot + 1..];
    if ext.len() != 3 {
        return FileKind::Other;
    }
    let e = [
        ext[0].to_ascii_uppercase(),
        ext[1].to_ascii_uppercase(),
        ext[2].to_ascii_uppercase(),
    ];
    match &e {
        b"UPD" => FileKind::Upd,
        b"PRG" => FileKind::Prg,
        b"P00" => FileKind::P00,
        b"CRT" => FileKind::Crt,
        b"D64" | b"D71" | b"D81" => FileKind::D64,
        b"T64" => FileKind::T64,
        b"TXT" => FileKind::Txt,
        _ => FileKind::Other,
    }
}

fn decode_short_name(raw: &[u8], out: &mut [u8; MAX_NAME_LEN]) -> u8 {
    let mut len = 0usize;
    let mut base_end = 8usize;
    while base_end > 0 && raw[base_end - 1] == b' ' {
        base_end -= 1;
    }
    for &b in &raw[..base_end] {
        let ch = if b == 0x05 { 0xE5 } else { b };
        if len < MAX_NAME_LEN {
            out[len] = sanitize_ascii(ch);
            len += 1;
        }
    }

    let mut ext_end = 3usize;
    while ext_end > 0 && raw[8 + ext_end - 1] == b' ' {
        ext_end -= 1;
    }
    if ext_end > 0 && len < MAX_NAME_LEN {
        out[len] = b'.';
        len += 1;
        for &b in &raw[8..8 + ext_end] {
            if len < MAX_NAME_LEN {
                out[len] = sanitize_ascii(b);
                len += 1;
            }
        }
    }
    len as u8
}

#[inline]
fn sanitize_ascii(b: u8) -> u8 {
    if (0x20..=0x7E).contains(&b) {
        b
    } else {
        b'_'
    }
}

/// Accumulates VFAT LFN entries (`0x0F`) immediately preceding an 8.3 entry.
struct LfnAssembler {
    buf: [u8; MAX_NAME_LEN],
    valid: bool,
    expected_seq: u8,
    checksum: u8,
}

impl LfnAssembler {
    const fn new() -> Self {
        Self {
            buf: [0; MAX_NAME_LEN],
            valid: false,
            expected_seq: 0,
            checksum: 0,
        }
    }

    fn reset(&mut self) {
        self.valid = false;
        self.expected_seq = 0;
        self.checksum = 0;
    }

    fn push_entry(&mut self, entry: &[u8]) {
        let ord = entry[0];
        let is_last = (ord & 0x40) != 0;
        let seq = ord & 0x1F;
        if seq == 0 || seq > 20 {
            self.reset();
            return;
        }
        let csum = entry[13];
        if is_last {
            self.buf = [0; MAX_NAME_LEN];
            self.valid = true;
            self.checksum = csum;
            self.expected_seq = seq;
        } else if !self.valid || seq != self.expected_seq || csum != self.checksum {
            self.reset();
            return;
        }

        const LFN_CHAR_OFFSETS: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
        let base_char = ((seq - 1) as usize) * 13;
        for (i, &off) in LFN_CHAR_OFFSETS.iter().enumerate() {
            let ch_idx = base_char + i;
            if ch_idx >= MAX_NAME_LEN {
                break;
            }
            let code = read_u16_le(entry, off);
            if code == 0x0000 || code == 0xFFFF {
                self.buf[ch_idx] = 0;
                break;
            }
            let ascii = if code < 0x80 {
                sanitize_ascii(code as u8)
            } else {
                b'_'
            };
            self.buf[ch_idx] = ascii;
        }

        self.expected_seq = seq - 1;
    }

    fn take_if_matches(&mut self, short_name: &[u8], out: &mut [u8; MAX_NAME_LEN]) -> Option<u8> {
        let matched = self.valid && self.expected_seq == 0 && self.checksum == lfn_checksum(short_name);
        if matched {
            let mut len = 0usize;
            while len < MAX_NAME_LEN && self.buf[len] != 0 {
                out[len] = self.buf[len];
                len += 1;
            }
            self.reset();
            if len > 0 {
                return Some(len as u8);
            }
        } else {
            self.reset();
        }
        None
    }
}

impl FatVolume {
    /// Mounts a FAT16 or FAT32 volume from sector 0 (superfloppy, MBR, or GPT).
    ///
    /// Order matches ChaN FatFs (`find_volume`):
    /// 1. Check if sector 0 itself is a valid FAT16/FAT32 (or exFAT) VBR (superfloppy).
    /// 2. If sector 0 is a GPT protective MBR (`ptype == 0xEE`), scan GPT partition entries.
    /// 3. Scan all 4 MBR primary partition slots (`lba_start > 0`) regardless of type byte.
    pub fn mount<D: BlockDevice>(dev: &mut D) -> Result<Self, FatError> {
        let mut sec0 = [0u8; 512];
        dev.read_sector(0, &mut sec0)?;

        if is_exfat_vbr(&sec0) {
            return Err(FatError::UnsupportedExFat);
        }

        // 1. Try superfloppy VBR first when sector 0 begins with an x86 jump/call opcode
        //    (matching FatFs `check_fs`, avoiding false MBR matches on superfloppy boot code).
        if has_vbr_jump_opcode(&sec0) {
            match Self::parse_vbr(&sec0, 0) {
                Ok(vol) => return Ok(vol),
                Err(FatError::UnsupportedExFat) => return Err(FatError::UnsupportedExFat),
                Err(_) => {}
            }
        }

        if sec0[510] != 0x55 || sec0[511] != 0xAA {
            return Err(FatError::InvalidBootSector);
        }

        // 2. Check for GPT protective MBR (first partition type 0xEE).
        if sec0[446 + 4] == 0xEE {
            if let Some(res) = Self::try_mount_gpt(dev) {
                return res;
            }
        }

        // 3. Scan all 4 MBR primary partition entries with non-zero LBA start.
        let mut saw_exfat = false;
        let mut saw_fat12 = false;
        for p in 0..4 {
            let off = 446 + p * 16;
            let lba_start = read_u32_le(&sec0, off + 8);
            if lba_start == 0 {
                continue;
            }
            let mut vbr = [0u8; 512];
            if dev.read_sector(lba_start, &mut vbr).is_err() {
                continue;
            }
            match Self::parse_vbr(&vbr, lba_start) {
                Ok(vol) => return Ok(vol),
                Err(FatError::UnsupportedExFat) => saw_exfat = true,
                Err(FatError::UnsupportedFat12) => saw_fat12 = true,
                Err(_) => {}
            }
        }

        if saw_exfat {
            return Err(FatError::UnsupportedExFat);
        }
        if saw_fat12 {
            return Err(FatError::UnsupportedFat12);
        }

        // Final fallback: attempt superfloppy parse even if jump opcode was omitted.
        Self::parse_vbr(&sec0, 0)
    }

    fn try_mount_gpt<D: BlockDevice>(dev: &mut D) -> Option<Result<Self, FatError>> {
        let mut hdr = [0u8; 512];
        if dev.read_sector(1, &mut hdr).is_err() || &hdr[0..8] != b"EFI PART" {
            return None;
        }
        let pt_lba = u64::from_le_bytes([
            hdr[72], hdr[73], hdr[74], hdr[75], hdr[76], hdr[77], hdr[78], hdr[79],
        ]);
        let num_entries = read_u32_le(&hdr, 80).min(128);
        let entry_size = read_u32_le(&hdr, 84) as usize;
        if pt_lba > u32::MAX as u64 || entry_size < 128 || entry_size > 512 || (512 % entry_size) != 0 {
            return None;
        }

        let per_sec = 512 / entry_size;
        let mut pt_sec = [0u8; 512];
        let mut saw_exfat = false;
        for idx in 0..num_entries as usize {
            let sec_off = idx / per_sec;
            let in_sec = (idx % per_sec) * entry_size;
            if idx % per_sec == 0 && dev.read_sector(pt_lba as u32 + sec_off as u32, &mut pt_sec).is_err() {
                break;
            }
            let entry = &pt_sec[in_sec..in_sec + entry_size];
            // Skip unused entries (all-zero partition type GUID)
            if entry[0..16].iter().all(|&b| b == 0) {
                continue;
            }
            let first_lba = u64::from_le_bytes([
                entry[32], entry[33], entry[34], entry[35], entry[36], entry[37], entry[38],
                entry[39],
            ]);
            if first_lba == 0 || first_lba > u32::MAX as u64 {
                continue;
            }
            let mut vbr = [0u8; 512];
            if dev.read_sector(first_lba as u32, &mut vbr).is_err() {
                continue;
            }
            match Self::parse_vbr(&vbr, first_lba as u32) {
                Ok(vol) => return Some(Ok(vol)),
                Err(FatError::UnsupportedExFat) => saw_exfat = true,
                Err(_) => {}
            }
        }
        if saw_exfat {
            Some(Err(FatError::UnsupportedExFat))
        } else {
            None
        }
    }

    fn parse_vbr(vbr: &[u8; 512], partition_lba: u32) -> Result<Self, FatError> {
        if vbr[510] != 0x55 || vbr[511] != 0xAA {
            return Err(FatError::InvalidBootSector);
        }
        if is_exfat_vbr(vbr) {
            return Err(FatError::UnsupportedExFat);
        }

        let bytes_per_sector = read_u16_le(vbr, 11);
        if bytes_per_sector != 512 {
            return Err(FatError::UnsupportedSectorSize);
        }

        let sectors_per_cluster = vbr[13];
        if sectors_per_cluster == 0 || !sectors_per_cluster.is_power_of_two() {
            return Err(FatError::InvalidBootSector);
        }

        let reserved_sectors = read_u16_le(vbr, 14) as u32;
        let num_fats = vbr[16] as u32;
        let root_entry_count = read_u16_le(vbr, 17) as u32;
        let total_sectors_16 = read_u16_le(vbr, 19) as u32;
        let fat_size_16 = read_u16_le(vbr, 22) as u32;
        let total_sectors_32 = read_u32_le(vbr, 32);
        let fat_size_32 = read_u32_le(vbr, 36);

        if reserved_sectors == 0 || num_fats == 0 {
            return Err(FatError::InvalidBootSector);
        }

        let fat_size = if fat_size_16 != 0 { fat_size_16 } else { fat_size_32 };
        let total_sectors = if total_sectors_16 != 0 {
            total_sectors_16
        } else {
            total_sectors_32
        };
        if fat_size == 0 || total_sectors == 0 {
            return Err(FatError::InvalidBootSector);
        }

        let root_dir_sectors = (root_entry_count * 32).div_ceil(512);
        let first_data_rel = reserved_sectors + num_fats * fat_size + root_dir_sectors;
        if total_sectors <= first_data_rel {
            return Err(FatError::InvalidBootSector);
        }

        let data_sectors = total_sectors - first_data_rel;
        let total_clusters = data_sectors / sectors_per_cluster as u32;

        let fat_type = if total_clusters < 4085 {
            return Err(FatError::UnsupportedFat12);
        } else if total_clusters < 65525 {
            FatType::Fat16
        } else {
            FatType::Fat32
        };

        let fat_start_lba = partition_lba + reserved_sectors;
        let root_dir_lba = fat_start_lba + num_fats * fat_size;
        let data_start_lba = partition_lba + first_data_rel;
        let root_cluster = if fat_type == FatType::Fat32 {
            let rc = read_u32_le(vbr, 44) & 0x0FFF_FFFF;
            if rc < 2 {
                return Err(FatError::InvalidBootSector);
            }
            rc
        } else {
            0
        };

        Ok(Self {
            fat_type,
            partition_lba,
            sectors_per_cluster,
            fat_start_lba,
            root_dir_lba,
            root_dir_sectors,
            data_start_lba,
            root_cluster,
            total_clusters,
        })
    }

    /// Returns the root directory identifier for this volume.
    pub const fn root_dir(&self) -> DirId {
        match self.fat_type {
            FatType::Fat16 => DirId::Fat16Root,
            FatType::Fat32 => DirId::Cluster(self.root_cluster),
        }
    }

    /// Converts a valid data cluster number (`2..total_clusters + 2`) to its starting LBA,
    /// returning `Err(FatError::CorruptClusterChain)` if out of bounds or on arithmetic overflow.
    #[inline]
    pub const fn checked_cluster_to_lba(&self, cluster: u32) -> Result<u32, FatError> {
        let Some(max_cluster_excl) = self.total_clusters.checked_add(2) else {
            return Err(FatError::CorruptClusterChain);
        };
        if cluster < 2 || cluster >= max_cluster_excl {
            return Err(FatError::CorruptClusterChain);
        }
        let Some(rel) = (cluster - 2).checked_mul(self.sectors_per_cluster as u32) else {
            return Err(FatError::CorruptClusterChain);
        };
        match self.data_start_lba.checked_add(rel) {
            Some(lba) => Ok(lba),
            None => Err(FatError::CorruptClusterChain),
        }
    }

    /// Looks up the next cluster in the FAT chain, returning `Ok(None)` at EOF.
    pub fn next_cluster<D: BlockDevice>(
        &self,
        dev: &mut D,
        cluster: u32,
    ) -> Result<Option<u32>, FatError> {
        if cluster < 2 || cluster >= self.total_clusters + 2 {
            return Err(FatError::CorruptClusterChain);
        }

        let mut sec = [0u8; 512];
        match self.fat_type {
            FatType::Fat16 => {
                let fat_offset = cluster * 2;
                let lba = self.fat_start_lba + (fat_offset / 512);
                let idx = (fat_offset % 512) as usize;
                dev.read_sector(lba, &mut sec)?;
                let val = read_u16_le(&sec, idx) as u32;
                if val >= 0xFFF8 {
                    Ok(None)
                } else if val == 0xFFF7 || val < 2 || val >= self.total_clusters + 2 {
                    Err(FatError::CorruptClusterChain)
                } else {
                    Ok(Some(val))
                }
            }
            FatType::Fat32 => {
                let fat_offset = cluster * 4;
                let lba = self.fat_start_lba + (fat_offset / 512);
                let idx = (fat_offset % 512) as usize;
                dev.read_sector(lba, &mut sec)?;
                let val = read_u32_le(&sec, idx) & 0x0FFF_FFFF;
                if val >= 0x0FFF_FFF8 {
                    Ok(None)
                } else if val == 0x0FFF_FFF7 || val < 2 || val >= self.total_clusters + 2 {
                    Err(FatError::CorruptClusterChain)
                } else {
                    Ok(Some(val))
                }
            }
        }
    }

    /// Streams a bounded page of directory entries starting after `skip` visible entries.
    ///
    /// Returns `(filled_count, has_more)` using constant stack memory (one 512-byte sector).
    pub fn list_page<D: BlockDevice>(
        &self,
        dev: &mut D,
        dir: DirId,
        skip: usize,
        out: &mut [DirEntry],
    ) -> Result<(usize, bool), FatError> {
        let mut sec = [0u8; 512];
        let mut lfn = LfnAssembler::new();
        let mut seen = 0usize;
        let mut filled = 0usize;
        let mut has_more = false;

        let mut process_sector = |sec: &[u8; 512]| -> bool {
            for slot in 0..16 {
                let e = &sec[slot * 32..(slot + 1) * 32];
                let first = e[0];
                if first == 0x00 {
                    return true; // End of directory
                }
                if first == 0xE5 {
                    lfn.reset();
                    continue;
                }
                let attr = e[11];
                if attr == 0x0F {
                    lfn.push_entry(e);
                    continue;
                }
                // Skip volume label or hidden dot entries ("." and "..")
                if (attr & 0x08) != 0 || first == b'.' {
                    lfn.reset();
                    continue;
                }

                let mut name = [0u8; MAX_NAME_LEN];
                let name_len = match lfn.take_if_matches(&e[0..11], &mut name) {
                    Some(len) => len,
                    None => decode_short_name(&e[0..11], &mut name),
                };

                if seen < skip {
                    seen += 1;
                    continue;
                }
                if filled < out.len() {
                    let is_dir = (attr & 0x10) != 0;
                    let clus_hi = if self.fat_type == FatType::Fat32 {
                        (read_u16_le(e, 20) as u32) << 16
                    } else {
                        0
                    };
                    let clus_lo = read_u16_le(e, 26) as u32;
                    let first_cluster = (clus_hi | clus_lo) & 0x0FFF_FFFF;
                    let size = read_u32_le(e, 28);
                    let kind = classify_extension(&name[..name_len as usize], is_dir);
                    out[filled] = DirEntry {
                        name,
                        name_len,
                        is_dir,
                        first_cluster,
                        size,
                        kind,
                    };
                    filled += 1;
                    seen += 1;
                } else {
                    has_more = true;
                    return true;
                }
            }
            false
        };

        match dir {
            DirId::Fat16Root => {
                for s in 0..self.root_dir_sectors {
                    dev.read_sector(self.root_dir_lba + s, &mut sec)?;
                    if process_sector(&sec) {
                        break;
                    }
                }
            }
            DirId::Cluster(start_cluster) => {
                let mut cur = Some(start_cluster);
                let mut guard = 0u32;
                while let Some(clus) = cur {
                    if guard >= 4096 {
                        return Err(FatError::CorruptClusterChain);
                    }
                    guard += 1;
                    let base_lba = self.checked_cluster_to_lba(clus)?;
                    for s in 0..self.sectors_per_cluster as u32 {
                        dev.read_sector(base_lba + s, &mut sec)?;
                        if process_sector(&sec) {
                            return Ok((filled, has_more));
                        }
                    }
                    cur = self.next_cluster(dev, clus)?;
                }
            }
        }

        Ok((filled, has_more))
    }

    /// Reads up to `min(entry.size, out.len())` bytes sequentially from a file.
    pub fn read_file<D: BlockDevice>(
        &self,
        dev: &mut D,
        entry: &DirEntry,
        out: &mut [u8],
    ) -> Result<usize, FatError> {
        let target_len = (entry.size as usize).min(out.len());
        if target_len == 0 {
            return Ok(0);
        }

        let mut sec = [0u8; 512];
        let mut written = 0usize;
        let mut cur = Some(entry.first_cluster);
        let max_clusters = (target_len / (self.sectors_per_cluster as usize * 512)) + 2;
        let mut visited = 0usize;

        while written < target_len {
            let clus = cur.ok_or(FatError::UnexpectedEof)?;
            if visited >= max_clusters {
                return Err(FatError::CorruptClusterChain);
            }
            visited += 1;

            let base_lba = self.checked_cluster_to_lba(clus)?;
            for s in 0..self.sectors_per_cluster as u32 {
                if written >= target_len {
                    break;
                }
                dev.read_sector(base_lba + s, &mut sec)?;
                let chunk = (target_len - written).min(512);
                out[written..written + chunk].copy_from_slice(&sec[..chunk]);
                written += chunk;
            }

            if written < target_len {
                let next = self.next_cluster(dev, clus)?;
                if next == Some(clus) || next == Some(entry.first_cluster) {
                    return Err(FatError::CorruptClusterChain);
                }
                cur = next;
            }
        }

        Ok(written)
    }

    /// Reads an exact file payload into a raw byte buffer (e.g., `DAT_BUFFER` via `SharedPool`).
    ///
    /// # Safety
    /// `out_ptr` must be valid for writes of at least `max_len` bytes.
    pub unsafe fn read_file_into_ptr<D: BlockDevice>(
        &self,
        dev: &mut D,
        entry: &DirEntry,
        out_ptr: *mut u8,
        max_len: usize,
    ) -> Result<usize, FatError> {
        let target_len = (entry.size as usize).min(max_len);
        if target_len == 0 {
            return Ok(0);
        }

        let mut sec = [0u8; 512];
        let mut written = 0usize;
        let mut cur = Some(entry.first_cluster);
        let max_clusters = (target_len / (self.sectors_per_cluster as usize * 512)) + 2;
        let mut visited = 0usize;

        while written < target_len {
            let clus = cur.ok_or(FatError::UnexpectedEof)?;
            if visited >= max_clusters {
                return Err(FatError::CorruptClusterChain);
            }
            visited += 1;

            let base_lba = self.checked_cluster_to_lba(clus)?;
            for s in 0..self.sectors_per_cluster as u32 {
                if written >= target_len {
                    break;
                }
                dev.read_sector(base_lba + s, &mut sec)?;
                let chunk = (target_len - written).min(512);
                for (i, &b) in sec[..chunk].iter().enumerate() {
                    core::ptr::write_volatile(out_ptr.add(written + i), b);
                }
                written += chunk;
            }

            if written < target_len {
                let next = self.next_cluster(dev, clus)?;
                if next == Some(clus) || next == Some(entry.first_cluster) {
                    return Err(FatError::CorruptClusterChain);
                }
                cur = next;
            }
        }

        Ok(written)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::vec;
    use std::vec::Vec;

    struct MemDisk {
        sectors: Vec<[u8; 512]>,
    }

    impl MemDisk {
        fn new(num_sectors: usize) -> Self {
            Self {
                sectors: vec![[0u8; 512]; num_sectors],
            }
        }
    }

    impl BlockDevice for MemDisk {
        fn read_sector(&mut self, lba: u32, buf: &mut [u8; 512]) -> Result<(), FatError> {
            let idx = lba as usize;
            if idx >= self.sectors.len() {
                return Err(FatError::IoError);
            }
            *buf = self.sectors[idx];
            Ok(())
        }
    }

    fn write_lfn_entry(slot: &mut [u8], ord: u8, chars: &[u16; 13], checksum: u8) {
        slot.fill(0);
        slot[0] = ord;
        slot[11] = 0x0F;
        slot[13] = checksum;
        const OFFSETS: [usize; 13] = [1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30];
        for (i, &off) in OFFSETS.iter().enumerate() {
            let [lo, hi] = chars[i].to_le_bytes();
            slot[off] = lo;
            slot[off + 1] = hi;
        }
    }

    fn write_sfn_entry(slot: &mut [u8], short_name: &[u8; 11], attr: u8, cluster: u32, size: u32) {
        slot.fill(0);
        slot[0..11].copy_from_slice(short_name);
        slot[11] = attr;
        slot[20..22].copy_from_slice(&((cluster >> 16) as u16).to_le_bytes());
        slot[26..28].copy_from_slice(&(cluster as u16).to_le_bytes());
        slot[28..32].copy_from_slice(&size.to_le_bytes());
    }

    /// Constructs a synthetic MBR + FAT32 disk with LFN entries, a subdirectory, and a multi-cluster file.
    fn build_synthetic_fat32_disk() -> MemDisk {
        // Partition starts at LBA 1. Claim 70,000 total sectors in BPB (FAT32 requires >= 65525 clusters),
        // while backing only the first 256 sectors physically in RAM.
        let mut disk = MemDisk::new(256);

        // Sector 0: MBR with FAT32 LBA partition (0x0C) at LBA 1
        disk.sectors[0][446 + 4] = 0x0C;
        disk.sectors[0][446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
        disk.sectors[0][446 + 12..446 + 16].copy_from_slice(&70_000u32.to_le_bytes());
        disk.sectors[0][510] = 0x55;
        disk.sectors[0][511] = 0xAA;

        // Sector 1: FAT32 VBR (1 sector/cluster, 1 reserved sector, 1 FAT of 8 sectors, root cluster = 2)
        let vbr = &mut disk.sectors[1];
        vbr[11..13].copy_from_slice(&512u16.to_le_bytes());
        vbr[13] = 1; // 1 sector per cluster
        vbr[14..16].copy_from_slice(&1u16.to_le_bytes()); // reserved = 1 -> FAT at LBA 2
        vbr[16] = 1; // 1 FAT -> data starts at LBA 10 (cluster 2)
        vbr[32..36].copy_from_slice(&70_000u32.to_le_bytes());
        vbr[36..40].copy_from_slice(&8u32.to_le_bytes()); // fat_size_32 = 8
        vbr[44..48].copy_from_slice(&2u32.to_le_bytes()); // root_cluster = 2
        vbr[510] = 0x55;
        vbr[511] = 0xAA;

        // FAT at LBA 2:
        // cluster 2 (root dir) -> EOF
        // cluster 3 (GAMES dir) -> EOF
        // cluster 4 -> 5 -> 6 -> EOF (1200-byte UPD file)
        let fat = &mut disk.sectors[2];
        fat[8..12].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
        fat[12..16].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());
        fat[16..20].copy_from_slice(&5u32.to_le_bytes());
        fat[20..24].copy_from_slice(&6u32.to_le_bytes());
        fat[24..28].copy_from_slice(&0x0FFF_FFFFu32.to_le_bytes());

        // Root directory at cluster 2 (LBA 10):
        // Slot 0: "GAMES      " directory (cluster 3)
        // Slot 1..2: LFN "YieArFlash_v0.1.upd" (2 LFN entries)
        // Slot 3: SFN "YIEARF~1UPD" (cluster 4, size 1200)
        let root = &mut disk.sectors[10];
        write_sfn_entry(&mut root[0..32], b"GAMES      ", 0x10, 3, 0);

        let sfn = b"YIEARF~1UPD";
        let csum = lfn_checksum(sfn);
        let lfn2: [u16; 13] = [
            b'0' as u16, b'.' as u16, b'1' as u16, b'.' as u16, b'u' as u16, b'p' as u16,
            b'd' as u16, 0, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF,
        ];
        let lfn1: [u16; 13] = [
            b'Y' as u16, b'i' as u16, b'e' as u16, b'A' as u16, b'r' as u16, b'F' as u16,
            b'l' as u16, b'a' as u16, b's' as u16, b'h' as u16, b'_' as u16, b'v' as u16,
            b'0' as u16,
        ];
        // Wait: "YieArFlash_v" is 12 chars, let's make exact 13 chars + 6 chars = "YieArFlash_v0.1.upd"
        let mut lfn1_exact = lfn1;
        lfn1_exact[12] = b'0' as u16;
        let lfn2_exact: [u16; 13] = [
            b'.' as u16, b'1' as u16, b'.' as u16, b'u' as u16, b'p' as u16, b'd' as u16,
            0, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF,
        ];
        let _ = lfn2;
        write_lfn_entry(&mut root[32..64], 0x42, &lfn2_exact, csum);
        write_lfn_entry(&mut root[64..96], 0x01, &lfn1_exact, csum);
        write_sfn_entry(&mut root[96..128], sfn, 0x20, 4, 1200);

        // Subdirectory GAMES at cluster 3 (LBA 11): contains "TEST.PRG"
        let sub = &mut disk.sectors[11];
        write_sfn_entry(&mut sub[0..32], b".          ", 0x10, 3, 0);
        write_sfn_entry(&mut sub[32..64], b"..         ", 0x10, 0, 0);
        write_sfn_entry(&mut sub[64..96], b"TEST    PRG", 0x20, 4, 16);

        // Multi-cluster payload across clusters 4, 5, 6 (LBAs 12, 13, 14)
        disk.sectors[12].fill(0xAA);
        disk.sectors[13].fill(0xBB);
        disk.sectors[14].fill(0xCC);
        disk
    }

    #[test]
    fn mounts_fat32_mbr_lists_lfn_and_reads_multicluster_file() {
        let mut disk = build_synthetic_fat32_disk();
        let vol = FatVolume::mount(&mut disk).expect("FAT32 MBR must mount");
        assert_eq!(vol.fat_type, FatType::Fat32);

        // Page size 1 tests pagination + has_more
        let mut page = [DirEntry::empty(); 1];
        let (n, more) = vol.list_page(&mut disk, vol.root_dir(), 0, &mut page).unwrap();
        assert_eq!(n, 1);
        assert!(more);
        assert_eq!(page[0].name_bytes(), b"GAMES");
        assert_eq!(page[0].kind, FileKind::Directory);

        let (n2, more2) = vol.list_page(&mut disk, vol.root_dir(), 1, &mut page).unwrap();
        assert_eq!(n2, 1);
        assert!(!more2);
        assert_eq!(page[0].name_bytes(), b"YieArFlash_v0.1.upd");
        assert_eq!(page[0].kind, FileKind::Upd);
        assert_eq!(page[0].size, 1200);

        let mut payload = [0u8; 1200];
        let read = vol.read_file(&mut disk, &page[0], &mut payload).unwrap();
        assert_eq!(read, 1200);
        assert!(payload[0..512].iter().all(|&b| b == 0xAA));
        assert!(payload[512..1024].iter().all(|&b| b == 0xBB));
        assert!(payload[1024..1200].iter().all(|&b| b == 0xCC));

        // Traverse subdirectory GAMES
        let (sub_n, _) = vol
            .list_page(&mut disk, DirId::Cluster(3), 0, &mut page)
            .unwrap();
        assert_eq!(sub_n, 1);
        assert_eq!(page[0].name_bytes(), b"TEST.PRG");
        assert_eq!(page[0].kind, FileKind::Prg);
    }

    #[test]
    fn mounts_fat16_superfloppy_volume() {
        let mut disk = MemDisk::new(64);
        let vbr = &mut disk.sectors[0];
        vbr[11..13].copy_from_slice(&512u16.to_le_bytes());
        vbr[13] = 1;
        vbr[14..16].copy_from_slice(&1u16.to_le_bytes()); // reserved = 1
        vbr[16] = 1; // 1 FAT
        vbr[17..19].copy_from_slice(&16u16.to_le_bytes()); // 16 root entries -> 1 sector
        vbr[19..21].copy_from_slice(&5000u16.to_le_bytes()); // ~4970 clusters -> FAT16
        vbr[22..24].copy_from_slice(&20u16.to_le_bytes()); // fat_size_16 = 20
        vbr[510] = 0x55;
        vbr[511] = 0xAA;

        // Root dir is at LBA 1 + 20 = 21; data starts at LBA 22
        write_sfn_entry(&mut disk.sectors[21][0..32], b"HELLO   TXT", 0x20, 2, 5);
        // FAT16 entry for cluster 2 -> 0xFFFF
        disk.sectors[1][4..6].copy_from_slice(&0xFFFFu16.to_le_bytes());
        disk.sectors[22][0..5].copy_from_slice(b"C64!!");

        let vol = FatVolume::mount(&mut disk).expect("FAT16 superfloppy must mount");
        assert_eq!(vol.fat_type, FatType::Fat16);
        assert_eq!(vol.root_dir(), DirId::Fat16Root);

        let mut page = [DirEntry::empty(); 4];
        let (n, more) = vol.list_page(&mut disk, vol.root_dir(), 0, &mut page).unwrap();
        assert_eq!(n, 1);
        assert!(!more);
        assert_eq!(page[0].name_bytes(), b"HELLO.TXT");
        assert_eq!(page[0].kind, FileKind::Txt);

        let mut out = [0u8; 5];
        assert_eq!(vol.read_file(&mut disk, &page[0], &mut out).unwrap(), 5);
        assert_eq!(&out, b"C64!!");
    }

    #[test]
    fn explicitly_rejects_exfat_superfloppy_and_mbr() {
        let mut superfloppy = MemDisk::new(4);
        superfloppy.sectors[0][3..11].copy_from_slice(b"EXFAT   ");
        superfloppy.sectors[0][510] = 0x55;
        superfloppy.sectors[0][511] = 0xAA;
        assert_eq!(
            FatVolume::mount(&mut superfloppy),
            Err(FatError::UnsupportedExFat)
        );

        let mut mbr_exfat = MemDisk::new(8);
        mbr_exfat.sectors[0][446 + 4] = 0x07;
        mbr_exfat.sectors[0][446 + 8..446 + 12].copy_from_slice(&2u32.to_le_bytes());
        mbr_exfat.sectors[0][446 + 12..446 + 16].copy_from_slice(&1000u32.to_le_bytes());
        mbr_exfat.sectors[0][510] = 0x55;
        mbr_exfat.sectors[0][511] = 0xAA;
        mbr_exfat.sectors[2][3..11].copy_from_slice(b"EXFAT   ");
        mbr_exfat.sectors[2][510] = 0x55;
        mbr_exfat.sectors[2][511] = 0xAA;
        assert_eq!(
            FatVolume::mount(&mut mbr_exfat),
            Err(FatError::UnsupportedExFat)
        );
    }

    #[test]
    fn rejects_cyclic_fat_cluster_chain() {
        let mut disk = build_synthetic_fat32_disk();
        // Corrupt cluster 4 -> 5 -> 4 cycle
        disk.sectors[2][20..24].copy_from_slice(&4u32.to_le_bytes());

        let vol = FatVolume::mount(&mut disk).unwrap();
        let mut page = [DirEntry::empty(); 2];
        vol.list_page(&mut disk, vol.root_dir(), 0, &mut page).unwrap();

        let mut out = [0u8; 1200];
        assert_eq!(
            vol.read_file(&mut disk, &page[1], &mut out),
            Err(FatError::CorruptClusterChain)
        );
    }

    #[test]
    fn rejects_out_of_range_initial_cluster_in_read_and_list() {
        let mut disk = build_synthetic_fat32_disk();
        let vol = FatVolume::mount(&mut disk).unwrap();

        let mut bad_entry = DirEntry::empty();
        bad_entry.size = 64;

        for bad_cluster in [0u32, 1u32, vol.total_clusters + 2, u32::MAX] {
            bad_entry.first_cluster = bad_cluster;
            let mut out = [0u8; 64];
            assert_eq!(
                vol.read_file(&mut disk, &bad_entry, &mut out),
                Err(FatError::CorruptClusterChain)
            );
            assert_eq!(
                unsafe { vol.read_file_into_ptr(&mut disk, &bad_entry, out.as_mut_ptr(), out.len()) },
                Err(FatError::CorruptClusterChain)
            );
            let mut page = [DirEntry::empty(); 2];
            assert_eq!(
                vol.list_page(&mut disk, DirId::Cluster(bad_cluster), 0, &mut page),
                Err(FatError::CorruptClusterChain)
            );
        }
    }

    #[test]
    fn mounts_superfloppy_even_with_mbr_like_bytes_and_mounts_gpt() {
        // Superfloppy with EB jump opcode and misleading bytes at 446..462
        let mut sfd = MemDisk::new(64);
        let vbr = &mut sfd.sectors[0];
        vbr[0] = 0xEB;
        vbr[11..13].copy_from_slice(&512u16.to_le_bytes());
        vbr[13] = 1;
        vbr[14..16].copy_from_slice(&1u16.to_le_bytes());
        vbr[16] = 1;
        vbr[17..19].copy_from_slice(&16u16.to_le_bytes());
        vbr[19..21].copy_from_slice(&5000u16.to_le_bytes());
        vbr[22..24].copy_from_slice(&20u16.to_le_bytes());
        vbr[446 + 4] = 0x0C; // Misleading boot code byte that used to trigger false MBR parse
        vbr[446 + 8..446 + 12].copy_from_slice(&999_999u32.to_le_bytes());
        vbr[446 + 12..446 + 16].copy_from_slice(&1000u32.to_le_bytes());
        vbr[510] = 0x55;
        vbr[511] = 0xAA;
        let vol = FatVolume::mount(&mut sfd).expect("superfloppy must mount before MBR scan");
        assert_eq!(vol.fat_type, FatType::Fat16);

        // GPT protective MBR (0xEE) pointing to FAT32 partition at LBA 10
        let mut gpt = MemDisk::new(32);
        gpt.sectors[0][446 + 4] = 0xEE;
        gpt.sectors[0][446 + 8..446 + 12].copy_from_slice(&1u32.to_le_bytes());
        gpt.sectors[0][510] = 0x55;
        gpt.sectors[0][511] = 0xAA;
        gpt.sectors[1][0..8].copy_from_slice(b"EFI PART");
        gpt.sectors[1][72..80].copy_from_slice(&2u64.to_le_bytes()); // PT starts at LBA 2
        gpt.sectors[1][80..84].copy_from_slice(&4u32.to_le_bytes()); // 4 entries
        gpt.sectors[1][84..88].copy_from_slice(&128u32.to_le_bytes()); // 128 B each
        gpt.sectors[2][0] = 0xA2; // Non-zero partition type GUID
        gpt.sectors[2][32..40].copy_from_slice(&10u64.to_le_bytes()); // first_lba = 10
        let gvbr = &mut gpt.sectors[10];
        gvbr[0] = 0xEB;
        gvbr[11..13].copy_from_slice(&512u16.to_le_bytes());
        gvbr[13] = 1;
        gvbr[14..16].copy_from_slice(&1u16.to_le_bytes());
        gvbr[16] = 1;
        gvbr[32..36].copy_from_slice(&70_000u32.to_le_bytes());
        gvbr[36..40].copy_from_slice(&8u32.to_le_bytes());
        gvbr[44..48].copy_from_slice(&2u32.to_le_bytes());
        gvbr[510] = 0x55;
        gvbr[511] = 0xAA;
        let gvol = FatVolume::mount(&mut gpt).expect("GPT FAT32 must mount");
        assert_eq!(gvol.fat_type, FatType::Fat32);
        assert_eq!(gvol.partition_lba, 10);
    }
}
