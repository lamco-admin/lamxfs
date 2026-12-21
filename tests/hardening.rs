//! Crafted-image tests: each starts from a real `mkfs.xfs` fixture and changes
//! a few bytes, the way a hostile or damaged volume would differ from a good
//! one. Changes are kept as patches over the shared decompressed fixture, so a
//! test doesn't copy a 320 MiB image.

use std::{io::Read, sync::OnceLock};

use lamxfs::{BlockRead, Error, Path, Xfs};

fn unpack(comp: &[u8]) -> Vec<u8> {
    let mut dec = ruzstd::decoding::StreamingDecoder::new(comp).expect("zstd frame");
    let mut out = Vec::new();
    dec.read_to_end(&mut out).expect("decompress");
    out
}

fn dirblk8k() -> &'static [u8] {
    static IMG: OnceLock<Vec<u8>> = OnceLock::new();
    IMG.get_or_init(|| unpack(include_bytes!("fixtures/v5_dirblk8k.img.zst")))
}

fn modern() -> &'static [u8] {
    static IMG: OnceLock<Vec<u8>> = OnceLock::new();
    IMG.get_or_init(|| unpack(include_bytes!("fixtures/v5_modern.img.zst")))
}

/// A fixture plus the bytes a test has changed.
#[derive(Clone)]
struct Img {
    base: &'static [u8],
    patches: Vec<(usize, Vec<u8>)>,
    /// Reads served before the reader fails, so a runaway walk ends as an I/O
    /// error instead of eating the machine.
    budget: usize,
}

impl Img {
    fn new(base: &'static [u8]) -> Self {
        Img {
            base,
            patches: Vec::new(),
            budget: usize::MAX,
        }
    }

    fn with_budget(mut self, reads: usize) -> Self {
        self.budget = reads;
        self
    }

    fn get(&self, off: usize, len: usize) -> Vec<u8> {
        let mut out = self.base[off..off + len].to_vec();
        for (at, bytes) in &self.patches {
            let (lo, hi) = ((*at).max(off), (*at + bytes.len()).min(off + len));
            if lo < hi {
                out[lo - off..hi - off].copy_from_slice(&bytes[lo - *at..hi - *at]);
            }
        }
        out
    }

    fn set(&mut self, off: usize, bytes: &[u8]) {
        self.patches.push((off, bytes.to_vec()));
    }

    fn be16(&self, off: usize) -> u16 {
        u16::from_be_bytes(self.get(off, 2).try_into().unwrap())
    }
    fn be32(&self, off: usize) -> u32 {
        u32::from_be_bytes(self.get(off, 4).try_into().unwrap())
    }

    fn block_size(&self) -> usize {
        self.be32(4) as usize
    }
    fn ag_blocks(&self) -> u64 {
        u64::from(self.be32(84))
    }
    fn ag_blk_log(&self) -> u32 {
        u32::from(self.get(124, 1)[0])
    }

    /// Byte offset of an AG-encoded block number.
    fn block_off(&self, fsbno: u64) -> usize {
        let ag = fsbno >> self.ag_blk_log();
        let agbno = fsbno & ((1 << self.ag_blk_log()) - 1);
        ((ag * self.ag_blocks() + agbno) as usize) * self.block_size()
    }

    /// The AG-encoded block number of the block at byte offset `off`.
    fn fsbno(&self, off: usize) -> u64 {
        let blk = (off / self.block_size()) as u64;
        ((blk / self.ag_blocks()) << self.ag_blk_log()) | (blk % self.ag_blocks())
    }

    fn inode_off(&self, ino: u64) -> usize {
        let inopblog = u32::from(self.get(123, 1)[0]);
        let isize = usize::from(self.be16(104));
        let bits = self.ag_blk_log() + inopblog;
        let agino = ino & ((1 << bits) - 1);
        let blk = (ino >> bits) * self.ag_blocks() + (agino >> inopblog);
        blk as usize * self.block_size() + (agino & ((1 << inopblog) - 1)) as usize * isize
    }

    /// Byte offsets of every block-aligned block that starts with `magic`.
    fn blocks_with(&self, magic: [u8; 4]) -> Vec<usize> {
        let bs = self.block_size();
        (0..self.base.len() / bs)
            .map(|b| b * bs)
            .filter(|&o| self.get(o, 4) == magic)
            .collect()
    }

