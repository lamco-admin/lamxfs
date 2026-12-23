//! Fuzz open + walk over a real filesystem with a few bytes changed.
//!
//! Raw-image targets seldom get past the superblock: a useful volume is 320 MiB
//! with its metadata spread over four AGs. This one starts from a committed
//! `mkfs.xfs` fixture instead, kept as its non-zero 4 KiB chunks, and applies
//! patches that land only on those chunks, so every mutation changes something
//! the reader parses. The fixtures bring the paths the raw targets can't reach:
//! a bmap btree fork, remote symlinks, node directories, 8 KiB directory
//! blocks, and dirty logs of several shapes.
//!
//! Input: byte 0 picks the fixture; the rest is patches of `u16` chunk index,
//! `u16` offset in the chunk, `u8` length and that many bytes. Empty patches
//! are the pristine fixture.
#![no_main]

use std::{collections::BTreeMap, io::Read, sync::OnceLock};

use libfuzzer_sys::fuzz_target;

use lamxfs::{BlockRead, EntryKind, Path, Xfs};

const CHUNK: usize = 4096;

struct Fixture {
    len: u64,
    chunks: BTreeMap<u64, Box<[u8; CHUNK]>>,
    order: Vec<u64>,
}

fn unpack(comp: &[u8]) -> Fixture {
    let mut dec = ruzstd::decoding::StreamingDecoder::new(comp).expect("zstd frame");
    let mut chunks = BTreeMap::new();
    let mut at = 0u64;
    loop {
        let mut buf = Box::new([0u8; CHUNK]);
        let mut got = 0;
        while got < CHUNK {
            match dec.read(&mut buf[got..]).expect("decompress") {
                0 => break,
                n => got += n,
            }
        }
        if got == 0 {
            break;
        }
        if buf.iter().any(|&b| b != 0) {
            chunks.insert(at, buf);
        }
        at += 1;
    }
    let order = chunks.keys().copied().collect();
    Fixture {
        len: at * CHUNK as u64,
        chunks,
        order,
    }
}

macro_rules! fixtures {
    ($($name:literal),*) => {
        const COUNT: usize = [$($name),*].len();
        fn fixture(i: usize) -> &'static Fixture {
            static CELLS: [OnceLock<Fixture>; COUNT] = [const { OnceLock::new() }; COUNT];
            let comps: [&[u8]; COUNT] = [$(include_bytes!(concat!("../../tests/fixtures/", $name, ".img.zst"))),*];
            CELLS[i].get_or_init(|| unpack(comps[i]))
        }
    };
}

fixtures!(
    "v5_modern",
    "v5_dirty_churn",
    "v5_dirty_log",
    "v5_dirty_wrapped",
    "v5_dirty_parent",
    "v5_dirblk8k",
    "v4_legacy",
    "v5_nrext64_upgraded",
    "v5_bs1k_symlinks"
);

struct Patched {
    base: &'static Fixture,
    patches: BTreeMap<u64, Box<[u8; CHUNK]>>,
}

impl BlockRead for Patched {
    type Error = ();
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<(), ()> {
        let end = off.checked_add(buf.len() as u64).ok_or(())?;
        if end > self.base.len {
            return Err(());
        }
        let mut pos = off;
        while pos < end {
            let (chunk, within) = (pos / CHUNK as u64, (pos % CHUNK as u64) as usize);
            let n = (CHUNK - within).min((end - pos) as usize);
            let dst = &mut buf[(pos - off) as usize..][..n];
            match self.patches.get(&chunk).or_else(|| self.base.chunks.get(&chunk)) {
                Some(data) => dst.copy_from_slice(&data[within..within + n]),
                None => dst.fill(0),
            }
            pos += n as u64;
        }
        Ok(())
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&pick, mut rest)) = data.split_first() else {
        return;
    };
    let base = fixture(usize::from(pick) % COUNT);
    let mut reader = Patched {
        base,
        patches: BTreeMap::new(),
    };
    while let [i0, i1, o0, o1, len, tail @ ..] = rest {
        let chunk = base.order[usize::from(u16::from_le_bytes([*i0, *i1])) % base.order.len()];
        let within = usize::from(u16::from_le_bytes([*o0, *o1])) % CHUNK;
        let n = usize::from(*len).min(tail.len()).min(CHUNK - within);
        let page = reader.patches.entry(chunk).or_insert_with(|| base.chunks[&chunk].clone());
        page[within..within + n].copy_from_slice(&tail[..n]);
        rest = &tail[n..];
    }

    let Ok(mut fs) = Xfs::open(reader, base.len) else {
        return;
    };
    let _ = (fs.uuid(), fs.label());
    walk(&mut fs, b"/", 0);
    for path in [
        &b"/boot/os-release"[..],
        b"/boot/bigfile",
        b"/boot/sparse",
        b"/boot/fragmented",
        b"/boot/remote.link",
    ] {
        let _ = fs.read_file(Path::new(path));
        let _ = fs.read_link(Path::new(path));
    }
});

fn walk(fs: &mut Xfs<Patched>, dir: &[u8], depth: u8) {
    let Ok(entries) = fs.read_dir(Path::new(dir)) else {
        return;
    };
    for e in entries.iter().take(48) {
        let mut path = dir.to_vec();
        if path.last() != Some(&b'/') {
            path.push(b'/');
        }
        path.extend_from_slice(&e.name);
        match e.kind {
            EntryKind::Directory if depth < 3 => walk(fs, &path, depth + 1),
            EntryKind::Directory => {}
            EntryKind::Symlink => {
                let _ = fs.read_link(Path::new(&path));
            }
            _ => {
                let _ = fs.read_file(Path::new(&path));
            }
        }
    }
}
