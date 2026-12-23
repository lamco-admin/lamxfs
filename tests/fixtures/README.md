# Test fixtures

Real XFS filesystem images produced by `mkfs.xfs` (xfsprogs), committed as
zstd-compressed `.img.zst` and decompressed in-memory by `tests/oracle.rs`.

| Fixture | Made with | Exercises |
|---|---|---|
| `v5_modern.img.zst` | defaults (xfsprogs 6.13) | v5 + CRC + `NREXT64` + sparse inodes + `ftype` |
| `v5_nonrext64.img.zst` | `-i nrext64=0` | v5 with 32-bit extent counts (offset-76 path) |
| `v4_legacy.img.zst` | `-m crc=0` | v4 legacy: no CRC, 100-byte inode core |
| `v5_lts618.img.zst` | defaults (xfsprogs 7.1.1) | stock mkfs since 6.18: parent pointers + exchange-range, `features_incompat` 0xeb |
| `v5_metadir.img.zst` | `-m metadir=1`, populated by `-p` | metadata directory tree |
| `v5_bs64k.img.zst` | `-b size=65536 -d agcount=2` | 64 KiB blocks, inopblog 7 |
| `v5_sect8k.img.zst` | `-s size=8192 -b size=8192`, populated by `-p` | an 8 KiB superblock sector under the v5 CRC |
| `v5_dirblk8k.img.zst` | `-n size=8192`, populated by `-p` | 8 KiB directory blocks (two fs-blocks each), a 400-name directory spanning several, a 582-byte remote symlink; the hardening tests patch it |
| `v5_nrext64_upgraded.img.zst` | `-i nrext64=0`, then `xfs_repair -c nrext64=1`, then one more file | inodes with 32-bit and 64-bit extent counts on one filesystem |
| `v5_wrapped_log.img.zst` | a 3075-block log, churned past its end | a clean log whose head sits mid-ring in cycle 2 |
| `v5_dirty_log.img.zst` | defaults, synced, one more file, shut down without a log flush | replay brings the synced files back and loses the later file |
| `v5_dirty_churn.img.zst` | defaults, a metadata-heavy workload, shut down after a log flush | replay of new inode chunks, a node directory, freed and reused blocks, attribute forks, a reflink, a btree fork |
| `v5_dirty_idle.img.zst` | defaults, one synced write, idle 120 s, shut down without a flush | the idle power cut, whose log holds only the superblock updates Linux logs while idle |
| `v5_dirty_kernel_update.img.zst` | defaults, a 14 MiB and a 40 MiB file and a boot entry synced, shut down at once | a kernel update whose metadata is only in the log |
| `v5_dirty_wrapped.img.zst` | a 3075-block log churned until the live part crosses the ring's end | replay across the wrap |
| `v5_dirty_torn.img.zst` | the churn workload, then one byte of the last record flipped | a torn last write: Linux drops that record and the commit in it |
| `v5_dirty_parent.img.zst` | defaults (xfsprogs 7.1.1), the churn workload and an exchange-range | parent pointers and exchange-range in a dirty log |
| `v5_bs1k_symlinks.img.zst` | `-b size=1024 -m finobt=0,reflink=0`, filled so every free block is a one-block hole, then symlinks of 968 to 1,023 bytes (`split_symlinks.py`) | a remote symlink's CRC covers its whole extent: five links made first, one extent each, and twenty made last, 19 of them split by Linux over two extents, read back as the kernel returns them |
| `v5_default_7_3_tiny.img.zst` | stock xfsprogs 7.3.0 (Arch Linux package) defaults, 1 GiB, populated by `-p` with a seven-entry tree | `features_incompat` 0x1eb, metadir on by default, a root directory that stays in the inode with an attribute fork after it |
| `v5_default_7_1_tiny.img.zst` | stock xfsprogs 7.1.1 (Fedora 44 package) defaults, the same tree | `features_incompat` 0xeb, the same short root directory |
| `v4_dirty_log.img.zst` | `-m crc=0`, shut down after a log flush | must be refused with `sb_dirty_log` (v5 only replays) |
| `v5_rtgroups_reject.img.zst` | `-m metadir=1 -r rtdev=...`, first 64 KiB | must be refused with `sb_realtime_device` |
| `v5_zoned_reject.img.zst` | `-r zoned=1,rgcount=8` (xfsprogs 7.1.1), first 64 KiB | must be refused with `sb_realtime_device` |

