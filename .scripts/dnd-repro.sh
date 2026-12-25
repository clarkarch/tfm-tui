#!/usr/bin/env bash
# Real-terminal drag-and-drop reproduction harness.
#
# Runs tfm in one kitty (or ghostty) window, drives a drag with xdotool, and
# prints the diagnostics log plus the resulting tree.
#
# The window is a known 120x32 cells with no padding, so a cell centre is pure
# window-relative arithmetic and no screen calibration is needed. The pointer
# never leaves the window except in the `foreign` scenario, which needs an
# absolute point inside a second window.
#
# Every launched terminal is its own session leader (setsid) and only that
# process group is killed, so a run never closes the kitty the user is in.
#
# Pointer input under Hyprland needs three things: the events must use absolute
# coordinates (a `mousemove --window` warp sends no motion event), the window
# must be focused through the compositor (it refuses focus stealing from a
# background launch), and one key must reach it before the pointer is routed.
# On other WMs the focus dispatch is skipped and plain focus is used.
#
# Usage:
#   .scripts/dnd-repro.sh                  # every scenario in kitty
#   .scripts/dnd-repro.sh dir              # one scenario
#   .scripts/dnd-repro.sh --term ghostty bg
#   .scripts/dnd-repro.sh --no-build ghost # reuse the existing binary
#
# Scenarios:
#   dir     drag a file onto a folder row: the file moves into the folder
#   bg      drag a folder onto the pane background: "Already here", no cancel
#   foreign drag a file from a second window onto the pane: it copies in
#   ghost   ctrl+drag across the pane: ghost label plus status drag line
set -u

SELF_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(cd "$SELF_DIR/.." && pwd)"
export DISPLAY="${DISPLAY:-:1}"
unset WAYLAND_DISPLAY

TERM_KIND=kitty
BUILD=1
SCENARIOS=()
while [ $# -gt 0 ]; do
	case "$1" in
	--term)
		TERM_KIND="$2"
		shift 2
		;;
	--no-build)
		BUILD=0
		shift
		;;
	dir | bg | foreign | ghost)
		SCENARIOS+=("$1")
		shift
		;;
	*)
		echo "unknown argument: $1" >&2
		exit 2
		;;
	esac
done
if [ ${#SCENARIOS[@]} -eq 0 ]; then
	SCENARIOS=(dir bg ghost foreign)
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/tfm-dnd-XXXXXX")"
TREE="$WORK/tree"
LOG="$WORK/tfm-dnd.log"
BIN="${TFM_BIN:-$ROOT/target/debug/tfm}"
export TFM_DND_LOG="$LOG"
CHILD_PIDS=()
CURRENT_WINDOW=""

close_windows() {
	for pid in "${CHILD_PIDS[@]:-}"; do
		[ -n "$pid" ] || continue
		kill -- "-$pid" 2>/dev/null || true
	done
	CHILD_PIDS=()
}
trap close_windows EXIT

if [ "$BUILD" = 1 ]; then
	(cd "$ROOT" && cargo build --locked) || exit 1
fi
if [ ! -x "$BIN" ]; then
	echo "missing binary: $BIN" >&2
	exit 1
fi

mkdir -p "$TREE" "$WORK/config"
: >"$LOG"

make_tree() {
	rm -rf "$TREE"
	mkdir -p "$TREE/dest"
	printf 'payload\n' >"$TREE/a.txt"
}

write_config() {
	cat >"$WORK/config/config.toml" <<'EOF'
[file-view]
view = "grid"

[sidebar]
sidebar-width = 12

[behavior]
double-click-ms = 150

[preview]
preview-enabled = false

[status-bar]
transient = true
transient-ms = 8000
EOF
}

# The largest mapped window carrying a title. A terminal has helper windows
# (GL, input methods) and they come and go, so the biggest one is the surface.
pick_window() {
	local title="$1" best="" best_area=0 id geom w h area
	for id in $(xdotool search --class "^$title$" 2>/dev/null); do
		geom="$(xdotool getwindowgeometry --shell "$id" 2>/dev/null)" || continue
		w="$(printf '%s\n' "$geom" | sed -n 's/^WIDTH=//p')"
		h="$(printf '%s\n' "$geom" | sed -n 's/^HEIGHT=//p')"
		[ -n "$w" ] && [ -n "$h" ] || continue
		area=$((w * h))
		if [ "$area" -gt "$best_area" ]; then
			best="$id"
			best_area=$area
		fi
	done
	[ "$best_area" -ge 90000 ] || return 0
	printf '%s\n' "$best"
}

# Focus one window by its Hyprland address. Its Lua dispatcher takes the
# address, and Hyprland refuses focus stealing from a background launch, which
# leaves every click undelivered until the window is focused.
focus_hypr() {
	local title="$1" address
	command -v hyprctl >/dev/null 2>&1 || return 0
	# `hyprctl clients` prints the address bare, and the dispatcher wants it
	# prefixed with 0x.
	address="$(hyprctl clients 2>/dev/null | awk -v want="$title" '/^Window /{addr=$2} /^\tclass: /{if ($2==want) print addr}' | head -1)"
	echo "focus class=$title address=${address:-none}" >&2
	[ -n "$address" ] || return 0
	hyprctl dispatch "hl.dsp.focus({ window = \"address:0x$address\" })" >/dev/null 2>&1 || true
}

# Launch one terminal running tfm. Prints "<window id> <pid>".
launch_tfm() {
	local title="$1"
	case "$TERM_KIND" in
	kitty)
		setsid kitty --title "$title" --class "$title" \
			--listen-on="unix:$WORK/kitty.sock" -o allow_remote_control=yes \
			-o initial_window_width=1200 -o initial_window_height=720 \
			-o window_padding_width=0 -o confirm_os_window_close=0 \
			"$BIN" "$TREE" >"$WORK/$title.out" 2>&1 &
		;;
	ghostty)
		setsid ghostty --title="$title" --window-width=120 --window-height=32 \
			--window-padding-x=0 --window-padding-y=0 --confirm-close-surface=false \
			-e "$BIN" "$TREE" >"$WORK/$title.out" 2>&1 &
		;;
	*)
		echo "unknown terminal: $TERM_KIND" >&2
		exit 2
		;;
	esac
	local pid="$!"
	local id="" tries=0
	while [ "$tries" -lt 300 ]; do
		id="$(pick_window "$title")"
		[ -n "$id" ] && break
		tries=$((tries + 1))
		sleep 0.1
	done
	if [ -z "$id" ]; then
		echo "no window for $title" >&2
		return 1
	fi
	xdotool windowraise "$id" 2>/dev/null || true
	CURRENT_WINDOW="$id"
	printf '%s %s %s\n' "$id" "$pid" "$title"
}