    /// Store the CRC32C of `len` bytes at `off` in the 4-byte field at `crc_at`.
    fn seal(&mut self, off: usize, len: usize, crc_at: usize) {
        let block = self.get(off, len);
        let crc = crc::Crc::<u32>::new(&crc::CRC_32_ISCSI);
        let mut digest = crc.digest();
        digest.update(&block[..crc_at]);
        digest.update(&[0u8; 4]);
        digest.update(&block[crc_at + 4..]);
        self.set(off + crc_at, &digest.finalize().to_le_bytes());
    }

    fn seal_inode(&mut self, ino: u64) {
        let isize = usize::from(self.be16(104));
        self.seal(self.inode_off(ino), isize, 100);
    }

    fn open(&self) -> Result<Xfs<Self>, Error> {
        Xfs::open(self.clone(), self.base.len() as u64)
    }
}

impl BlockRead for Img {
    type Error = ();
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<(), ()> {
        self.budget = self.budget.checked_sub(1).ok_or(())?;
        let off = usize::try_from(off).map_err(|_| ())?;
        let end = off.checked_add(buf.len()).ok_or(())?;
        if end > self.base.len() {
            return Err(());
        }
        buf.copy_from_slice(&self.get(off, buf.len()));
        Ok(())
    }
}

fn ino_of(img: &Img, path: &[u8]) -> u64 {
    img.open().unwrap().resolve(Path::new(path)).unwrap().ino
}

fn token(e: &Error) -> &'static str {
    match e {
        Error::Inconsistent { token, .. } => token,
        Error::BadCrc { what, .. } => what,
        other => panic!("not an inconsistency: {other:?}"),
    }
}

/// `/boot/fragmented` keeps its extents in a B+tree: the inode holds a level-1
/// root over one leaf block.
fn bmbt_fixture() -> (Img, u64, usize) {
    let img = Img::new(modern());
    let ino = ino_of(&img, b"/boot/fragmented");
    let leaf = img.blocks_with(*b"BMA3");
    assert_eq!(leaf.len(), 1, "one bmap btree block in the fixture");
    (img, ino, leaf[0])
}

#[test]
fn bmap_btree_node_naming_itself_is_refused() {
    let (mut img, _, leaf) = bmbt_fixture();
    let bs = img.block_size();
    let maxrecs = (bs - 72) / 16;
    let me = img.fsbno(leaf);
    let mut node = img.get(leaf, bs);
    node[4..8].copy_from_slice(&[0, 1, (maxrecs >> 8) as u8, maxrecs as u8]);
    for i in 0..maxrecs {
        let at = 72 + maxrecs * 8 + i * 8;
        node[at..at + 8].copy_from_slice(&me.to_be_bytes());
    }
    img.set(leaf, &node);
    img.seal(leaf, bs, 64);

    // A walk that follows the loop reads blocks until the budget runs out and
    // reports an I/O error; a level check stops it at the first child.
    let mut fs = img.with_budget(100).open().unwrap();
    let err = fs
        .read_file(Path::new(b"/boot/fragmented"))
        .map(|_| ())
        .expect_err("refused");
    assert_eq!(token(&err), "bmbt_level", "{err:?}");
}

#[test]
fn bmap_btree_leaf_listed_twice_is_refused() {
    let (mut img, ino, leaf) = bmbt_fixture();
    let bs = img.block_size();
    let copy = img.block_off(img.ag_blocks() - 4);
    assert!(
        img.get(copy, bs).iter().all(|&b| b == 0),
        "spare block is free"
    );
    let original = img.get(leaf, bs);
    img.set(copy, &original);

    // The old leaf becomes a level-1 node naming the copy twice, under a root
    // raised to level 2.
    let maxrecs = (bs - 72) / 16;
    let mut node = img.get(leaf, bs);
    node[4..8].copy_from_slice(&[0, 1, 0, 2]);
    let at = 72 + maxrecs * 8;
    node[at..at + 8].copy_from_slice(&img.fsbno(copy).to_be_bytes());
    node[at + 8..at + 16].copy_from_slice(&img.fsbno(copy).to_be_bytes());
    img.set(leaf, &node);
    img.seal(leaf, bs, 64);
    let fork = img.inode_off(ino) + 176;
    img.set(fork, &[0, 2]);
    img.seal_inode(ino);

    let mut fs = img.open().unwrap();
    let err = fs
        .read_file(Path::new(b"/boot/fragmented"))
        .map(|_| ())
        .expect_err("refused");
    assert_eq!(token(&err), "bmbt_order", "{err:?}");
}

const REMOTE_TARGET_LEN: usize = 582;

