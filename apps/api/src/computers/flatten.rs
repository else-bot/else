//! Merge a restored computer's disk chain into one sparse raw file.
//!
//! `msb snapshot restore` gives a computer the imported backup's raw layer
//! as its base and writes to a qcow2 layer over it. Reading that qcow2's
//! cluster tables is enough to write the merged disk: each guest cluster
//! comes from the qcow2 file, reads as zeros, or falls through to the base.
//! Only the qcow2 features msb writes are read; any other is refused.

use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// The size of the zero-detection unit, ext4's block size: an all-zero
/// block is left as a hole.
const BLOCK: usize = 4096;
/// Bits 9-55 of an L1 or L2 entry hold a host offset.
const OFFSET_MASK: u64 = 0x00ff_ffff_ffff_fe00;
const COMPRESSED: u64 = 1 << 62;
const ZERO: u64 = 1;
/// Incompatible features it reads anyway: dirty refcounts (bit 0), which
/// leave the cluster tables valid, and the compression type (bit 3), which
/// matters only for compressed clusters, refused one by one.
const READABLE_FEATURES: u64 = 0b1001;

fn invalid(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("qcow2: {message}"))
}

/// A qcow2 file's active cluster tables.
struct Qcow2 {
    file: File,
    cluster_bits: u32,
    size: u64,
    /// The host offset of each L2 table; 0 where none is allocated.
    l1: Vec<u64>,
}

impl Qcow2 {
    fn open(file: File) -> io::Result<Self> {
        // A v2 header is 72 bytes, but the first cluster, at least 512
        // bytes, holds it.
        let mut header = [0u8; 104];
        file.read_exact_at(&mut header, 0)?;
        let u32_at =
            |at: usize| u32::from_be_bytes(header[at..at + 4].try_into().expect("4 bytes"));
        let u64_at =
            |at: usize| u64::from_be_bytes(header[at..at + 8].try_into().expect("8 bytes"));
        if &header[..4] != b"QFI\xfb" {
            return Err(invalid("not a qcow2 file"));
        }
        let version = u32_at(4);
        match version {
            2 => {}
            3 if u64_at(72) & !READABLE_FEATURES == 0 => {}
            3 => return Err(invalid("unsupported incompatible features")),
            _ => return Err(invalid("unsupported version")),
        }
        let cluster_bits = u32_at(20);
        if !(9..=21).contains(&cluster_bits) {
            return Err(invalid("cluster size out of range"));
        }
        if u32_at(32) != 0 {
            return Err(invalid("encrypted"));
        }
        let size = u64_at(24);
        let entries = u64::from(u32_at(36));
        let covered = entries << (2 * cluster_bits - 3);
        if covered < size || entries > 1 << 22 {
            return Err(invalid("the L1 table does not cover the disk"));
        }
        let mut table = vec![0u8; entries as usize * 8];
        file.read_exact_at(&mut table, u64_at(40))?;
        let l1 = table
            .as_chunks::<8>()
            .0
            .iter()
            .map(|entry| u64::from_be_bytes(*entry) & OFFSET_MASK)
            .collect();
        Ok(Self {
            file,
            cluster_bits,
            size,
            l1,
        })
    }

    fn cluster_size(&self) -> u64 {
        1 << self.cluster_bits
    }

    /// The L2 entries for the guest range of L1 entry `index`; `None` when
    /// the whole range falls through to the base.
    fn l2(&self, index: usize) -> io::Result<Option<Vec<u64>>> {
        let offset = self.l1[index];
        if offset == 0 {
            return Ok(None);
        }
        let mut table = vec![0u8; self.cluster_size() as usize];
        self.file.read_exact_at(&mut table, offset)?;
        Ok(Some(
            table
                .as_chunks::<8>()
                .0
                .iter()
                .map(|entry| u64::from_be_bytes(*entry))
                .collect(),
        ))
    }
}

/// Write the disk that `head`, a qcow2 file over the raw file `base`,
/// presents into `out`, a new file, as a sparse raw file of the same size.
/// Gives up with [`io::ErrorKind::Interrupted`] once `stop` is set.
pub fn flatten(head: &Path, base: &Path, out: &Path, stop: &AtomicBool) -> io::Result<()> {
    let qcow2 = Qcow2::open(File::open(head)?)?;
    let out = File::options().write(true).create_new(true).open(out)?;
    out.set_len(qcow2.size)?;
    let mut merged = Merged {
        base: File::open(base)?,
        out,
        stop,
        backing: 0..0,
    };
    let cluster = qcow2.cluster_size();
    let span = cluster << (qcow2.cluster_bits - 3);
    let mut buffer = vec![0u8; cluster as usize];
    for index in 0..qcow2.l1.len() {
        merged.stopped()?;
        let start = index as u64 * span;
        if start >= qcow2.size {
            break;
        }
        let Some(l2) = qcow2.l2(index)? else {
            merged.take_base(start, span.min(qcow2.size - start))?;
            continue;
        };
        for (slot, entry) in l2.into_iter().enumerate() {
            let at = start + slot as u64 * cluster;
            if at >= qcow2.size {
                break;
            }
            if entry & COMPRESSED != 0 {
                return Err(invalid("compressed clusters"));
            }
            let host = entry & OFFSET_MASK;
            let len = cluster.min(qcow2.size - at);
            if entry & ZERO == 0 && host == 0 {
                merged.take_base(at, len)?;
                continue;
            }
            merged.copy_backing()?;
            if entry & ZERO == 0 {
                let data = &mut buffer[..len as usize];
                qcow2.file.read_exact_at(data, host)?;
                write_blocks(&merged.out, at, data)?;
            }
        }
    }
    merged.copy_backing()?;
    merged.out.sync_all()
}

