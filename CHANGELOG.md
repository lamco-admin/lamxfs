# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.4] - 2026-12-23

### Fixed

- **A crafted log can no longer exhaust memory at open.** Each log record had
  to end inside the tail-to-head span, which a record that runs past the end
  of the ring and wraps back over earlier blocks satisfies, so a chain could
  revisit itself and keep up to 256 KiB per visit until the record count
  passed the ring size (tens of GiB on a default log). A record must now end
  past where it starts, so the chain stops where it turns back and the
  records held stay inside the 128 MiB live-log bound. Affects 0.1.2 and
  0.1.3, the versions that read the log.
- **A crafted bmap btree can no longer loop or exhaust memory.** The walk
  never checked that a node's children sit one level below it, so a node
  naming itself was followed until the node limit, which took about 196 MiB of heap and
  256 MiB of reads with 4 KiB blocks and passed 1.5 GiB with 64 KiB blocks. Each
  block must now declare the level its parent expects, the root must have a
  level below it, and extents must come out in increasing offset order, which
  also stops a leaf that two nodes both name. Affects every 0.1.x release.
- **`read_link` no longer sizes its buffer from the inode.** The target length
  came straight from `di_size`, so a short remote symlink declaring 1 TiB
  reserved 256 MiB before reading a block. A symlink target is at most 1,024
  bytes, and a larger size is now refused as `symlink_too_long` rather than
  truncated, since a cut-off target names a different path. Affects every
  0.1.x release.
- **A directory block split over several extents is read.** With directory
  blocks larger than the file system block (`-n size=`, or 1 KiB blocks), Linux
  puts one block in several extents when free space is fragmented. lamxfs read
  a whole block from where one extent starts, so such a directory failed with
  `dir_entry_oob` and no path through it resolved. Blocks are now assembled by
  logical offset, and a block that is only partly mapped is refused as
  `dir_block_partial`. A kernel-made image with 64 KiB directory blocks and
  3,000 names in a fragmented directory failed in every 0.1.x release and now
  lists every name.
- **Directory, bmap btree and remote symlink CRCs are verified.** The
  README said v5 CRCs were verified, but only the superblock, inodes and log
  records were. One changed byte in a directory entry name, with the block's
  CRC left stale, listed the entry under the new name, where Linux reports
  that the structure needs cleaning. These blocks are now refused as
  `BadCrc` with `crc_dir`, `crc_bmbt` or `crc_symlink`. A remote symlink's CRC
  covers its whole extent, header and target bytes across every block of it,
  so a byte changed in the second block of a two-block symlink is caught and
  a valid long symlink (over 968 bytes with 1 KiB blocks) still reads. When free
  space is fragmented Linux splits a target over two extents, each with its
  own header and CRC, and that reads too. A v5 remote symlink extent without
  its header is refused as `symlink_bad_magic` instead of read as raw bytes,
  and an extent longer than any target needs as `symlink_bad_extent`. Owner,
  block number and UUID fields aren't compared. Affects every 0.1.x release.

### Added

