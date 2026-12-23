//! Reads real filesystems, written and populated by Linux, and compares what
//! lamxfs shows with the tree Linux showed for the same image.
//!
//! The images are large, so they aren't committed. Point `LAMXFS_REAL_IMAGES` at
//! a directory (or several, separated as in `PATH`) of `NAME.img` files, each with a `NAME.ref` (the tree of a
//! filesystem Linux mounted) or `NAME.qref` (the tree Linux recovered from a
//! crashed one, or `NAME_rec.qref` for a crashed image whose recovered copy
//! Linux read), and the test reports four counts: exact, refused as designed,
//! false refusals (lamxfs refuses what Linux reads) and misreads (lamxfs reads
//! something different). Both of the last two must be zero. Without the
//! variable the test says it skipped.
//!
//! A file over the whole-file read cap is compared by its windowed read alone.
//! Lines of a reference that start with `#` are comments. A reference line is `d PATH`, `f PATH SIZE SHA256`, `l PATH TARGET` or
//! `o PATH`, with `D PATH COUNT SHA256` for a directory over 2,500 entries, whose
//! listing is compared by a digest of all names plus the first and last three
//! entries read in full.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::PathBuf,
};

use lamxfs::{BlockRead, EntryKind, Path, Xfs};
use sha2::{Digest, Sha256};

struct FileReader(File);

impl BlockRead for FileReader {
    type Error = ();
    fn read_at(&mut self, off: u64, buf: &mut [u8]) -> Result<(), ()> {
        self.0.seek(SeekFrom::Start(off)).map_err(|_| ())?;
        self.0.read_exact(buf).map_err(|_| ())
    }
}

/// Images that must be refused, and with which token.
const REFUSED: &[(&str, &str)] = &[
    ("d_v4_busy", "sb_dirty_log"),
    ("d_v4_idle", "sb_dirty_log"),
    ("d_v4_idle256", "sb_dirty_log"),
    ("x_rtext", "feat_rtgroups"),
    ("x_rtv5", "sb_realtime_device"),
    ("x_zoned", "feat_zoned"),
    ("x_extlog", "sb_external_log"),
];

