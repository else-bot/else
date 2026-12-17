//! How big a computer's disk is.
//!
//! A computer's disk is a sparse file on the host, so its size is a ceiling,
//! not a cost: the host holds only the blocks the guest wrote. A new disk
//! gets half the host's free space beyond what it must hold, at least the
//! usual size and at most the configured maximum, so one computer cannot
//! fill the host. The usual size is what the owner sees the disk against;
//! going over it only shows a warning.
//!
//! The guest cannot discard blocks (msb 0.7.13 reports discard as not
//! supported), so the host keeps a block the guest once wrote until the
//! disk is replaced; an upgrade writes only the files still there.

const MIB: u64 = 1 << 20;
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

fn gb(bytes: u64) -> String {
    format!("{:.1}", bytes as f64 / (1u64 << 30) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GIB: u64 = 1 << 30;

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