Each populated image carries the same tree: `/boot` with a kernel-named file,
an `os-release`, a BLS entry under `loader/entries/`, a 2 MiB multi-block file,
a **sparse** file (data, a 4 MiB hole, data), a 40-extent file, an inline
symlink, a long (remote extent) symlink, and a 200-entry subdirectory.

The Linux XFS driver wrote the files in every image except `v5_metadir` and
`v5_sect8k`. The build host's kernel (6.12) can't mount those two (metadir needs
6.13, and a sector larger than the page needs 6.15), so `mkfs.xfs -p` wrote
them through libxfs instead. The reject images keep only their first 64 KiB,
since the reader refuses them from the superblock.

`MANIFEST` holds `fixture|path|sha256` for the content-verified files, plus a
comment per image recording its features and anything else worth knowing.

Each v5 dirty-log image has a `.tree` beside it: Every entry Linux shows after
replaying the image's log, taken by mounting a copy (the image itself keeps its
dirty log). Lines are `d PATH`, `f PATH SIZE SHA256`, `l PATH TARGET` and
`o PATH` (devices, FIFOs, sockets), sorted by path, and the test walks the
replayed filesystem into the same form. The dirty images are built by shutting
the filesystem down with `xfs_io -x -c shutdown` (with `-f` when the log should
hold every finished transaction), which the script only runs on a loop-mounted
XFS.

The two tiny default-mkfs images aren't rebuilt by `regenerate.sh`: They were
made once with each distribution's own `mkfs.xfs` in a container, and their
`.tree` is the tree given to `-p`.

## Real images outside the repository

Images from other mkfs versions, the kernel 7.3 crash images and a few
thousand-entry trees run to tens of megabytes each, so they aren't committed.
`tests/real_images.rs` reads them when `LAMXFS_REAL_IMAGES` names a directory
(or several, separated like `PATH`) of `NAME.img` files, each next to a
`NAME.ref` or `NAME.qref` tree that Linux produced for it, and reports exact
reads, designed refusals, false refusals and misreads. Without the variable it
says it skipped.

```sh
LAMXFS_REAL_IMAGES=/path/to/images cargo test --release --test real_images -- --nocapture
```

### Installer-made images

