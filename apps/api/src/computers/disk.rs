//! How big a computer's disk is, and how full the host's disk may get.
//!
//! A computer's disk is a sparse file on the host, so its size is a ceiling,
//! not a cost: the host holds only the blocks the guest wrote. A new disk
//! gets half the host's free space beyond what it must hold and the reserve,
//! at least the usual size and at most the configured maximum, so one
//! computer cannot fill the host. The usual size is what the owner sees the
//! disk against; going over it only shows a warning.
//!
//! Several disks together can still fill the host, so a share of the data
//! volume is kept in reserve ([`HostDisk`]). Near it, bots are told to clean
//! up, and stopped computers' freed blocks are reclaimed at once. Below it,
//! computers are not created or upgraded, routine and watcher checks fail,
//! and only work the owner asked for may use a computer, so a bot the owner
//! asks to clean up still can.
//!
//! The guest cannot discard blocks: msb attaches a raw disk with bounded
//! writeback, which turns virtio discard off (msb 0.7.13 through 0.8.5). So
//! the host keeps a block the guest once wrote and then freed, until a
//! stopped computer's free blocks are punched out of its file
//! ([`reclaimable`]) or an upgrade writes only the files still there.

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
        "the host has {} GB free beyond its reserve and the new computer needs {} GB: free \
         space on the host's data volume, then upgrade again",
        gb(*free),
        gb(*need)
    )]
    HostFull { need: u64, free: u64 },
}

/// The host's data volume, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Space {
    /// Free for unprivileged writers.
    pub free: u64,
    pub total: u64,
}

/// How much of the host's data volume is free against its reserve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Room {
    pub free: u64,
    pub total: u64,
    pub reserve: u64,
    pub reserve_percent: u8,
}

/// The share of the volume above the reserve at which bots are warned.
const WARN_MARGIN_PERCENT: u64 = 5;

/// Whether the host's data volume keeps its reserve free.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostDisk {
    Ok(Room),
    /// Within [`WARN_MARGIN_PERCENT`] of the reserve: bots should clean up.
    Low(Room),
    /// Below the reserve: computers are not created or upgraded, and only
    /// owner work may use one.
    Full(Room),
}

impl HostDisk {
    pub fn of(space: Space, reserve_percent: u8) -> Self {
        let share = |percent: u64| space.total / 100 * percent;
        let room = Room {
            free: space.free,
            total: space.total,
            reserve: share(reserve_percent.into()),
            reserve_percent,
        };
        if room.free < room.reserve {
            Self::Full(room)
        } else if room.free < share(u64::from(reserve_percent) + WARN_MARGIN_PERCENT) {
            Self::Low(room)
        } else {
            Self::Ok(room)
        }
    }

    /// What the owner and bots see change: the state and the free share.
    pub fn shown(&self) -> (std::mem::Discriminant<Self>, u64) {
        (std::mem::discriminant(self), self.room().free_percent())
    }

    /// Near or below the reserve, when stopped computers' freed blocks are
    /// reclaimed at once.
    pub fn pressed(&self) -> bool {
        !matches!(self, Self::Ok(_))
    }

    pub fn room(&self) -> Room {
        match *self {
            Self::Ok(room) | Self::Low(room) | Self::Full(room) => room,
        }
    }

    /// The owner-facing refusal while the reserve is in use.
    pub fn refusal(&self) -> Option<String> {
        let Self::Full(room) = self else {
            return None;
        };
        Some(format!(
            "The server's disk is almost full ({}% free, {}% is kept in reserve). Free space on \
             the server, or ask a bot to delete files on its computer: the server gets that \
             space back once the computer stops.",
            room.free_percent(),
            room.reserve_percent
        ))
    }
}

/// What a turn that may use its computer learns of the host's disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostNotice {
    pub disk: HostDisk,
    /// The computers using the most host space, largest first, and the
    /// bot's own when it is not among them.
    pub largest: Vec<DiskUse>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskUse {
    pub bot: String,
    pub bytes: u64,
    /// The computer of the bot the turn is for.
    pub own: bool,
}

/// How many of the largest computers a notice names.
const LARGEST: usize = 3;

impl HostNotice {
    /// `disks` is each computer's host bytes, with its bot's name, and
    /// whether it is the turn's bot.
    pub fn new(disk: HostDisk, mut disks: Vec<DiskUse>) -> Self {
        disks.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.bot.cmp(&b.bot)));
        let own = disks.iter().position(|d| d.own).filter(|i| *i >= LARGEST);
        let own = own.map(|i| disks[i].clone());
        disks.truncate(LARGEST);
        disks.extend(own);
        Self {
            disk,
            largest: disks,
        }
    }
}

impl Room {
    /// What a new disk may count on: the free space beyond the reserve.
    pub fn usable(&self) -> u64 {
        self.free.saturating_sub(self.reserve)
    }

    /// The free share of the volume in whole percent, which bots and the
    /// owner see, so their notes change only when it moves a step.
    pub fn free_percent(&self) -> u64 {
        (u128::from(self.free) * 100)
            .checked_div(u128::from(self.total))
            .map_or(0, |percent| percent as u64)
    }
}

/// The size of a new disk that must have `need` bytes free for `entries`
/// files and directories, with `room` bytes free on the host beyond its
/// reserve ([`Room::usable`]). Ext4 keeps up to a sixteenth of the disk for
/// itself, and gives each inode a share of it, so the disk must be larger
/// than either.
pub fn size(need: u64, entries: u64, room: u64, usual: u64, max: u64) -> Result<u64, Refused> {
    let floor = (need + need / 16).max(entries * BYTES_PER_INODE);
    if floor > max {
        return Err(Refused::OverMax { need: floor, max });
    }
    if need > room {
        return Err(Refused::HostFull { need, free: room });
    }
    Ok((floor + (room - need) / 2).max(usual).min(max))
}

