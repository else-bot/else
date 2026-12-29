#!/usr/bin/env bash
# Usage from repository root: shoot.sh BOX OUTDIR [--no-build]
# Only the sandbox is mutated. Layout coordinates below are logical px at 1440x900,
# calibrated on the GPUI app: recalibrate them against the NSH app (README).
set -euo pipefail
BOX=${1:?box required}
H=$(dirname "$(readlink -f "$0")")
ROOT=${ROOT:-$(dirname "$(dirname "$H")")}
STATE=${HARNESS_STATE_DIR:-$ROOT/.else-dev/visual-desktop}
OUT=${2:-$STATE/shots/r0}
mkdir -p "$OUT"
printf "Capture incomplete\n" > "$OUT/.incomplete"
if [[ ${3:-} != --no-build ]]; then
  # Package outputs stay in the harness too. Existing caller-owned packages use --no-build.
  # The box mounts the package up.py started from; a new one replaces it only in the box's copy below.
  HARNESS_DESKTOP_BINARY=$(CARGO_BUILD_JOBS=8 CARGO_TARGET_DIR="$STATE/build" \
    "$ROOT/scripts/package-desktop.sh" "$STATE/package-shoot")
  export HARNESS_DESKTOP_BINARY
fi
BHOME=$(omabox -b "$BOX" path --home)
if [[ -n ${HARNESS_DESKTOP_BINARY:-} ]]; then
  # The NSH runner reads nsh/ beside it: copy its whole directory (else.bot/).
  PACKAGE=$(dirname "$(readlink -f "$HARNESS_DESKTOP_BINARY")")
  command rm -rf "$BHOME/else.bot-harness.new" "$BHOME/else.bot-harness.old"
  command cp -a "$PACKAGE" "$BHOME/else.bot-harness.new"
  if [[ -e $BHOME/else.bot-harness ]]; then command mv -f "$BHOME/else.bot-harness" "$BHOME/else.bot-harness.old"; fi
  command mv -f "$BHOME/else.bot-harness.new" "$BHOME/else.bot-harness"
  command rm -rf "$BHOME/else.bot-harness.old"
  HARNESS_DESKTOP_BINARY=/home/sbx/else.bot-harness/$(basename "$HARNESS_DESKTOP_BINARY")
fi
# dev.py run's desktop PID inside the box; relaunch.py stops only that process (or its own relaunch).
DESKTOP_PID=$(python3 -c 'import json,sys
try: print(json.load(open(sys.argv[1])).get("desktop_pid") or "")
except (OSError,ValueError): print("")' "$STATE/session.json")
command cp -f "$H/relaunch.py" "$BHOME/relaunch.py"
omabox -b "$BOX" dnd on
omabox -b "$BOX" dnd --clear
omabox -b "$BOX" pointer hide
W=class:bot.else.desktop
settle() {
  # Only the running bot's sidebar animation is masked. All captured content must settle.
  omabox -b "$BOX" wait --timeout 5s still --window "$W" --ignore '0,0 238x850' >/dev/null
}
keys() {
  local code=0
  omabox -b "$BOX" keys --window "$W" --wait --timeout 3s --ignore '0,0 238x850' "$@" >/dev/null 2>&1 || code=$?
  # 124 means input landed but no visual change; never resend it.
  [[ $code == 0 || $code == 124 ]] || return "$code"
}
click() { omabox -b "$BOX" click --window "$W" "$@" >/dev/null; settle; }
scroll() { omabox -b "$BOX" scroll --window "$W" "$1" "$2" "$3" --source wheel >/dev/null; settle; }
shot() {
  omabox -b "$BOX" pointer --window "$W" -- move 900 35 >/dev/null
  settle
  local png
  png=$(omabox -b "$BOX" shot --window "$W")
  command cp -f "$png" "$OUT/$1.png"
  printf '%s\n' "$1.png"
}
launch() {
  local token
  token=$(python3 -c 'import uuid; print(uuid.uuid4())')
  omabox -b "$BOX" run -d -- python3 /home/sbx/relaunch.py "$token" "${HARNESS_DESKTOP_BINARY:-}" "$DESKTOP_PID" >/dev/null
  # Hyprland may reuse an address immediately, so readiness is tied to the new PID.
  omabox -b "$BOX" wait --timeout 30s until -- python3 /home/sbx/relaunch.py --check "$token" >/dev/null
  omabox -b "$BOX" wait --timeout 30s window "$W" >/dev/null
  omabox -b "$BOX" window --window "$W" --size 1440x900 >/dev/null
  settle
}
theme() { omabox -b "$BOX" run -- omarchy-theme-set "$1" >"$OUT/theme-$1.log" 2>&1; }
select_bot() {
  # Anchor calibrated on the GPUI app; it restores app focus after a modal
  # closes. Remaining navigation uses sidebar keys.
  click 130 75
  keys Escape
  case $1 in
    main) ;;
    code) keys Down ;;
    inbox) keys Down Down ;;
    research) keys Down Down Down ;;
    travel) keys Down Down Down Down ;;
    empty) keys Down Down Down Down Down ;;
    working) keys Down Down Down Down Down Down ;;
    *) return 2 ;;
  esac
}
main_bottom() { scroll 850 620 4500; }
click_named() {
  local point
  # GTK reports logical bounds (TREE_SCALE 1); GPUI reported physical ones (2).
  point=$(omabox -b "$BOX" tree --window "$W" --all --find "$1" | python3 "$H/tree_point.py" "$1" "${TREE_SCALE:-1}") || return 1
  local x y
  read -r x y <<< "$point"
  click "$x" "$y"
}
pick_purple() {
  local point x y
  point=$(omabox -b "$BOX" tree --window "$W" --all --find 'House shape' | python3 "$H/tree_point.py" 'House shape' "${TREE_SCALE:-1}")
  read -r x y <<< "$point"
  # Shapes and colors share one 6-column grid of 36 px cells, so purple sits
  # straight under House. From the House center: 18 px to its edge, 8 gap,
  # 8 margin, the 28 px Color row, 8 gap, a 36 px row, 8 gap, 18 to center.
  click "$x" "$((y + 132))"
}
settings_page() {
  local label=$1 fallback_y=$2
  # Most nav items have accessible names; Backups currently lacks one.
  if ! click_named "$label"; then
    # Settings nav is at x=340; y comes from its row in the 1440x900 sheet.
    click 340 "$fallback_y"
  fi
}

