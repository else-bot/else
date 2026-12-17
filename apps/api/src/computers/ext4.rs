//! Gives a stopped computer's free ext4 blocks back to the host without
//! e2fsprogs: read the block bitmaps from the raw disk file, then punch a
//! hole over each run of free blocks. A hole reads back as zeros, and ext4
//! never reads a free block's contents.
//!
//! Only a cleanly unmounted filesystem whose metadata checksums all verify
//! is touched, and only groups whose bitmap is on disk and agrees with its
//! group's free count.

use std::fs::File;
use std::ops::Range;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

const SUPERBLOCK: u64 = 1024;

const STATE_VALID: u16 = 0x1;
const STATE_ERRORS: u16 = 0x2;

const INCOMPAT_RECOVER: u32 = 0x4;
const INCOMPAT_CSUM_SEED: u32 = 0x2000;
const INCOMPAT_64BIT: u32 = 0x80;
/// filetype, recover (refused on its own), extents, 64bit, flex_bg,
/// ea_inode, csum_seed, largedir, inline_data, encrypt, casefold: none
/// changes where the block bitmaps live or what a bit means.
const INCOMPAT_KNOWN: u32 = 0x2
    | INCOMPAT_RECOVER
    | 0x40
    | INCOMPAT_64BIT
    | 0x200
    | 0x400
    | 0x2000
    | 0x4000
    | 0x8000
    | 0x10000
    | 0x20000;
const RO_COMPAT_METADATA_CSUM: u32 = 0x400;
/// sparse_super, large_file, huge_file, gdt_csum, dir_nlink, extra_isize,
/// quota, metadata_csum, readonly, project, verity. Not bigalloc, whose
/// bitmaps count clusters.
const RO_COMPAT_KNOWN: u32 = 0x1
    | 0x2
    | 0x8
    | 0x10
    | 0x20
    | 0x40
    | 0x100
    | RO_COMPAT_METADATA_CSUM
    | 0x1000
    | 0x2000
    | 0x8000;

const BG_BLOCK_UNINIT: u16 = 0x2;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// The disk is not one this reader may change, such as one with a
    /// journal to replay. Nothing was written.
    #[error("{0}")]
    Refused(String),
    /// A checksum or free count disagrees on a disk that says it is clean.
    /// Nothing was written.
    #[error("corrupt: {0}")]
    Corrupt(String),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

fn refused<T>(why: impl Into<String>) -> Result<T, Error> {
    Err(Error::Refused(why.into()))
}

fn corrupt<T>(why: impl Into<String>) -> Result<T, Error> {
    Err(Error::Corrupt(why.into()))
}

/// Punch every run of free blocks out of the ext4 disk file at `path`,
/// stopping between runs once `cancel` is set. Returns the bytes punched.
/// The caller keeps the filesystem unmounted throughout.
pub fn punch_free(path: &Path, cancel: &AtomicBool) -> Result<u64, Error> {
    let runs = free_runs(&File::open(path)?)?;
    let file = File::options().write(true).open(path)?;
    let len = file.metadata()?.len();
    let align = rustix::fs::fstatvfs(&file)
        .map_err(std::io::Error::from)?
        .f_frsize
        .max(1);
    let mut punched = 0;
    for run in runs {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let start = run.start.next_multiple_of(align);
        let end = run.end.min(len) / align * align;
        if start < end {
            punch(&file, start, end - start)?;
            punched += end - start;
        }
    }
    file.sync_all()?;
    Ok(punched)
}

