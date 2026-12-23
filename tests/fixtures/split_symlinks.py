"""Fill a mounted XFS with 1 KiB blocks until its free space is all one-block
holes, then make symlinks, so the kernel has to split a symlink body over two
extents. Run as root on the mount point, after `xfs_io -x -c "resblks 0"`.

    split_symlinks.py MOUNT          build the tree
    split_symlinks.py MOUNT verify   check what the kernel hands back
    split_symlinks.py IMAGE scrub    zero the image's free blocks

Leaves /boot/{a,b,c,d,e}.link (made first, so one extent each) and
/split/gNNN/fNN (the last ones made before the volume ran out of space, which
are the ones that split). The target of every link is its tag repeated as
"tag/tag/...", cut to a length that the paths below give back.
"""
import ctypes
import os
import shutil
import sys

mount = sys.argv[1]
if sys.argv[2:] == ["scrub"]:
    # The fill leaves bmap btree blocks and links from the thousands of
    # throwaway files in free space, which would only bloat the committed image.
    import subprocess

    def sb_field(name):
        out = subprocess.run(["xfs_db", "-r", "-c", "sb 0", "-c", f"p {name}", mount], capture_output=True, text=True, check=True).stdout
        return int(out.split("=")[1])

    ag_blocks, block_size = sb_field("agblocks"), sb_field("blocksize")
    listing = subprocess.run(["xfs_db", "-r", "-c", "freesp -d", mount], capture_output=True, text=True, check=True).stdout
    with open(mount, "r+b") as image:
        for line in listing.splitlines():
            fields = line.split()
            if len(fields) == 3 and all(f.isdigit() for f in fields):
                ag, ag_block, length = map(int, fields)
                image.seek((ag * ag_blocks + ag_block) * block_size)
                image.write(bytes(length * block_size))
    sys.exit(0)

verify_only = sys.argv[2:] == ["verify"]
libc = ctypes.CDLL("libc.so.6", use_errno=True)
libc.fallocate.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_longlong, ctypes.c_longlong]
BLOCK = 1024
PUNCH_HOLE_KEEP_SIZE = 3
# Inodes are made before the volume fills: a new inode chunk needs contiguous
# space that won't exist later. One inode in 32 stays, so no chunk empties
# and goes back to the free list.
SLOTS = 9800
KEEP_DIRS = 2


def target(tag, length):
    return (f"{tag}/" * 600)[:length]


def split_length(i):
    return 1000 + i % 24


def verify():
    expected = {f"boot/{t}.link": target(t, n) for t, n in [("a", 1003), ("b", 1023), ("c", 969), ("d", 968), ("e", 1020)]}
    for group in sorted(os.listdir(f"{mount}/split")):
        for name in sorted(os.listdir(f"{mount}/split/{group}")):
            i = int(group[1:]) * 20 + int(name[1:])
            expected[f"split/{group}/{name}"] = target("f", split_length(i))
    for path, want in expected.items():
        if os.readlink(f"{mount}/{path}") != want:
            sys.exit(f"{path}: the kernel returned a different target")
    print(f"{len(expected)} links read back as made", file=sys.stderr)


if verify_only:
    verify()
    sys.exit(0)

os.makedirs(f"{mount}/boot")
for tag, length in [("a", 1003), ("b", 1023), ("c", 969), ("d", 968), ("e", 1020)]:
    os.symlink(target(tag, length), f"{mount}/boot/{tag}.link")

os.makedirs(f"{mount}/slots")
os.makedirs(f"{mount}/split")
for i in range(SLOTS):
    os.mkdir(f"{mount}/slots/d{i:05d}")

# Take every free block, then give back every other one.
filler = os.open(f"{mount}/filler", os.O_WRONLY | os.O_CREAT, 0o644)
end = 0
step = 1 << 20
while step >= BLOCK:
    while libc.fallocate(filler, 0, end, step) == 0:
        end += step
    step >>= 1
for block in range(0, end // BLOCK, 2):
    if libc.fallocate(filler, PUNCH_HOLE_KEEP_SIZE, block * BLOCK, BLOCK) != 0:
        sys.exit("punch failed")
os.fsync(filler)
for i in range(SLOTS):
    if i % 32:
        os.rmdir(f"{mount}/slots/d{i:05d}")
os.sync()

# Twenty links to a directory keeps each one in its inode. The first links
# take what contiguous space is left; the last ones before ENOSPC split.
made = 0
while True:
    directory = f"{mount}/split/g{made // 20:03d}"
    try:
        if made % 20 == 0:
            os.mkdir(directory)
        os.symlink(target("f", split_length(made)), f"{directory}/f{made % 20:02d}")
    except OSError:
        break
    made += 1
last = made // 20
os.close(filler)
for group in range(last - KEEP_DIRS + 1):
    shutil.rmtree(f"{mount}/split/g{group:03d}")
os.unlink(f"{mount}/filler")
shutil.rmtree(f"{mount}/slots")
os.sync()
verify()
print(f"split links made: {made}, kept from g{last - KEEP_DIRS + 1:03d}", file=sys.stderr)
