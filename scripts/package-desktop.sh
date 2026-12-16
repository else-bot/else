#!/usr/bin/env bash
# Usage from anywhere: scripts/package-desktop.sh [OUT_DIR]
# Packages the NSH desktop app (apps/desktop) for this machine with the NSH CLI
# version install.sh pins, and prints the packaged runner's absolute path:
#   Linux: OUT_DIR/else.bot/elsebot (reads nsh/ beside it; keep the directory whole)
#   macOS: OUT_DIR/else.bot.app/Contents/MacOS/elsebot (keep the bundle whole)
# OUT_DIR defaults to .else-dev/desktop-package and is replaced only after a
# successful build. Cargo builds the runner in CARGO_TARGET_DIR, default
# .else-dev/desktop-build. NSH picks the CLI; otherwise the pinned one is looked
# up in ~/.nsh-VERSION, the installer's toolchain, then PATH, and when none
# matches it is downloaded to ~/.nsh-VERSION and checked like install.sh does.
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/.." && pwd -P)
OUT=${1:-$ROOT/.else-dev/desktop-package}
mkdir -p "$(dirname "$OUT")"
OUT=$(cd "$(dirname "$OUT")" && pwd -P)/$(basename "$OUT")
want=$(sed -n 's/^NSH_VERSION="\(.*\)"$/\1/p' "$ROOT/install.sh")
[[ -n $want ]] || { echo "cannot read NSH_VERSION from install.sh" >&2; exit 1; }
version() { "$1" --version 2>/dev/null | awk '{print $2}'; }
nsh=
for candidate in ${NSH:-} "$HOME/.nsh-$want/bin/nsh" "${ELSE_HOME:-$HOME/.else}/toolchain/nsh-$want/bin/nsh" \
  "$(command -v nsh || true)"; do
  if [[ -n $candidate && -x $candidate && $(version "$candidate") == "$want" ]]; then nsh=$candidate; break; fi
done
if [[ -z $nsh ]]; then
  # Fetch the pinned release into ~/.nsh-VERSION, checked against install.sh's hashes.
  case $(uname -s)/$(uname -m) in
    Darwin/arm64) archive=nsh-macos-arm64.tar.gz key=MACOS_ARM64 ;;
    Linux/x86_64) archive=nsh-linux-x86_64.tar.gz key=LINUX_X86_64 ;;
    Linux/aarch64 | Linux/arm64) archive=nsh-linux-arm64.tar.gz key=LINUX_ARM64 ;;
    *) echo "no NSH $want release for $(uname -s)/$(uname -m)" >&2; exit 1 ;;
  esac
  hash=$(sed -n "s/^NSH_SHA256_$key=\"\(.*\)\"$/\1/p" "$ROOT/install.sh")
  [[ -n $hash ]] || { echo "cannot read NSH_SHA256_$key from install.sh" >&2; exit 1; }
  echo "Fetching NSH $want into $HOME/.nsh-$want" >&2
  fetch=$(mktemp -d)
  curl --retry 3 --connect-timeout 15 -fsSL "https://github.com/longbridge/nsh/releases/download/v$want/$archive" \
    -o "$fetch/nsh.tar.gz"
  if command -v sha256sum >/dev/null; then sum=$(sha256sum "$fetch/nsh.tar.gz"); else sum=$(shasum -a 256 "$fetch/nsh.tar.gz"); fi
  [[ ${sum%% *} == "$hash" ]] || { echo "NSH $want checksum mismatch" >&2; rm -rf "$fetch"; exit 1; }
  mkdir "$fetch/unpacked"
  tar -xzf "$fetch/nsh.tar.gz" -C "$fetch/unpacked"
  [[ -x $fetch/unpacked/nsh/bin/nsh ]] || { echo "the NSH archive has no nsh/bin/nsh" >&2; rm -rf "$fetch"; exit 1; }
  rm -rf "$HOME/.nsh-$want"
  mv "$fetch/unpacked/nsh" "$HOME/.nsh-$want"
  rm -rf "$fetch"
  nsh=$HOME/.nsh-$want/bin/nsh
fi
case $(uname -s) in
  # NSH 0.10 leaves a macOS package unsigned unless told to sign it.
  Darwin) target=macos runner=else.bot.app/Contents/MacOS/elsebot sign=(--sign -) ;;
  Linux) target=linux runner=else.bot/elsebot sign=() ;;
  *) echo "the desktop packages only on macOS and Linux" >&2; exit 1 ;;
esac
staging=$OUT.new.$$
trap 'rm -rf "$staging"' EXIT
(cd "$ROOT/apps/desktop" &&
  PATH="$(dirname "$nsh"):$HOME/.cargo/bin:$PATH" CARGO_INCREMENTAL=0 \
  CARGO_TARGET_DIR=${CARGO_TARGET_DIR:-$ROOT/.else-dev/desktop-build} \
  "$nsh" package --target "$target" "${sign[@]}" -o "$staging") >&2
[[ -x $staging/$runner ]] || { echo "nsh package produced no $runner in $staging" >&2; exit 1; }
rm -rf "$OUT"
mv "$staging" "$OUT"
printf '%s\n' "$OUT/$runner"