#[test]
fn remote_symlink_reads_whole() {
    let mut fs = Img::new(dirblk8k()).open().unwrap();
    let target = fs.read_link(Path::new(b"/boot/remote.link")).unwrap();
    assert_eq!(target.len(), REMOTE_TARGET_LEN);
    assert!(target.starts_with(b"remote-symlink-target-"));
    assert!(target.ends_with(b"0007"));
}

#[test]
fn symlink_size_past_the_format_limit_is_refused() {
    // A symlink target is at most 1,024 bytes. The size field of a 582-byte
    // remote symlink is raised to 1 TiB and then to 1,025 bytes: both are
    // refused before the target is read.
    for size in [1u64 << 40, 1025] {
        let mut img = Img::new(dirblk8k());
        let ino = ino_of(&img, b"/boot/remote.link");
        img.set(img.inode_off(ino) + 56, &size.to_be_bytes());
        img.seal_inode(ino);
        let mut fs = img.open().unwrap();
        let err = fs
            .read_link(Path::new(b"/boot/remote.link"))
            .map(|_| ())
            .expect_err("refused");
        assert_eq!(token(&err), "symlink_too_long", "size {size}: {err:?}");
    }
}

/// Decode the inode's extent list, and write it back from `extents`.
fn extents_of(img: &Img, ino: u64) -> Vec<(u64, u64, u64)> {
    let at = img.inode_off(ino);
    let nextents = nextents_at(img, ino);
    (0..nextents)
        .map(|i| {
            let rec = img.get(at + 176 + i * 16, 16);
            let l0 = u64::from_be_bytes(rec[..8].try_into().unwrap());
            let l1 = u64::from_be_bytes(rec[8..].try_into().unwrap());
            (
                (l0 >> 9) & ((1 << 54) - 1),
                ((l0 & 0x1ff) << 43) | (l1 >> 21),
                l1 & ((1 << 21) - 1),
            )
        })
        .collect()
}

/// Where the inode keeps its extent count: the 64-bit field when the inode
/// carries the large-count flag, the 32-bit one otherwise.
fn nextents_at(img: &Img, ino: u64) -> usize {
    let at = img.inode_off(ino);
    let flags2 = u64::from_be_bytes(img.get(at + 120, 8).try_into().unwrap());
    if flags2 & (1 << 4) != 0 {
        u64::from_be_bytes(img.get(at + 24, 8).try_into().unwrap()) as usize
    } else {
        img.be32(at + 76) as usize
    }
}

fn set_extents(img: &mut Img, ino: u64, extents: &[(u64, u64, u64)]) {
    let at = img.inode_off(ino);
    let mut fork = Vec::new();
    for &(off, block, count) in extents {
        fork.extend_from_slice(&(off << 9 | block >> 43).to_be_bytes());
        fork.extend_from_slice(&(block << 21 | count).to_be_bytes());
    }
    img.set(at + 176, &fork);
    let flags2 = u64::from_be_bytes(img.get(at + 120, 8).try_into().unwrap());
    if flags2 & (1 << 4) != 0 {
        img.set(at + 24, &(extents.len() as u64).to_be_bytes());
    } else {
        img.set(at + 76, &(extents.len() as u32).to_be_bytes());
    }
    img.seal_inode(ino);
}

fn dir_names(fs: &mut Xfs<Img>, path: &[u8]) -> Result<Vec<String>, Error> {
    let mut names: Vec<String> = fs
        .read_dir(Path::new(path))?
        .into_iter()
        .map(|e| String::from_utf8(e.name).unwrap())
        .collect();
    names.sort();
    Ok(names)
}

fn expected_names() -> Vec<String> {
    (1..=400)
        .map(|i| format!("long-entry-name-padding-to-make-a-big-directory-{i:04}"))
        .collect()
}

/// `/d` has 8 KiB directory blocks of two fs-blocks. Move the second fs-block
/// of the first one to a free block, so the directory block is in two extents.
fn split_first_dir_block(img: &mut Img) -> u64 {
    let ino = ino_of(img, b"/d");
    let mut extents = extents_of(img, ino);
    let (off, block, count) = extents[0];
    assert_eq!(
        (off, count % 2),
        (0, 0),
        "first extent starts the directory"
    );
    let bs = img.block_size();
    let (moved_from, moved_to) = (img.block_off(block + 1), img.block_off(img.ag_blocks() - 4));
    assert!(
        img.get(moved_to, bs).iter().all(|&b| b == 0),
        "spare block is free"
    );
    let content = img.get(moved_from, bs);
    img.set(moved_to, &content);
    img.set(moved_from, &vec![0xAA; bs]);
    let moved_fsbno = img.fsbno(moved_to);
    extents[0] = (0, block, 1);
    extents.insert(1, (1, moved_fsbno, 1));
    if count > 2 {
        extents.insert(2, (2, block + 2, count - 2));
    }
    set_extents(img, ino, &extents);
    ino
}