/// The merged file being written.
struct Merged<'a> {
    base: File,
    out: File,
    stop: &'a AtomicBool,
    /// Guest bytes not yet copied that come from the base.
    backing: std::ops::Range<u64>,
}

impl Merged<'_> {
    fn stopped(&self) -> io::Result<()> {
        if self.stop.load(Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
        }
        Ok(())
    }

    /// Take `len` guest bytes at `at` from the base, in the pending run.
    fn take_base(&mut self, at: u64, len: u64) -> io::Result<()> {
        if self.backing.end != at {
            self.copy_backing()?;
            self.backing = at..at;
        }
        self.backing.end = at + len;
        Ok(())
    }

    /// Copy the base's data in the pending run to the same offsets,
    /// skipping its holes and any bytes past its end, which read as zeros.
    fn copy_backing(&mut self) -> io::Result<()> {
        use rustix::fs::{SeekFrom, seek};
        let range = std::mem::replace(&mut self.backing, 0..0);
        let mut at = range.start;
        let mut buffer = vec![0u8; 1 << 20];
        while at < range.end {
            let data = match seek(&self.base, SeekFrom::Data(at)) {
                Ok(data) => data,
                Err(rustix::io::Errno::NXIO) => return Ok(()),
                Err(err) => return Err(err.into()),
            };
            if data >= range.end {
                return Ok(());
            }
            let hole = seek(&self.base, SeekFrom::Hole(data))?.min(range.end);
            at = data;
            while at < hole {
                self.stopped()?;
                let len = (hole - at).min(buffer.len() as u64) as usize;
                let read = self.base.read_at(&mut buffer[..len], at)?;
                if read == 0 {
                    return Ok(());
                }
                write_blocks(&self.out, at, &buffer[..read])?;
                at += read as u64;
            }
        }
        Ok(())
    }
}

/// Write `bytes` at `at`, leaving each all-zero block a hole.
fn write_blocks(out: &File, at: u64, bytes: &[u8]) -> io::Result<()> {
    for (index, block) in bytes.chunks(BLOCK).enumerate() {
        if block.iter().any(|byte| *byte != 0) {
            out.write_all_at(block, at + (index * BLOCK) as u64)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    /// `testdata/restored-head.qcow2` is a v3 qcow2 file of 512-byte
    /// clusters over a 48 KiB raw base, as a restored computer's writes
    /// sit over its backup. Made with qemu-img 10.1 and qemu-io: data
    /// written in both L2 ranges, a 4 KiB zeroed range where the base has
    /// data, a partial cluster copied up from the base, and writes past
    /// the base's end.
    fn base() -> Vec<u8> {
        let mut base = vec![0u8; 48 * 1024];
        for (i, byte) in base[..4096].iter_mut().enumerate() {
            *byte = ((i * 7 + 1) % 251 + 1) as u8;
        }
        base[8192..12288].fill(0x11);
        base[16384..18432].fill(0x22);
        base[40960..45056].fill(0x33);
        base
    }

    #[test]
    fn a_restored_chain_flattens_to_the_disk_qemu_reads() {
        let dir = tempfile::tempdir().unwrap();
        let (head, base_path, out) = (
            dir.path().join("head.qcow2"),
            dir.path().join("base.raw"),
            dir.path().join("flat.raw"),
        );
        std::fs::write(&head, include_bytes!("testdata/restored-head.qcow2")).unwrap();
        std::fs::write(&base_path, base()).unwrap();

        let go = AtomicBool::new(false);
        flatten(&head, &base_path, &out, &go).unwrap();

        let flat = std::fs::read(&out).unwrap();
        assert_eq!(flat.len(), 64 * 1024);
        assert_eq!(
            hex::encode(Sha256::digest(&flat)),
            "eb303da777cb3ba5d2e69a232421ebcf3a397031ff8695fddc4497fdc445b801",
            "the SHA-256 of `qemu-img convert -O raw` on the same chain"
        );
        let again = dir.path().join("again.raw");
        flatten(&head, &out, &again, &go).unwrap();
        assert_eq!(
            std::fs::read(&again).unwrap(),
            flat,
            "the head reads the same over the merged disk, so a switch interrupted after \
             replacing the base reads the same disk"
        );
        assert!(
            flatten(&head, &base_path, &out, &go).is_err(),
            "never overwrites a file"
        );
        let stop = AtomicBool::new(true);
        assert_eq!(
            flatten(&head, &base_path, &dir.path().join("stopped.raw"), &stop)
                .unwrap_err()
                .kind(),
            io::ErrorKind::Interrupted
        );
    }

    #[test]
    fn features_it_cannot_read_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().join("base.raw");
        std::fs::write(&base, [0u8; 512]).unwrap();
        let mut external = include_bytes!("testdata/restored-head.qcow2").to_vec();
        external[79] |= 1 << 2;
        let mut encrypted = include_bytes!("testdata/restored-head.qcow2").to_vec();
        encrypted[35] = 1;
        let mut compressed = include_bytes!("testdata/restored-head.qcow2").to_vec();
        // The L2 entry of guest cluster 2, at 2048 + 2 * 8.
        compressed[2064] |= 0x40;
        for (name, bytes) in [
            ("raw", vec![0u8; 512]),
            ("external", external),
            ("encrypted", encrypted),
            ("compressed", compressed),
        ] {
            let head = dir.path().join(name);
            std::fs::write(&head, bytes).unwrap();
            assert_eq!(
                flatten(
                    &head,
                    &base,
                    &dir.path().join(format!("{name}.out")),
                    &AtomicBool::new(false)
                )
                .unwrap_err()
                .kind(),
                io::ErrorKind::InvalidData,
                "{name}"
            );
        }
    }
}