# One probe click at a window-relative pixel; prints the entry index it hit.
hit() {
	local x="$1" y="$2" mark
	mark="$(wc -l <"$LOG")"
	# Absolute, not `--window`: a window-relative warp produces no motion
	# event, so the terminal never learns the pointer moved.
	xdotool mousemove $((ORIGIN_X + x)) $((ORIGIN_Y + y))
	xdotool mousedown 1
	sleep 0.05
	xdotool mouseup 1
	sleep 0.3
	tail -n "+$((mark + 1))" "$LOG" | grep 'press index=' | tail -1 | sed -n 's/.*press index=\([0-9]*\).*/\1/p'
}

# The window size, for the scan bounds.
read_size() {
	local geom tries=0
	# The window survives its helper siblings; re-pick one that answers until
	# a real surface is stable.
	while [ "$tries" -lt 20 ]; do
		geom="$(xdotool getwindowgeometry --shell "$CURRENT_WINDOW" 2>/dev/null)" && break
		sleep 0.1
		CURRENT_WINDOW="$(pick_window "$SCENARIO_TITLE")"
		[ -n "$CURRENT_WINDOW" ] || return 1
		tries=$((tries + 1))
	done
	[ -n "$geom" ] || return 1
	WIN_W="$(printf '%s\n' "$geom" | sed -n 's/^WIDTH=//p')"
	WIN_H="$(printf '%s\n' "$geom" | sed -n 's/^HEIGHT=//p')"
	[ -n "$WIN_W" ] && [ -n "$WIN_H" ] || return 1
	ORIGIN_X="$(printf '%s\n' "$geom" | sed -n 's/^X=//p')"
	ORIGIN_Y="$(printf '%s\n' "$geom" | sed -n 's/^Y=//p')"
}

# Scan down the pane for any entry row. The grid puts every entry on one row,
# so this is the only row the scenarios need. Prints its y.
find_row() {
	local y=30 step=10 got
	focus_hypr "$SCENARIO_TITLE"
	xdotool windowfocus "$CURRENT_WINDOW" 2>/dev/null || true
	# The first click after focus is consumed by click-to-focus, and Hyprland
	# only starts routing pointer input once a key has reached the window.
	sleep 0.5
	xdotool key Escape
	sleep 0.2
	xdotool mousemove $((ORIGIN_X + 300)) $((ORIGIN_Y + WIN_H / 2))
	xdotool click 1
	sleep 0.4
	echo "scan origin=$ORIGIN_X,$ORIGIN_Y size=$WIN_W x $WIN_H active=$(hyprctl activewindow 2>/dev/null | head -1)" >&2
	echo "probe200=$(hit $((WIN_W / 3)) $((WIN_H / 5))) probe210=$(hit $((WIN_W / 4)) $((WIN_H / 6)))" >&2
	xdotool key Right
	sleep 0.4
	import -window "$CURRENT_WINDOW" "$WORK/after-key.png" 2>/dev/null || true
	echo "keys-work check: $WORK/after-key.png" >&2
	import -window "$CURRENT_WINDOW" "$WORK/start-$CURRENT_WINDOW.png" 2>/dev/null || true
	grim "$WORK/screen.png" 2>/dev/null || true
	xdotool mousemove $((ORIGIN_X + 200)) $((ORIGIN_Y + 200))
	sleep 0.3
	# The tiles sit just under the top bar, a little past the sidebar.
	y=30
	while [ "$y" -lt $((WIN_H - step)) ]; do
		got="$(hit $((WIN_W / 9)) "$y")"
		if [ -n "$got" ]; then
			printf '%s\n' "$y"
			return 0
		fi
		y=$((y + step))
	done
	return 1
}

