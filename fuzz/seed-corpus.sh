#!/bin/bash
# Copy the checked-in seeds into the corpus directories libFuzzer reads.
#
#   fuzz/seed-corpus.sh
#
# fuzz_fixture's seeds pick one committed fixture each, unpatched: a bmap btree
# fork, dirty logs of several shapes, 8 KiB directory blocks and remote
# symlinks, and a v4 volume. The fuzzer grows patches from there.
set -eu
cd "$(dirname "$0")"
for dir in seeds/*/; do
    target=$(basename "$dir")
    mkdir -p "corpus/$target"
    cp -n "$dir"* "corpus/$target/"
done
