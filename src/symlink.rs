//! Symlink target resolution.
//!
//! Short symlinks store the target inline in the data fork. Long ("remote")
//! symlinks store it in data blocks; v5 prefixes each extent with a 56-byte
//! `xfs_dsymlink_hdr` (magic `XSLM`) which is stripped, and its CRC covers the
//! whole extent. v4 stores the raw bytes.

use alloc::{vec, vec::Vec};

use crate::{
    be,
    block_read::BlockRead,
    error::{Error, Location, Result},
    format,
    inode::Dinode,
    superblock::Superblock,
};

/// Read a symlink's raw target bytes (capped at `cap` to bound allocation).
pub(crate) fn read_link<R: BlockRead>(
    reader: &mut R,
    sb: &Superblock,
    inode: &Dinode,
    cap: u64,
) -> Result<Vec<u8>> {
    if !inode.is_symlink() {
        return Err(Error::NotASymlink);
    }
    // A longer size can't come from a real symlink. Truncating it instead of
    // refusing would hand back a target that is a different path.
    if inode.size > format::SYMLINK_MAX_LEN {
        return Err(Error::Inconsistent {
            token: "symlink_too_long",
            where_: Location::Symlink { ino: inode.ino },
        });
    }
    let total = usize::try_from(inode.size.min(cap)).unwrap_or(usize::MAX);

    if inode.format == format::DINODE_FMT_LOCAL {
        let fork = inode.data_fork();
        let n = total.min(fork.len());
        return Ok(fork[..n].to_vec());
    }

    // Remote symlink: walk the extents in logical order.
    let mut extents = crate::bmbt::read_extents(reader, sb, inode)?;
    extents.sort_by_key(|e| e.startoff);
    let bs = u64::from(sb.blocksize);
    // The longest target plus one header fits in this many blocks, and the
    // writer never maps more than it needs. A larger extent can only be a
    // crafted one, so it isn't read.
    let max_blocks = (format::SYMLINK_MAX_LEN + format::SYMLINK_HDR_LEN as u64).div_ceil(bs);
    let mut out = Vec::with_capacity(total);

    for ext in &extents {
        if out.len() >= total {
            break;
        }
        let bad_extent = || Error::Inconsistent {
            token: "symlink_bad_extent",
            where_: Location::Symlink { ino: inode.ino },
        };
        if ext.blockcount == 0 || ext.blockcount > max_blocks {
            return Err(bad_extent());
        }
        let len = usize::try_from(ext.blockcount * bs).map_err(|_| bad_extent())?;
        let phys = sb.fsblock_byte_offset(ext.startblock);
        let mut buf = vec![0u8; len];
        reader.read_at(phys, &mut buf).map_err(|_| Error::Io {
            token: "io_symlink",
            offset: phys,
        })?;
        // A v5 extent starts with one XSLM header, and its CRC covers the whole
        // extent, not each block: with blocks smaller than the target the
        // second block holds target bytes and no header. A v4 extent is raw
        // bytes.
        let body_off = if sb.v5 {
            if be::u32_at(&buf, 0) != Some(format::SYMLINK_MAGIC) {
                return Err(Error::Inconsistent {
                    token: "symlink_bad_magic",
                    where_: Location::Symlink { ino: inode.ino },
                });
            }
            if !crate::crc::matches(&buf, format::SYMLINK_CRC_OFF) {
                let (ag, ag_block) = sb.ag_position(ext.startblock);
                return Err(Error::BadCrc {
                    ag,
                    ag_block,
                    what: "crc_symlink",
                });
            }
            format::SYMLINK_HDR_LEN
        } else {
            0
        };
        let body = buf.get(body_off..).unwrap_or(&[]);
        let take = body.len().min(total - out.len());
        out.extend_from_slice(&body[..take]);
    }
    out.truncate(total);
    Ok(out)
}