# Scan along one row for the entry at `index`. Prints its x.
find_column() {
	local index="$1" y="$2" x step=$((WIN_W / 150)) got
	[ "$step" -ge 6 ] || step=6
	x=$((WIN_W / 12))
	while [ "$x" -lt $((WIN_W - step)); do
		got="$(hit "$x" "$y")"
		if [ "$got" = "$index" ]; then
			printf '%s\n' "$x"
			return 0
		fi
		x=$((x + step))
	done
	return 1
}

# Hold the left button and drag between two window-relative points.
drag() {
	local from_x="$1" from_y="$2" to_x="$3" to_y="$4" ctrl="${5:-0}" step
	[ "$ctrl" = 1 ] && xdotool keydown ctrl
	xdotool mousemove $((ORIGIN_X + from_x)) $((ORIGIN_Y + from_y))
	sleep 0.2
	xdotool mousedown 1
	sleep 0.2
	for step in 1 2 3 4 5; do
		xdotool mousemove $((ORIGIN_X + from_x + (to_x - from_x) * step / 5)) \
			$((ORIGIN_Y + from_y + (to_y - from_y) * step / 5))
		sleep 0.08
	done
	sleep 0.3
	xdotool mouseup 1
	[ "$ctrl" = 1 ] && xdotool keyup ctrl
	return 0
}

report() {
	local name="$1"
	echo "=== $name ==="
	if [ "$TERM_KIND" = kitty ]; then
		kitty @ --to "unix:$WORK/kitty.sock" get-text --match "id:1" 2>/dev/null >"$WORK/$name.screen" || true
	else
		import -window "$CURRENT_WINDOW" "$WORK/$name.png" 2>/dev/null || true
		if [ -f "$WORK/$name.png" ]; then
			tesseract "$WORK/$name.png" "$WORK/$name.ocr" 2>/dev/null || true
			cp "$WORK/$name.ocr.txt" "$WORK/$name.screen" 2>/dev/null || true
		fi
	fi
	echo "--- log ---"
	cat "$LOG" 2>/dev/null || true
	echo "--- screen hits ---"
	grep -E "moving [0-9]+ item|Dragging [0-9]+ item|Already here|Drops need|drag cancelled|Sent [0-9]" "$WORK/$name.screen" 2>/dev/null || true
	echo "--- tree ---"
	(cd "$TREE" && find . -mindepth 1 -maxdepth 3 | sort)
}

scenario_dir() {
	make_tree
	local id child
	read -r id child TITLE_SEEN <<<"$(launch_tfm tfm-dnd-dir)"
	[ -n "$id" ] || return 1
	CHILD_PIDS+=("$child")
	CURRENT_WINDOW="$id"
	SCENARIO_TITLE="$TITLE_SEEN"
	sleep 1.5
	read_size || return 1
	local row fx fy tx ty
	row="$(find_row)" || return 1
	fx="$(find_column 1 "$row")" || return 1
	tx="$(find_column 0 "$row")" || return 1
	fy="$row"
	ty="$row"
	drag "$fx" "$fy" "$tx" "$ty"
	sleep 1.5
	report dir
}

scenario_bg() {
	make_tree
	mkdir -p "$TREE/sub/inner"
	printf 'x\n' >"$TREE/sub/inner/x.txt"
	local id child
	read -r id child TITLE_SEEN <<<"$(launch_tfm tfm-dnd-bg)"
	[ -n "$id" ] || return 1
	CHILD_PIDS+=("$child")
	CURRENT_WINDOW="$id"
	SCENARIO_TITLE="$TITLE_SEEN"
	sleep 1.5
	read_size || return 1
	local row fx fy tx ty
	row="$(find_row)" || return 1
	fx="$(find_column 1 "$row")" || return 1
	tx=$((WIN_W - 40))
	fy="$row"
	ty="$row"
	drag "$fx" "$fy" "$tx" "$ty"
	sleep 1.5
	report bg
}

scenario_ghost() {
	make_tree
	local id child
	read -r id child TITLE_SEEN <<<"$(launch_tfm tfm-dnd-ghost)"
	[ -n "$id" ] || return 1
	CHILD_PIDS+=("$child")
	CURRENT_WINDOW="$id"
	SCENARIO_TITLE="$TITLE_SEEN"
	sleep 1.5
	read_size || return 1
	local row fx fy tx ty
	row="$(find_row)" || return 1
	fx="$(find_column 1 "$row")" || return 1
	tx=$((WIN_W - 40))
	fy="$row"
	ty="$row"
	xdotool keydown ctrl
	xdotool mousemove $((ORIGIN_X + fx)) $((ORIGIN_Y + fy))
	xdotool mousedown 1
	xdotool mousemove $((ORIGIN_X + tx)) $((ORIGIN_Y + ty))
	sleep 1
	import -window "$CURRENT_WINDOW" "$WORK/ghost.png" 2>/dev/null || true
	kitty @ --to "unix:$WORK/kitty.sock" get-text --match "id:1" 2>/dev/null >"$WORK/ghost.screen" || true
	xdotool mouseup 1
	xdotool keyup ctrl
	sleep 0.5
	echo "=== ghost ==="
	echo "--- log ---"
	cat "$LOG" 2>/dev/null || true
	echo "--- screen hits (mid-drag) ---"
	grep -E "moving [0-9]+ item|Dragging [0-9]+ item" "$WORK/ghost.screen" 2>/dev/null || true
	echo "--- screenshot ---"
	echo "$WORK/ghost.png"
}

scenario_foreign() {
	make_tree
	local source="$WORK/foreign.txt"
	printf 'foreign\n' >"$source"
	local id child
	read -r id child TITLE_SEEN <<<"$(launch_tfm tfm-dnd-foreign)"
	[ -n "$id" ] || return 1
	CHILD_PIDS+=("$child")
	CURRENT_WINDOW="$id"
	SCENARIO_TITLE="$TITLE_SEEN"
	sleep 1.5
	read_size || return 1
	local row tx ty
	row="$(find_row)" || return 1
	tx=$((WIN_W - 40))
	ty="$row"
	case "$TERM_KIND" in
	kitty)
		setsid kitty --title tfm-dnd-source --class tfm-dnd-source --override initial_window_width=40 \
			--override initial_window_height=10 --override window_padding_width=0 \
			--override confirm_os_window_close=0 --override allow_remote_control=yes \
			kitty +kitten dnd "$source" >"$WORK/source.out" 2>&1 &
		;;
	*)
		setsid ghostty --title=tfm-dnd-source --window-width=40 --window-height=10 \
			--window-padding-x=0 --window-padding-y=0 --confirm-close-surface=false \
			-e kitty +kitten dnd "$source" >"$WORK/source.out" 2>&1 &
		;;
	esac
	local source_id="" tries=0
	while [ "$tries" -lt 300 ]; do
		source_id="$(pick_window tfm-dnd-source)"
		[ -n "$source_id" ] && break
		tries=$((tries + 1))
		sleep 0.1
	done
	[ -n "$source_id" ] || return 1
	xdotool windowmove "$source_id" 1300 40
	xdotool windowsize "$source_id" 560 600
	sleep 1.5
	# Absolute endpoints: the source window's own cell, then the target cell.
	# The source window was moved to 1300,40 and is 560x600, so (120,120) in it
	# is this absolute point; a warp there produces the motion the dnd kitten
	# needs before the press.
	xdotool mousemove 1420 160
	eval "$(xdotool getmouselocation --shell | sed 's/^/SRC_/')"
	local src_x src_y dst_x dst_y
	src_x="$SRC_X"
	src_y="$SRC_Y"
	dst_x=$((ORIGIN_X + tx))
	dst_y=$((ORIGIN_Y + ty))
	xdotool mousemove "$src_x" "$src_y"
	xdotool mousedown 1
	local step
	for step in 1 2 3 4 5 6; do
		xdotool mousemove $((src_x + (dst_x - src_x) * step / 6)) $((src_y + (dst_y - src_y) * step / 6))
		sleep 0.1
	done
	sleep 0.3
	xdotool mouseup 1
	sleep 1.5
	report foreign
}

write_config
STATUS=0
for scenario in "${SCENARIOS[@]}"; do
	: >"$LOG"
	case "$scenario" in
	dir) scenario_dir || STATUS=1 ;;
	bg) scenario_bg || STATUS=1 ;;
	ghost) scenario_ghost || STATUS=1 ;;
	foreign) scenario_foreign || STATUS=1 ;;
	esac
	close_windows
	sleep 1
done

if [ "$STATUS" = 0 ]; then
	echo "ok (logs and screenshots under $WORK)"
fi
exit "$STATUS"