- **Refusals name the layout.** A filesystem lamxfs can't read now says why in
  its `UnsupportedFeature` token: `feat_rtgroups` (a realtime section divided
  into groups), `feat_zoned` (a zoned layout) and `feat_needsrepair` (an
  `xfs_repair` that didn't finish, which Linux refuses to mount too). The error
  type is unchanged, and the tokens are strings like `feat_ascii_ci`.

### Changed

- **Three refusals report a different token.** A filesystem with realtime
  groups was `sb_realtime_device` and is now `feat_rtgroups`. A zoned one was
  `sb_realtime_device` (or `feat_unknown_incompat` when only the zoned
  incompat bit was set) and is now `feat_zoned`. A filesystem with
  `NEEDSREPAIR` set was `BadSuperblock` with `sb_dirty_log` and is now
  `UnsupportedFeature("feat_needsrepair")`, since an unfinished repair isn't a
  log to replay. A caller that matched those tokens needs the new ones. A
  realtime volume on a filesystem without a metadata directory tree is still
  `sb_realtime_device`.

- **The README says what is refused and what was checked.** The refusal list no
  longer names per-file encryption, which XFS doesn't have. It says plainly
  that a v4 filesystem whose log needs replay, which includes one that was
  idle at the power cut, is refused, and that mounting and unmounting it once
  under Linux fixes that. It lists each refusal token, why a reader that never
  writes may skip read-only-compatible features, and the feature masks
  (0x3, 0xb, 0x2b, 0xeb and 0x1eb) that stock `mkfs.xfs` from xfsprogs 5.0 to
  7.3 produces, all of which read.

### Testing

- The fuzz targets gained `fuzz_fixture`, which patches the committed
  filesystems on the blocks the reader parses, and CI runs every target for a
  minute on each pull request and weekly. CI also denies `unwrap`, `expect`,
  `panic!`, `todo!` and `unreachable!` in library code.
- A weekly workflow builds a default filesystem with the newest `mkfs.xfs` of
  Fedora, Arch, Tumbleweed, Debian, Ubuntu and Alpine, fills it, and fails if
  lamxfs refuses or misreads it, so a changed mkfs default shows up before a
  user's new install does. It doesn't cover an xfsprogs release no
  distribution has packaged, anything a kernel writes, or options an installer
  passes.
- `tests/real_images.rs` compares lamxfs against Linux's view of large real
  images when `LAMXFS_REAL_IMAGES` names them. A Rocky Linux 9.9 installation's
  `/boot` and root filesystems, a Rocky Linux 10.3 installation's, an Ubuntu 26.04.1
  installation's, an openSUSE Leap 16.1 installation's, and a Debian 13.8
  installation's, made by the installers' own `mkfs.xfs` calls, read
  identically. So do twelve images from an Arch session with `mkfs.xfs` 7.2.1
  (parent pointers, exchange-range and metadir variants). Eight were cleanly
  unmounted or replayed by Linux, and four were copied with an unreplayed log,
  where lamxfs's replay equals what Linux shows after its own.

## [0.1.3] - 2026-10-15

### Fixed

- **ascii-ci filesystems opened.** `mkfs.xfs -n version=ci` (deprecated, but
  xfsprogs 6.13 still builds it) hashes and compares directory names
  case-insensitively for ASCII, and lamxfs looks names up exactly, so a name
  with capitals could look missing. Such a filesystem (v4 or v5) is refused
  as `UnsupportedFeature("feat_ascii_ci")`. Two refusal fixtures; 0.1.2
  opened the filesystem.

### Testing

- A unit test pins that the ZONED and ZONE_GAPS incompat bits are each refused
  on their own; real zoned filesystems are also refused for their realtime
  section (`v5_zoned_reject`).

## [0.1.2] - 2026-10-15

### Added

- A v5 log that still holds committed changes is replayed in memory, so a
  filesystem Linux didn't unmount cleanly reads the way Linux shows it after
  mounting. 0.1.1 refused every such filesystem with `sb_dirty_log`, including
  the common case of a `/boot` that was idle when the power went, whose log
  holds nothing but the superblock updates Linux writes while idle. Replay
  finds the head and tail, drops a torn last write as Linux does, and applies
  the committed buffer, inode and inode-chunk changes over the blocks it
  reads. Nothing is written to the volume, and replay holds at most 128 MiB of
  log and 128 MiB of changed blocks.

### Changed

- `sb_dirty_log` now means the log can't be replayed: A v4 log, a bmap or
  exchange-range change the crash left unfinished (Linux completes those after
  replay), an unknown log item or log feature, a log written by a big-endian
  host, or a log corrupted further back than its last eight records.

## [0.1.1] - 2026-10-14

### Fixed

- Filesystems made by `mkfs.xfs` from xfsprogs 6.18 on (Fedora 44, Ubuntu
  26.04, openSUSE Tumbleweed, Arch, Debian 14) were refused with
  `feat_unknown_incompat`, because parent pointers and exchange-range became
  mkfs defaults. Both are accepted now, and so is the metadata directory tree
  (`metadir`) when there's no realtime section.
- Extent counts are read per inode. `xfs_repair -c nrext64=1` sets the
  superblock bit but leaves existing inodes on 32-bit counts, and 0.1.0 read
  those files as zeros.
- A log that still needs replay is refused with `sb_dirty_log`. 0.1.0 never
  looked at the log, so it read such a filesystem stale.
- 64 KiB blocks of 512-byte inodes were refused with `sb_bad_geometry`.
- Superblock sectors larger than 4 KiB failed the v5 CRC check with
  `sb_bad_crc`.
- A block or inode pointer outside the filesystem's allocation groups could
  overflow the byte-offset arithmetic, a panic wherever overflow checks are on
  (found by `fuzz_walk`). Such a pointer now fails its read.

### Changed

- Superblock geometry is checked the way the kernel checks it. Sector size and
  log, inode size and log, and inodes per block must agree.
- An inode that claims 64-bit extent counts on a filesystem without the
  feature is refused with `inode_nrext64_unsupported`, as the kernel's inode
  verifier refuses it.
- Dev-dependencies move to `sha2` 0.11 and `ruzstd` 0.9.1, which carries the
  fix for RUSTSEC-2026-0344. `ruzstd` only decompresses the test fixtures.
- `LICENSE-APACHE` now carries the full license text, the package description
  names Lamco Development LLC, and the README gains website, documentation
  and install links.

### Added

- Fixtures for stock xfsprogs 7.1.1, metadir, 64 KiB blocks, 8 KiB sectors, an
  NREXT64-upgraded filesystem and a wrapped clean log, plus a dirty log and
  realtime-group and zoned images that must be refused.
- CI also runs weekly, so new toolchain lints and advisories surface without a
  push.

## [0.1.0] - 2026-06-05

### Added

- Clean-room `no_std` read-only XFS reader, complete for the RHEL-family `/boot`
  and `/` feature set:
  - Superblock parse + validation with v5 CRC32C; rejects realtime device,
    external/in-progress log, unknown incompat features.
  - v4 (legacy, no-CRC) and v5 (self-describing) layouts; `NREXT64`, sparse
    inodes, `ftype`, `meta_uuid`, `bigtime`, reflink read-pass-through.
  - Inode read-by-number (arithmetic AG location), data-fork dispatch
    (local/extents/btree), 16-byte packed extent decode + BMBT B+tree walk.
  - File reads with sparse-hole / unwritten-extent zero-fill; shortform / block
    / leaf / node directory enumeration; inline + remote (extent) symlinks;
    path resolution.
  - Public `Xfs<R>` API mirroring `lambutter::Btrfs`
    (`open`/`uuid`/`label`/`resolve`/`metadata`/`read_file`/`read_file_at`/
    `read_link`/`read_dir`); `MAX_FILE_BYTES` read cap; advisory `read_dir`.
  - `#![forbid(unsafe_code)]`; every on-disk count/offset/shift bounds- and
    range-checked.
- Tests: Layer-A unit tests per parser; Layer-B oracle tests against real
  `mkfs.xfs` images (v5+NREXT64, v5 without NREXT64, v4 legacy) verifying every
  file's kernel-produced SHA-256; `cargo fuzz` targets (`fuzz_open`,
  `fuzz_walk`).