#[test]
fn directory_with_8k_blocks_lists_every_name() {
    let mut fs = Img::new(dirblk8k()).open().unwrap();
    assert_eq!(dir_names(&mut fs, b"/d").unwrap(), expected_names());
}

#[test]
fn directory_block_split_across_extents_is_assembled() {
    // Linux splits a directory block over extents when free space is
    // fragmented, and reads it back by logical offset.
    let mut img = Img::new(dirblk8k());
    split_first_dir_block(&mut img);
    let mut fs = img.open().unwrap();
    assert_eq!(dir_names(&mut fs, b"/d").unwrap(), expected_names());
}

#[test]
fn directory_block_with_a_missing_half_is_refused() {
    let mut img = Img::new(dirblk8k());
    let ino = split_first_dir_block(&mut img);
    let mut extents = extents_of(&img, ino);
    extents.remove(1);
    set_extents(&mut img, ino, &extents);
    let mut fs = img.open().unwrap();
    let err = dir_names(&mut fs, b"/d").unwrap_err();
    assert_eq!(token(&err), "dir_block_partial", "{err:?}");
}

/// Change one byte that doesn't break the block's structure, and leave its
/// CRC stale.
fn flip(img: &mut Img, off: usize) {
    let byte = img.get(off, 1)[0];
    img.set(off, &[byte ^ 0x01]);
}

#[test]
fn directory_block_with_a_stale_crc_is_refused() {
    let mut img = Img::new(dirblk8k());
    let needle = b"long-entry-name-padding-to-make-a-big-directory-0007";
    let (block, at) = img
        .blocks_with(*b"XDD3")
        .into_iter()
        .find_map(|b| {
            let bytes = img.get(b, 8192);
            bytes
                .windows(needle.len())
                .position(|w| w == needle)
                .map(|p| (b, p))
        })
        .expect("a directory block holds the name");
    flip(&mut img, block + at + needle.len() - 1);
    let mut fs = img.open().unwrap();
    let err = dir_names(&mut fs, b"/d").unwrap_err();
    assert!(
        matches!(
            err,
            Error::BadCrc {
                what: "crc_dir",
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn bmap_btree_block_with_a_stale_crc_is_refused() {
    let (mut img, _, leaf) = bmbt_fixture();
    // The first record's unwritten flag: the file would read as zeros.
    flip(&mut img, leaf + 72);
    let mut fs = img.open().unwrap();
    let err = fs
        .read_file(Path::new(b"/boot/fragmented"))
        .map(|_| ())
        .expect_err("refused");
    assert!(
        matches!(
            err,
            Error::BadCrc {
                what: "crc_bmbt",
                ..
            }
        ),
        "{err:?}"
    );
}

fn symlink_block(img: &Img) -> usize {
    let blocks = img.blocks_with(*b"XSLM");
    assert_eq!(blocks.len(), 1, "one remote symlink block in the fixture");
    blocks[0]
}

#[test]
fn remote_symlink_block_with_a_stale_crc_is_refused() {
    let mut img = Img::new(dirblk8k());
    let block = symlink_block(&img);
    flip(&mut img, block + 56 + REMOTE_TARGET_LEN - 1);
    let mut fs = img.open().unwrap();
    let err = fs
        .read_link(Path::new(b"/boot/remote.link"))
        .map(|_| ())
        .expect_err("refused");
    assert!(
        matches!(
            err,
            Error::BadCrc {
                what: "crc_symlink",
                ..
            }
        ),
        "{err:?}"
    );
}

#[test]
fn remote_symlink_block_without_its_header_is_refused() {
    // On a v5 file system every remote block carries the header, so a block
    // without one is damage, not a v4-style raw target.
    let mut img = Img::new(dirblk8k());
    let block = symlink_block(&img);
    img.set(block, &[0, 0, 0, 0]);
    img.seal(block, img.block_size(), 12);
    let mut fs = img.open().unwrap();
    let err = fs
        .read_link(Path::new(b"/boot/remote.link"))
        .map(|_| ())
        .expect_err("refused");
    assert_eq!(token(&err), "symlink_bad_magic", "{err:?}");
}
