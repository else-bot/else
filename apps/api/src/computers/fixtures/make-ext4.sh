#!/usr/bin/env bash
# Rebuilds the ext4 fixtures for `computers::ext4` and prints dumpe2fs's free
# block ranges, the tests' expected values. Needs Docker.
set -euo pipefail
cd "$(dirname "$0")"
docker run --rm -v "$PWD:/out" debian:bookworm-slim bash -euo pipefail -c '
apt-get update -qq && apt-get install -y -qq e2fsprogs >/dev/null
cd /tmp
head -c 409600 /dev/zero | tr "\0" "a" > a
head -c 819200 /dev/zero | tr "\0" "b" > b
head -c 204800 /dev/zero | tr "\0" "c" > c
head -c 4194304 /dev/zero | tr "\0" "d" > d
# make NAME SIZE BLOCK_SIZE BLOCKS_PER_GROUP
make() {
  rm -f "$1.img"
  truncate -s "$2" "$1.img"
  mkfs.ext4 -q -F -b "$3" -g "$4" -N 128 -O 64bit,metadata_csum,flex_bg \
    -U 6f1c5a3e-0d1b-4a8e-9a55-2f8a2b7c4d10 -E lazy_itable_init=1 "$1.img"
  debugfs -w -f - "$1.img" >/dev/null 2>&1 <<EOF
write a a
write b b
write c c
write d d
rm b
rm d
EOF
  e2fsck -fn "$1.img" >/dev/null
  echo "== $1"
  dumpe2fs "$1.img" 2>/dev/null | grep -E "^Group|Free blocks:"
  gzip -9n < "$1.img" > "/out/$1.img.gz"
}
# Six 4 KiB-block groups: flex_bg puts every bitmap in group 0, and groups
# 3 and 4 stay BLOCK_UNINIT.
make ext4 24M 4096 1024
# 1 KiB blocks, where block 0 is not in any group and host holes round
# inward to whole 4 KiB pages.
make ext4-1k 12M 1024 2048
debugfs -w -R "feature needs_recovery" ext4.img >/dev/null 2>&1
dd if=ext4.img of=/out/ext4-needs-recovery.sb bs=1024 skip=1 count=1 status=none
'