fn hex(data: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(data).iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn escape(name: &[u8]) -> String {
    use std::fmt::Write as _;
    name.iter().fold(String::new(), |mut s, &b| {
        if (0x20..0x7f).contains(&b) && b != b'\\' {
            s.push(b as char);
        } else {
            let _ = write!(s, "\\x{b:02x}");
        }
        s
    })
}

fn walk(fs: &mut Xfs<FileReader>, dir: &[u8], out: &mut Vec<String>) {
    let mut entries = match fs.read_dir(Path::new(dir)) {
        Ok(e) => e,
        Err(e) => {
            out.push(format!("d {} ERR {}", escape(dir), e.token()));
            return;
        }
    };
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    if entries.len() > 2500 {
        let mut digest = Sha256::new();
        for e in &entries {
            digest.update(&e.name);
            digest.update(b"\n");
        }
        out.push(format!(
            "D {} {} {}",
            escape(dir),
            entries.len(),
            hex_of(digest)
        ));
        let n = entries.len();
        entries = entries
            .into_iter()
            .enumerate()
            .filter(|(i, _)| *i < 3 || i + 3 >= n)
            .map(|(_, e)| e)
            .collect();
    }
    for entry in entries {
        let mut path = dir.to_vec();
        if path != b"/" {
            path.push(b'/');
        }
        path.extend_from_slice(&entry.name);
        let shown = escape(&path);
        let p = Path::new(&path);
        let ino = match fs.resolve(p) {
            Ok(i) => i,
            Err(e) => {
                out.push(format!("? {shown} ERR resolve {}", e.token()));
                continue;
            }
        };
        match entry.kind {
            EntryKind::Directory => {
                out.push(format!("d {shown}"));
                walk(fs, &path, out);
            }
            EntryKind::Regular => out.push(regular_line(fs, p, ino, &shown)),
            EntryKind::Symlink => out.push(match fs.read_link(p) {
                Ok(t) => format!("l {shown} {}", escape(&t)),
                Err(e) => format!("l {shown} ERR {}", e.token()),
            }),
            EntryKind::Other => out.push(format!("o {shown}")),
        }
    }
}

fn hex_of(digest: Sha256) -> String {
    use std::fmt::Write as _;
    digest.finalize().iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

/// A file is read whole and again in 1 MiB windows, and the two must agree.
fn regular_line(fs: &mut Xfs<FileReader>, p: Path<'_>, ino: lamxfs::Inode, shown: &str) -> String {
    let size = fs.metadata(&ino).map_or(u64::MAX, |m| m.size());
    let mut windows = Sha256::new();
    let mut off = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    while let Ok(n) = fs.read_file_at(&ino, off, &mut buf) {
        if n == 0 {
            break;
        }
        windows.update(&buf[..n]);
        off += n as u64;
    }
    let windowed = hex_of(windows);
    // A file past the whole-file cap is read only in windows, the way a
    // bootloader streams a kernel, so the windows are all there is to compare.
    let data = match fs.read_file(p) {
        Ok(d) => d,
        Err(lamxfs::Error::FileTooLarge { .. }) if off == size => {
            return format!("f {shown} {size} {windowed}");
        }
        Err(e) => return format!("f {shown} {size} ERR {}", e.token()),
    };
    let whole = hex(&data);
    let flag = if windowed == whole && off == data.len() as u64 {
        ""
    } else {
        " MISMATCH"
    };
    format!("f {shown} {} {whole}{flag}", data.len())
}

enum Outcome {
    Exact,
    FalseRefusal(String),
    Misread(String),
}

fn compare(image: &PathBuf, reference: &PathBuf) -> Outcome {
    let file = File::open(image).expect("open image");
    let len = file.metadata().expect("stat image").len();
    let mut fs = match Xfs::open(FileReader(file), len) {
        Ok(fs) => fs,
        Err(e) => return Outcome::FalseRefusal(format!("open refused: {}", e.token())),
    };
    let mut got = Vec::new();
    walk(&mut fs, b"/", &mut got);
    got.sort();
    let mut want: Vec<String> = std::fs::read_to_string(reference)
        .expect("read reference")
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(str::to_owned)
        .collect();
    want.sort();
    let refused = |line: &&String| line.contains(" ERR ");
    if let Some(line) = got.iter().find(refused) {
        if !want.contains(line) {
            return Outcome::FalseRefusal(line.clone());
        }
    }
    if let Some(line) = got.iter().find(|l| l.ends_with(" MISMATCH")) {
        return Outcome::Misread(line.clone());
    }
    let missing = want.iter().find(|l| !got.contains(l));
    let extra = got.iter().find(|l| !want.contains(l));
    match (missing, extra) {
        (None, None) => Outcome::Exact,
        (m, e) => Outcome::Misread(format!("want {m:?}, got {e:?}")),
    }
}

#[test]
fn real_images_match_what_linux_shows() {
    let Some(dir) = std::env::var_os("LAMXFS_REAL_IMAGES") else {
        eprintln!("skipped: LAMXFS_REAL_IMAGES isn't set");
        return;
    };
    let mut found: Vec<(PathBuf, String)> = Vec::new();
    for dir in std::env::split_paths(&dir) {
        for entry in std::fs::read_dir(&dir).expect("read LAMXFS_REAL_IMAGES") {
            let name = entry.expect("directory entry").file_name();
            if let Some(name) = name.to_str().and_then(|n| n.strip_suffix(".img")) {
                found.push((dir.clone(), name.to_owned()));
            }
        }
    }
    found.sort_by(|a, b| a.1.cmp(&b.1));

    let (mut exact, mut refused, mut unbuilt) = (0, 0, 0);
    let (mut false_refusals, mut misreads) = (Vec::new(), Vec::new());
    for (dir, name) in &found {
        let image = dir.join(format!("{name}.img"));
        if let Some(&(_, token)) = REFUSED.iter().find(|(n, _)| n == name) {
            let file = File::open(&image).expect("open image");
            let len = file.metadata().expect("stat image").len();
            match Xfs::open(FileReader(file), len) {
                Err(e) if e.token() == token => refused += 1,
                Err(e) => misreads.push(format!("{name}: refused as {}, want {token}", e.token())),
                Ok(_) => misreads.push(format!("{name}: opened, want {token}")),
            }
            continue;
        }
        // A crashed image's tree is the one Linux showed for its recovered
        // copy, which a `_rec` image and its `.qref` hold.
        // Images written by `mkfs -p` from one tree share that tree's reference.
        let shared = match name.get(..2) {
            Some("p_") => "stage.ref",
            Some("t_") => "stage2.ref",
            _ => "none.ref",
        };
        let reference = ["ref", "qref", "rec", "shared"]
            .iter()
            .map(|ext| match *ext {
                "rec" => dir.join(format!("{name}_rec.qref")),
                "shared" => dir.join(shared),
                ext => dir.join(format!("{name}.{ext}")),
            })
            .find(|p| p.metadata().is_ok_and(|m| m.len() > 0));
        let Some(reference) = reference else { continue };
        // An image whose mkfs didn't finish has no superblock to read.
        let mut magic = [0u8; 4];
        let written = File::open(&image).and_then(|mut f| f.read_exact(&mut magic));
        if written.is_err() || &magic != b"XFSB" {
            unbuilt += 1;
            continue;
        }
        match compare(&image, &reference) {
            Outcome::Exact => exact += 1,
            Outcome::FalseRefusal(what) => false_refusals.push(format!("{name}: {what}")),
            Outcome::Misread(what) => misreads.push(format!("{name}: {what}")),
        }
    }
    eprintln!(
        "real images: {exact} exact, {refused} refused as designed, {} false refusals, {} misreads ({unbuilt} not built, skipped)",
        false_refusals.len(),
        misreads.len()
    );
    for line in false_refusals.iter().chain(&misreads) {
        eprintln!("  {line}");
    }
    assert!(false_refusals.is_empty() && misreads.is_empty());
    assert!(exact > 0, "no image with a reference in LAMXFS_REAL_IMAGES");
}