#[cfg(target_os = "macos")]
fn punch(file: &File, offset: u64, len: u64) -> std::io::Result<()> {
    use std::os::fd::AsRawFd;
    let hole = libc::fpunchhole_t {
        fp_flags: 0,
        reserved: 0,
        fp_offset: i64::try_from(offset).map_err(std::io::Error::other)?,
        fp_length: i64::try_from(len).map_err(std::io::Error::other)?,
    };
    // SAFETY: F_PUNCHHOLE reads one fpunchhole_t, which outlives the call.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_PUNCHHOLE, &hole) } == -1 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn punch(file: &File, offset: u64, len: u64) -> std::io::Result<()> {
    use rustix::fs::FallocateFlags;
    let mode = FallocateFlags::PUNCH_HOLE | FallocateFlags::KEEP_SIZE;
    Ok(rustix::fs::fallocate(file, mode, offset, len)?)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn punch(_: &File, _: u64, _: u64) -> std::io::Result<()> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// The byte ranges of the disk that ext4 has free, in order and merged.
/// Groups still marked BLOCK_UNINIT are left out: the kernel never
/// allocated from them, so the host never held their blocks.
pub fn free_runs(disk: &File) -> Result<Vec<Range<u64>>, Error> {
    let mut sb = [0u8; 1024];
    disk.read_exact_at(&mut sb, SUPERBLOCK)?;
    let fs = Layout::parse(&sb, disk.metadata()?.len())?;
    let mut table = vec![0u8; fs.groups as usize * fs.desc_size];
    disk.read_exact_at(&mut table, (fs.first_block + 1) * fs.block_size)?;
    let mut bitmap = vec![0u8; fs.block_size as usize];
    let mut runs: Vec<Range<u64>> = Vec::new();
    for (group, desc) in (0u64..).zip(table.chunks_exact(fs.desc_size)) {
        fs.check_desc(group, desc)?;
        if u16_at(desc, 0x12) & BG_BLOCK_UNINIT != 0 {
            continue;
        }
        let location = u64::from(u32_at(desc, 0x00)) | fs.hi32(desc, 0x20);
        if location < fs.first_block || location >= fs.blocks {
            return corrupt(format!("group {group}'s bitmap is outside the disk"));
        }
        disk.read_exact_at(&mut bitmap, location * fs.block_size)?;
        fs.check_bitmap(group, desc, &bitmap)?;
        let base = fs.first_block + group * fs.per_group;
        let count = fs.per_group.min(fs.blocks - base);
        let mut free = 0;
        for bit in 0..count {
            if bitmap[(bit / 8) as usize] & (1 << (bit % 8)) != 0 {
                continue;
            }
            free += 1;
            let (start, end) = (
                (base + bit) * fs.block_size,
                (base + bit + 1) * fs.block_size,
            );
            match runs.last_mut() {
                Some(run) if run.end == start => run.end = end,
                _ => runs.push(start..end),
            }
        }
        let counted = u64::from(u16_at(desc, 0x0C)) | (fs.hi16(desc, 0x2C) << 16);
        if free != counted {
            return corrupt(format!(
                "group {group}'s bitmap has {free} free blocks, its descriptor {counted}"
            ));
        }
    }
    Ok(runs)
}

/// What the superblock says about where the block bitmaps are and how to
/// check them.
struct Layout {
    block_size: u64,
    blocks: u64,
    first_block: u64,
    per_group: u64,
    groups: u64,
    desc_size: usize,
    wide: bool,
    seed: u32,
}

impl Layout {
    /// Every block the filesystem names lies inside the `len` bytes of its
    /// file, so no offset computed from them overflows.
    fn parse(sb: &[u8; 1024], len: u64) -> Result<Self, Error> {
        if u16_at(sb, 0x38) != 0xEF53 {
            return refused("not ext4");
        }
        let (incompat, ro_compat) = (u32_at(sb, 0x60), u32_at(sb, 0x64));
        if ro_compat & RO_COMPAT_METADATA_CSUM == 0 || sb[0x175] != 1 {
            return refused("no metadata checksums to verify the bitmaps");
        }
        if crc32c(!0, &sb[..0x3FC]) != u32_at(sb, 0x3FC) {
            return corrupt("the superblock checksum does not match");
        }
        if incompat & INCOMPAT_RECOVER != 0 {
            return refused("its journal needs replaying");
        }
        let state = u16_at(sb, 0x3A);
        if state & STATE_VALID == 0 || state & STATE_ERRORS != 0 {
            return refused("it was not cleanly unmounted");
        }
        let unknown = (incompat & !INCOMPAT_KNOWN, ro_compat & !RO_COMPAT_KNOWN);
        if unknown != (0, 0) {
            return refused(format!(
                "unknown features incompat {:#x} ro_compat {:#x}",
                unknown.0, unknown.1
            ));
        }
        let wide = incompat & INCOMPAT_64BIT != 0;
        let log = u32_at(sb, 0x18);
        if log > 6 {
            return refused("block size too large");
        }
        let block_size = 1024u64 << log;
        let hi = if wide {
            u64::from(u32_at(sb, 0x150)) << 32
        } else {
            0
        };
        let blocks = u64::from(u32_at(sb, 0x04)) | hi;
        let first_block = u64::from(u32_at(sb, 0x14));
        let per_group = u64::from(u32_at(sb, 0x20));
        let size = blocks.checked_mul(block_size).filter(|size| *size <= len);
        if size.is_none()
            || first_block != u64::from(block_size == 1024)
            || per_group == 0
            || per_group > block_size * 8
            || blocks <= first_block
        {
            return corrupt("implausible geometry");
        }
        let groups = (blocks - first_block).div_ceil(per_group);
        // The kernel requires at least 64 bytes with 64bit, and the hi
        // fields read below sit past the first 32.
        let desc_size = if wide {
            usize::from(u16_at(sb, 0xFE))
        } else {
            32
        };
        if wide && (desc_size < 64 || !desc_size.is_power_of_two() || desc_size > 1024) {
            return corrupt("implausible group descriptor size");
        }
        if (first_block + 1) * block_size + groups * desc_size as u64 > blocks * block_size {
            return corrupt("implausible group descriptor table");
        }
        let seed = if incompat & INCOMPAT_CSUM_SEED != 0 {
            u32_at(sb, 0x270)
        } else {
            crc32c(!0, &sb[0x68..0x78])
        };
        Ok(Self {
            block_size,
            blocks,
            first_block,
            per_group,
            groups,
            desc_size,
            wide,
            seed,
        })
    }

    fn hi32(&self, desc: &[u8], at: usize) -> u64 {
        if self.wide {
            u64::from(u32_at(desc, at)) << 32
        } else {
            0
        }
    }

    fn hi16(&self, desc: &[u8], at: usize) -> u64 {
        if self.wide {
            u64::from(u16_at(desc, at))
        } else {
            0
        }
    }

    fn check_desc(&self, group: u64, desc: &[u8]) -> Result<(), Error> {
        let index = u32::try_from(group).map_err(|_| Error::Corrupt("too many groups".into()))?;
        let crc = crc32c(self.seed, &index.to_le_bytes());
        let crc = crc32c(crc, &desc[..0x1E]);
        let crc = crc32c(crc, &[0, 0]);
        let crc = crc32c(crc, &desc[0x20..]);
        if crc & 0xFFFF != u32::from(u16_at(desc, 0x1E)) {
            return corrupt(format!(
                "group {group}'s descriptor checksum does not match"
            ));
        }
        Ok(())
    }

    fn check_bitmap(&self, group: u64, desc: &[u8], bitmap: &[u8]) -> Result<(), Error> {
        let crc = crc32c(self.seed, &bitmap[..(self.per_group / 8) as usize]);
        let stored = u32::from(u16_at(desc, 0x18)) | (self.hi16(desc, 0x38) << 16) as u32;
        let mask = if self.wide { u32::MAX } else { 0xFFFF };
        if crc & mask != stored {
            return corrupt(format!(
                "group {group}'s block bitmap checksum does not match"
            ));
        }
        Ok(())
    }
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().expect("four bytes"))
}