/// The filesystem holding `path`.
pub fn host_space(path: &std::path::Path) -> std::io::Result<Space> {
    let stat = rustix::fs::statvfs(path)?;
    Ok(Space {
        free: stat.f_bavail.saturating_mul(stat.f_frsize),
        total: stat.f_blocks.saturating_mul(stat.f_frsize),
    })
}

/// How much reclaiming a stopped disk may give the host back, which orders
/// the disks, or `None` when it is not due. A disk of its own is due when
/// its freed blocks reach 1 GiB, and half as much again as its files. A
/// restored disk is always due: its base and qcow2 layer become one file
/// of what the guest reads, whose freed blocks can then go too.
pub fn reclaimable(disk: super::DiskBytes) -> Option<u64> {
    use super::DiskFiles;
    match disk.files {
        DiskFiles::Counted(data) => {
            let freed = disk.host.saturating_sub(data);
            (freed >= GIB.max(data / 2)).then_some(freed)
        }
        DiskFiles::Restored => Some(disk.host),
        DiskFiles::Unknown => None,
    }
}

/// Whether the host has room to convert a restored disk holding `host`
/// bytes: the merged copy may take as much while both exist, and 1 GiB is
/// kept to spare. The reserve may be used, since the conversion ends by
/// freeing more than it took.
pub fn converts_in(room: Room, host: u64) -> bool {
    room.free >= host.saturating_add(GIB)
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
    fn freed_blocks_are_reclaimed_past_a_gib_and_half_the_files_and_restores_always() {
        use super::super::{DiskBytes, DiskFiles};
        let disk = |host, files| reclaimable(DiskBytes { host, files });
        let counted = |host, data| disk(host, DiskFiles::Counted(data));
        assert_eq!(
            counted(2_200_000_000, 50_000_000),
            Some(2_150_000_000),
            "deleted 2 GB"
        );
        assert_eq!(counted(1_000_000_000, 50_000_000), None, "under a GiB");
        assert_eq!(counted(14 * GIB, 10 * GIB), None, "under half the files");
        assert_eq!(counted(15 * GIB, 10 * GIB), Some(5 * GIB));
        assert_eq!(counted(GIB, 3 * GIB), None, "host under the files");
        assert_eq!(disk(200 << 20, DiskFiles::Restored), Some(200 << 20));
        assert_eq!(disk(20 * GIB, DiskFiles::Unknown), None);
    }

    #[test]
    fn a_restored_disk_converts_only_with_room_for_its_copy() {
        let room = |free| {
            HostDisk::of(
                Space {
                    free,
                    total: 400 * GIB,
                },
                10,
            )
            .room()
        };
        assert!(converts_in(room(30 * GIB), 4 * GIB), "below the reserve");
        assert!(converts_in(room(5 * GIB), 4 * GIB));
        assert!(!converts_in(room(5 * GIB - 1), 4 * GIB), "1 GiB to spare");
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
            "the host has 5.0 GB free beyond its reserve and the new computer needs 6.0 GB: \
             free space on the host's data volume, then upgrade again"
        );
    }

    #[test]
    fn the_host_warns_near_its_reserve_and_refuses_below_it() {
        let at = |free| {
            HostDisk::of(
                Space {
                    free,
                    total: 400 * GIB,
                },
                10,
            )
        };
        let room = |free| Room {
            free,
            total: 400 * GIB,
            reserve: 40 * GIB,
            reserve_percent: 10,
        };
        assert_eq!(at(60 * GIB), HostDisk::Ok(room(60 * GIB)));
        assert_eq!(
            at(59 * GIB),
            HostDisk::Low(room(59 * GIB)),
            "under 15% free"
        );
        assert_eq!(
            at(40 * GIB),
            HostDisk::Low(room(40 * GIB)),
            "the reserve itself"
        );
        assert_eq!(at(39 * GIB), HostDisk::Full(room(39 * GIB)));
        assert_eq!(at(39 * GIB).room().usable(), 0);
        assert_eq!(at(50 * GIB).room().usable(), 10 * GIB);
        assert_eq!(
            size(0, 0, at(50 * GIB).room().usable(), 4 * GIB, 64 * GIB),
            Ok(5 * GIB),
            "a new disk takes half the room beyond the reserve"
        );
        assert_eq!(
            size(GIB, 0, at(39 * GIB).room().usable(), 4 * GIB, 64 * GIB),
            Err(Refused::HostFull { need: GIB, free: 0 })
        );
        assert_eq!(at(59 * GIB).refusal(), None);
        assert_eq!(
            at(39 * GIB).refusal().unwrap(),
            "The server's disk is almost full (9% free, 10% is kept in reserve). Free space on \
             the server, or ask a bot to delete files on its computer: the server gets that \
             space back once the computer stops."
        );
        assert_eq!(at(59 * GIB).room().free_percent(), 14);
        assert_eq!(
            HostDisk::of(Space { free: 0, total: 0 }, 10)
                .room()
                .free_percent(),
            0
        );
        assert_eq!(
            HostDisk::of(
                Space {
                    free: 0,
                    total: 400 * GIB
                },
                0
            ),
            HostDisk::Low(Room {
                free: 0,
                total: 400 * GIB,
                reserve: 0,
                reserve_percent: 0
            }),
            "no reserve never refuses"
        );
    }
}
