#!/bin/sh
# Make an XFS image with the newest mkfs.xfs a distribution ships, no options,
# and the reference tree to check it against.
#
#   make-default-image.sh [IMAGE PACKAGE-MANAGER NAME OUTDIR]
#
# On the host it starts IMAGE in a container (docker, or CONTAINER_ENGINE),
# which runs this script again with only OUTDIR, NAME and the manager. The
# container writes OUTDIR/NAME.img, NAME.ref (the tree Linux would list, in the
# format tests/real_images.rs reads) and NAME.txt (the mkfs version and the
# superblock feature masks). The image is populated by `mkfs.xfs -p`, which
# writes through libxfs, so no mount, loop device or root on the host is needed.
set -eu

if [ "$#" -eq 4 ]; then
  image=$1 manager=$2 name=$3 out=$(cd "$4" && pwd)
  exec "${CONTAINER_ENGINE:-docker}" run --rm -v "$out:/out" \
    -v "$(cd "$(dirname "$0")" && pwd)/make-default-image.sh:/make.sh:ro" \
    "$image" sh /make.sh "$manager" "$name"
fi

manager=$1 name=$2
case $manager in
  dnf) dnf -y -q install xfsprogs >/dev/null ;;
  apt) export DEBIAN_FRONTEND=noninteractive
       apt-get update -qq >/dev/null && apt-get install -y -qq xfsprogs >/dev/null ;;
  zyp) zypper -n -q install xfsprogs findutils >/dev/null ;;
  pac) pacman -Sy --noconfirm xfsprogs >/dev/null ;;
  apk) apk add -q xfsprogs xfsprogs-extra ;;
  *) echo "unknown package manager $manager" >&2; exit 2 ;;
esac
PATH=$PATH:/usr/sbin:/sbin
export PATH

tree=/tmp/tree
mkdir -p "$tree/boot/loader/entries" "$tree/boot/grub2"
head -c 3145728 /dev/zero | tr '\0' 'k' > "$tree/boot/vmlinuz-1"
head -c 700000 /dev/zero | tr '\0' 'i' > "$tree/boot/initramfs-1.img"
printf 'title t\nlinux /vmlinuz-1\n' > "$tree/boot/loader/entries/a.conf"
i=0
while [ "$i" -lt 300 ]; do
  printf 'entry %s\n' "$i" > "$tree/boot/grub2/f$(printf %03d "$i")"
  i=$((i + 1))
done
ln -s vmlinuz-1 "$tree/boot/vmlinuz"
ln -s "$(head -c 600 /dev/zero | tr '\0' 'x')" "$tree/boot/long.link"

# One line per entry, as tests/real_images.rs prints them.
(cd "$tree" && find . -mindepth 1 | while read -r p; do
  p=${p#.}
  if [ -L "$tree$p" ]; then echo "l $p $(readlink "$tree$p")"
  elif [ -d "$tree$p" ]; then echo "d $p"
  else echo "f $p $(wc -c < "$tree$p" | tr -d ' ') $(sha256sum "$tree$p" | cut -d' ' -f1)"; fi
done) | sort > "/out/$name.ref"

proto() {
  for e in "$1"/*; do
    n=${e##*/}
    if [ -L "$e" ]; then echo "$n l--777 0 0 $(readlink "$e")"
    elif [ -d "$e" ]; then echo "$n d--755 0 0"; proto "$e"; echo '$'
    else echo "$n ---644 0 0 $e"; fi
  done
}
{ echo /dev/null; echo 0 0; echo 'd--755 0 0'; proto "$tree"; echo '$'; } > /tmp/proto

# An empty reference would make the test skip this image and pass without
# having read it, which is how a missing `find` went unnoticed.
if [ ! -s "/out/$name.ref" ]; then
  echo "no reference tree was written for $name" >&2
  exit 1
fi

rm -f "/out/$name.img"
truncate -s 1G "/out/$name.img"
populated=yes
# Alpine's musl build of mkfs.xfs 7.3.0 crashes on any protofile, so there the
# image is a plain default one, opened and found empty.
if ! mkfs.xfs -q -f -p /tmp/proto "/out/$name.img"; then
  populated="no, mkfs.xfs -p failed here, so only the empty filesystem is checked"
  truncate -s 0 "/out/$name.img"
  truncate -s 1G "/out/$name.img"
  mkfs.xfs -q -f "/out/$name.img"
  echo "# a default filesystem with nothing in it" > "/out/$name.ref"
fi
{
  mkfs.xfs -V
  echo "populated: $populated"
  xfs_db -r -c 'sb 0' -c 'p features_incompat features_ro_compat' "/out/$name.img" | tr '\n' ' '
  echo
} > "/out/$name.txt" 2>&1
cat "/out/$name.txt"