/// CRC32C as ext4 chains it: no final inversion, so one call's result seeds
/// the next.
fn crc32c(seed: u32, bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0u32; 256];
        let mut i = 0;
        while i < 256 {
            let mut crc = i as u32;
            let mut bit = 0;
            while bit < 8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0x82F6_3B78
                } else {
                    crc >> 1
                };
                bit += 1;
            }
            table[i] = crc;
            i += 1;
        }
        table
    };
    bytes.iter().fold(seed, |crc, &byte| {
        TABLE[((crc ^ u32::from(byte)) & 0xFF) as usize] ^ (crc >> 8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    /// A disk from `fixtures/make-ext4.sh`, copied to a temporary file.
    fn disk(gzipped: &[u8]) -> (tempfile::TempDir, std::path::PathBuf) {
        let mut image = Vec::new();
        flate2::read::GzDecoder::new(gzipped)
            .read_to_end(&mut image)
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("disk.img");
        std::fs::write(&path, image).unwrap();
        (dir, path)
    }

    fn ext4() -> (tempfile::TempDir, std::path::PathBuf) {
        disk(include_bytes!("fixtures/ext4.img.gz"))
    }

    fn blocks(size: u64, first: u64, last: u64) -> Range<u64> {
        first * size..(last + 1) * size
    }

    /// Punches the disk, then checks each 1 KiB of it: unchanged unless it
    /// lies in a free run, and zero where it lies in `zeroed`.
    fn punch_and_check(path: &Path, free: &[Range<u64>], zeroed: &[Range<u64>]) -> u64 {
        let before = std::fs::read(path).unwrap();
        let punched = punch_free(path, &AtomicBool::new(false)).unwrap();
        let after = std::fs::read(path).unwrap();
        for (at, (old, new)) in (0u64..)
            .step_by(1024)
            .zip(before.chunks(1024).zip(after.chunks(1024)))
        {
            if zeroed.iter().any(|run| run.contains(&at)) {
                assert!(new.iter().all(|&b| b == 0), "free byte {at} is zeroed");
            } else if !free.iter().any(|run| run.contains(&at)) {
                assert_eq!(old, new, "used byte {at} is unchanged");
            }
        }
        punched
    }

    /// dumpe2fs's free blocks, without groups 3 and 4, which are BLOCK_UNINIT.
    #[test]
    fn free_4k_blocks_match_dumpe2fs_and_are_punched() {
        let (_dir, path) = ext4();
        let free = [
            blocks(4096, 227, 426),
            blocks(4096, 477, 1023),
            blocks(4096, 1121, 2047),
            blocks(4096, 5217, 6143),
        ];
        assert_eq!(free_runs(&File::open(&path).unwrap()).unwrap(), free);
        let punched = punch_and_check(&path, &free, &free);
        assert_eq!(punched, (200 + 547 + 927 + 927) * 4096);
    }

    /// With 1 KiB blocks, block 0 is in no group and the host punches only
    /// whole 4 KiB pages. dumpe2fs's free blocks, without BLOCK_UNINIT group 4.
    #[test]
    fn free_1k_blocks_match_dumpe2fs_and_whole_pages_are_punched() {
        let (_dir, path) = disk(include_bytes!("fixtures/ext4-1k.img.gz"));
        let free = [
            blocks(1024, 721, 1520),
            blocks(1024, 1721, 2048),
            blocks(1024, 2307, 4096),
            blocks(1024, 5121, 6144),
            blocks(1024, 6403, 8192),
            blocks(1024, 10499, 12287),
        ];
        assert_eq!(free_runs(&File::open(&path).unwrap()).unwrap(), free);
        let pages = [
            blocks(4096, 181, 379),
            blocks(4096, 431, 511),
            blocks(4096, 577, 1023),
            blocks(4096, 1281, 1535),
            blocks(4096, 1601, 2047),
            blocks(4096, 2625, 3071),
        ];
        let punched = punch_and_check(&path, &free, &pages);
        assert_eq!(punched, (199 + 81 + 447 + 255 + 447 + 447) * 4096);
    }

    #[test]
    fn a_journal_that_needs_replaying_is_refused() {
        let (_dir, path) = ext4();
        let file = File::options().write(true).open(&path).unwrap();
        file.write_all_at(
            include_bytes!("fixtures/ext4-needs-recovery.sb"),
            SUPERBLOCK,
        )
        .unwrap();
        let before = std::fs::read(&path).unwrap();
        let err = punch_free(&path, &AtomicBool::new(false)).unwrap_err();
        assert!(
            matches!(&err, Error::Refused(why) if why.contains("journal")),
            "{err}"
        );
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_corrupt_bitmap_is_refused() {
        let (_dir, path) = ext4();
        let file = File::options().read(true).write(true).open(&path).unwrap();
        let mut desc = [0u8; 64 * 2];
        file.read_exact_at(&mut desc, 4096).unwrap();
        let bitmap = u64::from(u32_at(&desc[64..], 0)) * 4096;
        file.write_all_at(&[0], bitmap).unwrap();
        let err = free_runs(&file).unwrap_err();
        assert!(
            matches!(&err, Error::Corrupt(why) if why.contains("group 1's block bitmap")),
            "{err}"
        );
    }
}
