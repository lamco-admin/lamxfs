# lamxfs

[![Crates.io](https://img.shields.io/crates/v/lamxfs.svg)](https://crates.io/crates/lamxfs)
[![Docs.rs](https://docs.rs/lamxfs/badge.svg)](https://docs.rs/lamxfs)
[![CI](https://github.com/lamco-admin/lamxfs/actions/workflows/ci.yml/badge.svg)](https://github.com/lamco-admin/lamxfs/actions/workflows/ci.yml)
[![Website](https://img.shields.io/badge/website-lamco.ai-blue.svg)](https://lamco.ai/open-source/lamboot-filesystems/lamxfs/)

A `no_std`, read-only **XFS** filesystem reader for UEFI bootloaders and other
pre-OS contexts. Clean-room, memory-safe Rust (`#![forbid(unsafe_code)]`).

- **Website:** [lamxfs on lamco.ai](https://lamco.ai/open-source/lamboot-filesystems/lamxfs/), and [LamBoot](https://lamco.ai/products/lamboot/), the bootloader lamxfs was written for
- **Documentation:** [docs.rs/lamxfs](https://docs.rs/lamxfs) and the [LamBoot docs](https://lamco.ai/products/lamboot/docs/)
- **Repository:** [github.com/lamco-admin/lamxfs](https://github.com/lamco-admin/lamxfs)
- **Company:** [Lamco Development LLC](https://lamco.ai/)

`lamxfs` exists so a bootloader (LamBoot in particular) can read kernels,
initrds, and boot configuration directly from XFS `/boot` and `/` partitions —
the default on RHEL 9, Rocky 9, AlmaLinux 9, Oracle Linux 9, CentOS Stream, and
Amazon Linux — **without** a GPL UEFI filesystem driver (unsignable under
Microsoft Secure Boot), without `std`, and without the Linux kernel.

It is the XFS counterpart to `ext4-view` and the Lamco-authored `lambutter`
(btrfs), with a deliberately matching API so a consumer's filesystem adapter is
one-for-one across the read-only family.

## Scope

Read-only, single data device. There is no write path and no `BlockWrite`
trait — read-only **by construction**.

Supported on-disk layout (what stock `mkfs.xfs` produces, through xfsprogs 7.3):

| Feature | Status |
|---|---|
| XFS v5 (CRC, self-describing metadata) | ✅ (CRC32C verified on the superblock, inodes, log records, directory blocks, bmap btree blocks and remote symlinks; the allocation btrees and AG headers aren't read) |
| XFS v4 (legacy, no CRC) | ✅ on a cleanly unmounted filesystem. A v4 log that needs replay is refused (see below) |
| `NREXT64` (64-bit extent counts) | ✅ per inode, so a filesystem upgraded with `xfs_repair -c nrext64=1` reads correctly |
| Parent pointers, exchange-range (`mkfs.xfs` defaults in upstream xfsprogs 6.18 and in Fedora 44 and later) | ✅ |
| Metadata directory tree (`metadir`, the default in xfsprogs 7.3) | ✅ without a realtime section |
| Block sizes to 64 KiB, sector sizes to 32 KiB | ✅ |
| Sparse inodes, `ftype`, `finobt`, `bigtime`, `inobtcount`, `rmapbt` | ✅ (none changes where file data lives, and `bigtime` timestamps aren't surfaced) |
| Reflinks | ✅ read-pass-through (shared bytes read transparently) |
| `meta_uuid` | ✅ |
| Shortform / block / leaf / node directories | ✅ |
| Inline + remote (extent) symlinks | ✅ including a target split over two extents |
| Atomic-write, quota and `autofsck` settings | ✅ (they live outside the data path) |

Checked against what each distribution's own `mkfs.xfs` makes with no options:

| `features_incompat` | `features_ro_compat` | xfsprogs, and who ships it |
|---|---|---|
| 0x3 | 0x5 | 5.0 (RHEL 8 and rebuilds) |
| 0xb | 0x7 | 6.7 (SLES 15 SP7, Leap 15.6) |
| 0xb | 0xd | 6.1 (Debian 12), 6.4 (RHEL 9 family default, installer-made), 6.12 as built for Amazon Linux 2023 |
| 0xb | 0xf | 6.6 (Ubuntu 24.04) |
| 0x2b | 0xf | 6.12 to 6.19 (RHEL 10 family default, installer-made: nrext64 and rmapbt; Fedora 42 and 43, Debian 13 installer default: mkfs.xfs 6.13, incompat 0x2b; Ubuntu 26.04 installer default for XFS: mkfs.xfs 6.18 with nrext64 and rmapbt; SLES 16; openSUSE Leap 16 installer: mkfs.xfs 6.19 with the SUSE revert of parent pointers and exchange-range) |
| 0xeb | 0xf | 7.1 and 7.2 (Fedora 44 and 45, Debian testing; Arch with mkfs.xfs 7.2.1 defaults, which turn on parent pointers and exchange-range, clean and with unreplayed power-cut logs) |
| 0x1eb | 0xf | 7.3 (Arch, Tumbleweed, Alpine edge); mkfs.xfs 7.2.1 with `-m metadir=1` or quotas (Arch, clean and with an unreplayed log) |

No stock `mkfs.xfs` output from xfsprogs 5.0 to 7.3 is refused. Upstream xfsprogs
6.18 turned parent pointers and exchange-range on, and Debian, Ubuntu and SUSE
turned them back off, so which mask a new filesystem has depends on the
distribution. lamxfs reads both. Installers can pass options of their own to
`mkfs.xfs`, and none of those were examined.

A filesystem Linux didn't unmount cleanly (a power cut, a crash) still has
committed changes in its log. lamxfs replays a v5 log in memory as Linux does
at mount: It finds the log's head and tail, drops a torn last write the way
Linux does, and applies the committed buffer, inode and inode-chunk changes
over the blocks it reads. Nothing is written to the volume.

**A v4 filesystem whose log needs replay is refused** (`sb_dirty_log`), and so
is any v4 filesystem that wasn't unmounted cleanly, even one that was idle:
Linux runs recovery on those too, so there are changes to apply, and lamxfs
replays only v5 logs. Mount and unmount the filesystem once under Linux, which
replays the log and leaves it clean, and it reads. v4 is deprecated in Linux,
and `mkfs.xfs` makes v5 unless asked for `-m crc=0`.

Refused with a typed error (never mis-read):

| Token | What it means |
|---|---|
| `sb_dirty_log` | A log that can't be replayed: A v4 log, a bmap or exchange-range change the crash left unfinished, an unknown log item, a log feature it doesn't know, or a log corrupted before its last few records. Mount and unmount once under Linux |
| `sb_realtime_device` | A realtime volume (without a metadata directory tree) |
| `feat_rtgroups` | A realtime section divided into groups |
| `feat_zoned` | A zoned layout |
| `sb_external_log` | The log is on another device |
| `feat_needsrepair` | An `xfs_repair` that didn't finish: Run `xfs_repair`, since Linux won't mount it either |
| `feat_ascii_ci` | Names hash and compare case-insensitively (`-n version=ci`), and lamxfs compares them exactly |
| `feat_unknown_incompat` | An incompatible feature bit this version doesn't know. A new `mkfs.xfs` default would show up here, which is why the filesystems each new xfsprogs makes are checked |
| `sb_bad_geometry`, `sb_bad_crc`, `sb_bad_magic`, `sb_unsupported_version` | A superblock that doesn't describe an XFS filesystem it can read, including an `mkfs.xfs` that never finished |

Features that only a writer needs to honor are accepted without a look. XFS
defines a read-only-compatible feature as one an implementation may ignore
when it only reads, and the compatible and log-incompatible words only matter
to a writer or to log replay, so lamxfs doesn't consult
`features_compat` or `features_ro_compat` at all, and reads
`features_log_incompat` only to decide whether a log can be replayed. Every ro-compat feature through xfsprogs 7.3 (`finobt`,
`rmapbt`, `reflink`, `inobtcount`) leaves file data where it was.

## Installation

```sh
cargo add lamxfs
```

or in `Cargo.toml`:

```toml
[dependencies]
lamxfs = "0.1"
```

The crate is `no_std` with `alloc`. The `std` feature only adds an
`std::error::Error` impl for `Error`.

## Usage

```rust
use lamxfs::{Xfs, Path, BlockRead};

let mut fs = Xfs::open(reader, device_size_bytes)?;       // validates the superblock
let cfg = fs.read_file(Path::new(b"/boot/loader/entries/rocky.conf"))?;
let ino = fs.resolve(Path::new(b"/boot/vmlinuz-6.1.0"))?;
let mut buf = [0u8; 1 << 20];
let n = fs.read_file_at(&ino, 0, &mut buf)?;              // streaming (PE-loader path)
for e in fs.read_dir(Path::new(b"/boot"))? { /* … */ }
```

`read_file` caps its up-front allocation at `MAX_FILE_BYTES` (256 MiB): a hostile
inode can declare a huge `di_size` while occupying no extents, so the size field
is never trusted to drive an allocation. `read_file_at` streams into a
caller-sized buffer and is unaffected.

You implement `BlockRead` (one method, `read_at`) over your device — the same
shape as `lambutter::BlockRead`.

## Safety & hardening

`#![forbid(unsafe_code)]`. Every on-disk count, offset, and shift is bounds- and
range-checked before use, so malformed or hostile media yields a typed error
rather than a panic, out-of-bounds read, or denial-of-boot allocation. Validated
by fuzzing (`cargo +nightly fuzz run fuzz_open` / `fuzz_walk` / `fuzz_replay` / `fuzz_fixture`).

## Testing

- **Layer A** — synthetic-byte unit tests for each parser (`cargo test`).
- **Layer B** — oracle tests against real `mkfs.xfs` images (v5 with and
  without NREXT64, v4 legacy, stock xfsprogs 7.1 and 7.3 defaults, metadir, 64 KiB
  blocks, 8 KiB sectors, 1 KiB blocks with remote symlinks of up to 1,023 bytes
  in one extent and split over two, an NREXT64-upgraded filesystem, a wrapped
  log): every file is verified against its SHA-256, and realtime and zoned
  images and a dirty v4 log must be refused. Seven images shut down with their
  log dirty (a power cut after a sync, an idle power cut, a kernel update, a
  metadata-heavy workload, a log wrapped past the ring's end, a torn last
  record, parent pointers and exchange-range) must read back as the whole tree
  Linux shows after replaying each one (`tests/oracle.rs`; regenerate with
  `tests/fixtures/regenerate.sh`). A further test reads whole directories of
  larger images, including crash images from a Linux 7.3 guest and default
  images from every distribution's `mkfs.xfs`, and compares each against the
  tree Linux shows; see `tests/fixtures/README.md`.
- **Real installations** — `tests/real_images.rs` reads large images and
  compares every directory, file and symlink with the tree Linux shows. Point
  `LAMXFS_REAL_IMAGES` at a folder of images (each `NAME.img` with a `NAME.ref` listing the tree
  Linux shows) and run `cargo test --release --test real_images -- --nocapture`.
  The images were made by the installers of Rocky Linux 9.9 and 10.3, Ubuntu
  26.04.1, openSUSE Leap 16.1 and Debian 13.8, and by `mkfs.xfs` 7.2.1 on Arch
  with parent pointers, exchange-range and a metadata directory tree, some of
  them copied with an unreplayed log. They're too large to ship, so the test
  skips when the variable isn't set.
- **Weekly mkfs check** — `.github/workflows/mkfs-defaults.yml` runs every
  Monday, and on a pull request that changes the reader or the check. On the newest `mkfs.xfs` of Fedora,
  Arch, Tumbleweed, Debian, Ubuntu and Alpine it makes a default filesystem,
  fills it with `mkfs.xfs -p` (`tests/mkfs-defaults/make-default-image.sh`), and fails if lamxfs refuses it or reads a
  different tree. xfsprogs changed its defaults twice in eleven months, and a
  new default feature bit that lamxfs doesn't know would refuse every new
  filesystem from that release. The check doesn't cover an xfsprogs release no
  distribution has packaged, anything a kernel writes, or options an installer
  passes.
- **Layer C** — `cargo fuzz` targets over arbitrary and seed-mutated volumes,
  over logs replayed on a synthetic volume (`fuzz_replay`), and over the
  committed filesystems with patches that land on the blocks the reader parses
  (`fuzz_fixture`). CI runs each target for a minute on every pull request and
  weekly, and denies `unwrap`, `expect`, `panic!`, `todo!` and `unreachable!`
  in library code.

## Contributing

Issues and pull requests are welcome at
[github.com/lamco-admin/lamxfs](https://github.com/lamco-admin/lamxfs). A
change to the read path should come with a fixture: `tests/fixtures/README.md`
explains how the images are built. A change that touches how a filesystem is
recognized should also pass `tests/real_images.rs` over default images from the
distributions' `mkfs.xfs`, which `tests/mkfs-defaults/make-default-image.sh`
makes in a container. A fuzz crash goes in as a fixture or a unit test along
with its fix. CI also needs `cargo fmt --check`, clippy with `-D warnings`
and no panic sites in library code to pass.

## License

MIT OR Apache-2.0, copyright Lamco Development LLC. Clean-room from the public
XFS on-disk format; see `NOTICE`.