# Fixed 24-image council set: twenty dark screens, four light screens.
theme cursor-dark
launch
select_bot main
main_bottom
shot dark-01-release-plan
# Scroll back from the bottom to show the delegation group and saved status cards.
scroll 850 450 -195
shot dark-02-bot-activity
# The rules card opens the versioned diff; coordinate is calibrated below.
# Capture it separately so the council sees the actual diff component.
select_bot code
shot dark-03-approval-and-failure
select_bot inbox
shot dark-04-email-and-notice
select_bot research
shot dark-05-owner-choices
select_bot travel
shot dark-06-secret-request
select_bot working
# The main working pulse animates too; keep its screenshot instant and deliberate.
omabox -b "$BOX" wait --timeout 3s still --window "$W" --ignore '0,0 238x850' --ignore '240,0 1200x770' >/dev/null
png=$(omabox -b "$BOX" shot --window "$W")
command cp -f "$png" "$OUT/dark-07-working.png"
select_bot main
main_bottom
keys ctrl+shift+b
# Details tab at x=1163,y=28 (GPUI calibration); the tabs are the panel header.
click 1163 28
scroll 1300 450 -4500
shot dark-08-bot-details
scroll 1300 650 4500
shot dark-09-schedules-and-triggers
# Computer tab at x=1253,y=28; the two tabs hug their labels at the header's leading edge.
click 1253 28
shot dark-10-computer
keys ctrl+shift+b
select_bot empty
shot dark-11-empty-conversation
keys ctrl+shift+n
# The dialog opens with Bot name focused. Fill it without creating a bot.
keys -t 'Calendar Assistant'
click_named 'House shape'
# Anchor the color swatch to the accessible shape grid.
pick_purple
shot dark-12-create-bot
keys Escape
# Shell-level settings shortcut survives focus restoration after a modal.
keys ctrl+comma
settings_page Servers 224
shot dark-13-settings-servers
settings_page 'App updates' 260
shot dark-14-settings-updates
settings_page Email 351
shot dark-15-settings-email
settings_page Socials 387
shot dark-16-settings-socials
settings_page MCP 423
shot dark-17-settings-mcp
settings_page Skills 459
shot dark-18-settings-skills
settings_page Backups 495
shot dark-19-settings-backups
keys Escape
# One additional dark shot opens the saved rules version from the Details pane.
select_bot main
keys ctrl+shift+b
click 1163 28
scroll 1300 450 -4500
# Rules summary row at x=1260,y=334 in the default Details layout, under the identity header.
click 1260 334
click_named History
shot dark-20-rules-diff
keys Escape

theme catppuccin-latte
launch
select_bot main
main_bottom
shot light-01-release-plan
keys ctrl+shift+b
click 1163 28
scroll 1300 450 -4500
shot light-02-bot-details
keys ctrl+shift+b
keys ctrl+shift+n
keys -t 'Calendar Assistant'
click_named 'House shape'
# Anchor the color swatch to the accessible shape grid.
pick_purple
shot light-03-create-bot
keys Escape
keys ctrl+comma
settings_page Servers 224
shot light-04-settings-servers
keys Escape
theme cursor-dark
command rm -f "$OUT/.incomplete"
printf 'Captured %s PNG files in %s\n' "$(find "$OUT" -maxdepth 1 -name '*.png' | wc -l)" "$OUT"
