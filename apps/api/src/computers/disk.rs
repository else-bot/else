//! How big a computer's disk is.
//!
//! A computer's disk is a sparse file on the host, so its size is a ceiling,
//! not a cost: the host holds only the blocks the guest wrote. A new disk
//! gets half the host's free space beyond what it must hold, at least the
//! usual size and at most the configured maximum, so one computer cannot
//! fill the host. The usual size is what the owner sees the disk against;
//! going over it only shows a warning.
//!
//! The guest cannot discard blocks: msb attaches a raw disk with bounded
//! writeback, which turns virtio discard off (msb 0.7.13 through 0.8.5). So
//! the host keeps a block the guest once wrote and then freed, until a
//! stopped computer's free blocks are punched out of its file
//! ([`reclaim_due`]) or an upgrade writes only the files still there.

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
/// The disk bytes per inode of msb's ext4: 262,144 inodes on 4 GiB.
const BYTES_PER_INODE: u64 = 16 << 10;

/// The room on a new ext4 disk that an archive of `bytes` holding
/// `entries` files and directories takes once unpacked. Each entry rounds
/// up to a 4 KiB block, which the archive's 512-byte records do not count;
/// a sixteenth more covers ext4's own metadata, and 256 MiB the new image's
/// first writes.
pub fn unpack_need(bytes: u64, entries: u64) -> u64 {
    bytes + entries * 4096 + bytes / 16 + 256 * MIB
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error(
        "the bot's files need {} GB, more than a computer's {} GB limit: delete files in \
         /home/elsebot, /usr/local, or /opt, then upgrade again",
        gb(*need),
        gb(*max)
    )]
    OverMax { need: u64, max: u64 },
    #[error(
        "the host has {} GB free and the new computer needs {} GB: free space on the host's \
         data volume, then upgrade again",
        gb(*free),
        gb(*need)
    )]
    HostFull { need: u64, free: u64 },
}

/// The size of a new disk that must have `need` bytes free for `entries`
/// files and directories, on a host with `host_free` bytes free. Ext4 keeps
/// up to a sixteenth of the disk for itself, and gives each inode a share
/// of it, so the disk must be larger than either.
pub fn size(need: u64, entries: u64, host_free: u64, usual: u64, max: u64) -> Result<u64, Refused> {
    let floor = (need + need / 16).max(entries * BYTES_PER_INODE);
    if floor > max {
        return Err(Refused::OverMax { need: floor, max });
    }
    if need > host_free {
        return Err(Refused::HostFull {
            need,
            free: host_free,
        });
    }
    Ok((floor + (host_free - need) / 2).max(usual).min(max))
}

/// The bytes free for unprivileged writers on the filesystem holding `path`.
pub fn host_free(path: &std::path::Path) -> std::io::Result<u64> {
    let stat = rustix::fs::statvfs(path)?;
    Ok(stat.f_bavail.saturating_mul(stat.f_frsize))
}

/// Whether a stopped disk holding `host` bytes on the host for `data` bytes
/// of files holds enough freed blocks to punch out: at least 1 GiB, and at
/// least half as much again as its files.
pub fn reclaim_due(host: u64, data: u64) -> bool {
    host.saturating_sub(data) >= GIB.max(data / 2)
}

/// The bytes of files and metadata on an ext4 filesystem, from its
/// superblock (the 1024 bytes at offset 1024). Inode slots still free are
/// left out: msb's ext4 initializes its inode tables lazily, so they hold
/// no host blocks. The counts are exact once the guest stopped cleanly.
pub fn ext4_data_bytes(superblock: &[u8; 1024]) -> Option<u64> {
    let u16_at = |at: usize| u64::from(u16::from_le_bytes([superblock[at], superblock[at + 1]]));
    let u32_at = |at: usize| {
        u64::from(u32::from_le_bytes(
            superblock[at..at + 4].try_into().expect("four bytes"),
        ))
    };
    if u16_at(0x38) != 0xEF53 {
        return None;
    }
    let wide = u32_at(0x60) & 0x80 != 0;
    let hi = |at: usize| if wide { u32_at(at) << 32 } else { 0 };
    let blocks = u32_at(0x04) | hi(0x150);
    let free = u32_at(0x0C) | hi(0x158);
    let block_size = 1024u64.checked_shl(u32::try_from(u32_at(0x18)).ok()?)?;
    let inode_size = match u32_at(0x4C) {
        0 => 128,
        _ => u16_at(0x58),
    };
    let used = blocks.checked_sub(free)?.checked_mul(block_size)?;
    Some(used.saturating_sub(u32_at(0x10) * inode_size))
}

fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1u64 << 30) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn freed_blocks_are_reclaimed_past_a_gib_and_half_the_files() {
        assert!(reclaim_due(2_200_000_000, 50_000_000), "deleted 2 GB");
        assert!(!reclaim_due(1_000_000_000, 50_000_000), "under a GiB");
        assert!(!reclaim_due(14 * GIB, 10 * GIB), "under half the files");
        assert!(reclaim_due(15 * GIB, 10 * GIB));
        assert!(!reclaim_due(GIB, 3 * GIB), "host under the files");
    }

    fn superblock(fields: &[(usize, &[u8])]) -> [u8; 1024] {
        let mut sb = [0u8; 1024];
        for (at, bytes) in fields {
            sb[*at..*at + bytes.len()].copy_from_slice(bytes);
        }
        sb
    }

    #[test]
    fn data_bytes_come_from_used_blocks_less_free_inode_slots() {
        // The 16 GiB disk measured live: 97,843 of 4,194,304 blocks used,
        // 26 of 1,048,576 inodes used.
        let sb = superblock(&[
            (0x04, &4_194_304u32.to_le_bytes()),
            (0x0C, &4_096_461u32.to_le_bytes()),
            (0x10, &1_048_550u32.to_le_bytes()),
            (0x18, &2u32.to_le_bytes()),
            (0x38, &[0x53, 0xEF]),
            (0x4C, &1u32.to_le_bytes()),
            (0x58, &256u16.to_le_bytes()),
        ]);
        assert_eq!(ext4_data_bytes(&sb), Some(132_336_128));
        let wide = superblock(&[
            (0x04, &0u32.to_le_bytes()),
            (0x0C, &0u32.to_le_bytes()),
            (0x18, &2u32.to_le_bytes()),
            (0x38, &[0x53, 0xEF]),
            (0x60, &0x80u32.to_le_bytes()),
            (0x150, &1u32.to_le_bytes()),
            (0x158, &0u32.to_le_bytes()),
        ]);
        assert_eq!(
            ext4_data_bytes(&wide),
            Some(17_592_186_044_416),
            "64-bit counts"
        );
        assert_eq!(ext4_data_bytes(&[0; 1024]), None, "not ext4");
    }

    #[test]
    fn small_files_need_a_block_each() {
        assert_eq!(unpack_need(0, 0), 268_435_456);
        assert_eq!(unpack_need(102_400_000, 100_000), 786_835_456);
    }

    #[test]
    fn a_disk_takes_half_the_hosts_room_within_its_limits() {
        let (usual, max) = (4 * GIB, 64 * GIB);
        assert_eq!(size(0, 0, 400 * GIB, usual, max), Ok(64 * GIB), "capped");
        assert_eq!(
            size(0, 0, 20 * GIB, usual, max),
            Ok(10 * GIB),
            "half the room"
        );
        assert_eq!(
            size(0, 0, 2 * GIB, usual, max),
            Ok(4 * GIB),
            "never under usual"
        );
        assert_eq!(
            size(6 * GIB, 0, 10 * GIB, usual, max),
            Ok(8_992_587_776),
            "ext4's share of what it holds, plus half what is left"
        );
        assert_eq!(size(6 * GIB, 0, 6 * GIB, usual, max), Ok(6_845_104_128));
        assert_eq!(
            size(GIB, 400_000, 8 * GIB, usual, max),
            Ok(10_311_696_384),
            "an inode for each file"
        );
        assert_eq!(size(GIB, 0, 400 * GIB, usual, usual), Ok(4 * GIB));
    }

    #[test]
    fn a_disk_that_cannot_hold_its_files_is_refused() {
        let (usual, max) = (4 * GIB, 64 * GIB);
        assert_eq!(
            size(61 * GIB, 0, 400 * GIB, usual, max),
            Err(Refused::OverMax {
                need: 69_591_891_968,
                max: 64 * GIB
            })
        );
        assert_eq!(
            size(GIB, 600_000, 400 * GIB, usual, usual),
            Err(Refused::OverMax {
                need: 9_830_400_000,
                max: 4 * GIB
            }),
            "too many files for its inodes"
        );
        let full = size(6 * GIB, 0, 5 * GIB, usual, max).unwrap_err();
        assert_eq!(
            full.to_string(),
            "the host has 5.0 GB free and the new computer needs 6.0 GB: free space on the \
             host's data volume, then upgrade again"
        );
    }
}