A Rocky Linux 9.9 install (Anaconda ran `mkfs.xfs -f` with no options, xfsprogs
6.4.0) gave a 1 GiB `/boot` and a 17.6 GB root, both v5 with
`features_incompat` 0xb and `features_ro_compat` 0xd, 4 KiB blocks, 512-byte
inodes and four AGs, captured after `fsfreeze` so their logs are clean. Read
through `tests/real_images.rs` against what Linux 6.12 shows for a read-only
loop mount, both match exactly: `/boot` has 14 files, 5 directories and 1
symlink, and the root has 26,886 files (the largest 51 MB), 5,285 directories
and 6,191 symlinks, the largest directory 2,215 entries and names that include
backslashes. Every file is compared by size and SHA-256, whole and in 1 MiB
windows. A Rocky Linux 10.3 install (plain `mkfs.xfs -f`, xfsprogs 6.16.0) gave a
2 GiB `/boot` and a 16.5 GB root, `features_incompat` 0x2b and
`features_ro_compat` 0xf (`nrext64` and `rmapbt` on, no parent pointers,
exchange-range or metadir), also captured clean. Both read exactly: `/boot`
has 15 files and 5 directories (the largest file 70 MB), and the root has
26,918 files, 5,258 directories and 6,396 symlinks, the largest directory
again 2,215 entries. Nothing in either image falls outside the feature masks
listed in the README. An Ubuntu 26.04.1 install (curtin ran `mkfs.xfs -f -m
uuid=...`, xfsprogs 6.18.0) gave a 1 GiB `/boot` and a 19.3 GB root with the same
0x2b and 0xf masks; the preset UUID is an ordinary superblock UUID, with
`meta_uuid` unset. Both read exactly: `/boot` has 317 files, 5 directories
and 4 symlinks, and the root has 100,260 files, 17,210 directories, 10,057
symlinks and 10 device nodes, the largest directory `/usr/share/man/man3` with
2,056 entries. The root's 3.8 GB `/swap.img` is past the whole-file read cap, so
the test compares it by its 1 MiB windows. An openSUSE Leap 16.1 install
(libstorage-ng ran `mkfs.xfs -q -f`, xfsprogs 6.19.0, with SUSE's revert of
parent pointers and exchange-range) gave a 1 GiB `/boot` and a 19.9 GB root,
again 0x2b and 0xf. Both read exactly: `/boot` has 360 files, 7 directories
and 3 symlinks, and the root has 48,174 files (the largest 102 MB, the RPM
database), 6,539 directories and 6,549 symlinks, the largest directory
`/usr/share/man/man3` with 1,834 entries. A Debian 13.8 install gave a 1 GiB
`/boot` and a 19.9 GB root with xfsprogs 6.13.0 and the same 0x2b and 0xf
masks. The Debian installer doesn't log the `mkfs.xfs` command line, so the
options in effect are read from the superblocks, which match the plain
defaults. Both read exactly: `/boot` has 332 files and 5 directories, and the
root has 20,218 files (the largest 57 MB), 2,558 directories, 2,117 symlinks and
8 device nodes, the largest directory `/var/lib/dpkg/info` with 1,162 entries.
The images aren't committed.

An Arch session (Linux 7.3.6, `mkfs.xfs` 7.2.1) made twelve 2 GiB images, all
read exactly. Four were cleanly unmounted after a 20 second busy workload:
defaults (0xeb, parent pointers and exchange-range on), `-m metadir=0` (0xeb),
`-m metadir=1` and `-m uquota,gquota,pquota` (both 0x1eb, the quota inodes in
the metadata directory), each with about 1,350 to 1,470 entries and a
directory of 1,270 to 1,377. Four more were copied before any mount, so their
logs hold transactions Linux hadn't replayed (the first mount logged
"Starting recovery"): defaults twice, `-m metadir=0` and `-m metadir=1`. For
those, lamxfs's in-memory replay of the dirty image is compared with what
Linux shows for the same image after it replayed the log, and the four match
exactly (401 to 966 files each). The dirty logs hold only buffer, inode and
inode-chunk items. No exchange-range or attribute intent items were in them, so
replay of those wasn't exercised here. Without replay, Linux's own view of
three of the dirty images is an empty root, so every entry read comes from the
log. The metadir images were read by a Linux 7.3.10 guest, since the 6.12
host kernel can't mount metadir. Parent pointers sit in each inode's attribute
fork, which lamxfs steps over, and the metadata directory tree is never read:
the namespace is rooted at the superblock's root inode. The images aren't
committed.

## Regenerating

```sh
tests/fixtures/regenerate.sh                  # every fixture
tests/fixtures/regenerate.sh v5_wrapped_log   # just one
```

It needs xfsprogs, zstd and sudo (for loop mounts). `v5_lts618` and
`v5_zoned_reject` need xfsprogs 6.18 or later; if the host is older, run one in
a container with this directory bound at the same path:

```sh
podman run -d --name lamxfs-f44 --security-opt label=disable \
    -v "$PWD/tests/fixtures:$PWD/tests/fixtures" registry.fedoraproject.org/fedora:44 sleep infinity
podman exec lamxfs-f44 dnf -y install xfsprogs
MKFS_NEW="podman exec lamxfs-f44 mkfs.xfs" tests/fixtures/regenerate.sh v5_lts618 v5_zoned_reject
```

Rebuilding an image gives it fresh UUIDs, so commit the new `.img.zst` and
`MANIFEST` together. Images are 320 MiB raw (the `mkfs.xfs` minimum) but mostly
empty, so most compress to a few tens of KiB; the churned log in
`v5_wrapped_log` makes it about 480 KiB.
