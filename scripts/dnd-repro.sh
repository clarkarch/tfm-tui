#!/usr/bin/env bash
# Real-terminal drag-and-drop reproduction harness.
#
# Runs tfm in a fresh kitty (or ghostty) window on the X server, drives one
# drag with xdotool, and prints the diagnostics log plus the resulting tree.
# It is deliberately dumb: coordinates come from the deterministic list layout
# (folders sort first, one row each), so nothing depends on a screenshot.
#
# Usage:
#   scripts/dnd-repro.sh                  # every scenario in kitty
#   scripts/dnd-repro.sh dir              # one scenario
#   scripts/dnd-repro.sh --term ghostty bg
#   scripts/dnd-repro.sh --no-build ghost # reuse the existing binary
#
# Scenarios:
#   dir     drag a file onto a folder row: the file moves into the folder
#   bg      drag a folder onto the pane background: "Already here", no cancel
#   foreign drag a file from a second window (kitty dnd kitten) onto the pane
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
	SCENARIOS=(dir bg foreign ghost)
fi

WORK="$(mktemp -d "${TMPDIR:-/tmp}/tfm-dnd-XXXXXX")"
TREE="$WORK/tree"
LOG="$WORK/tfm-dnd.log"
BIN="${TFM_BIN:-$ROOT/target/debug/tfm}"
export TFM_DND_LOG="$LOG"
CHILD_PIDS=()

# Every launched terminal is its own session leader (setsid), so one signal to
# the negative pid reaches its whole group. The harness never uses `pkill`, which
# would also close the kitty the user is working in.
close_windows() {
	for pid in "${CHILD_PIDS[@]:-}"; do
		kill -- "-$pid" 2>/dev/null || true
	done
	CHILD_PIDS=()
}
cleanup() {
	close_windows
}
trap cleanup EXIT

if [ "$BUILD" = 1 ]; then
	(cd "$ROOT" && cargo build --locked)
fi
if [ ! -x "$BIN" ]; then
	echo "missing binary: $BIN" >&2
	exit 1
fi

: >"$LOG"
mkdir -p "$TREE" "$WORK/config"

make_tree() {
	rm -rf "$TREE"
	mkdir -p "$TREE/dest"
	printf 'payload\n' >"$TREE/a.txt"
}

write_config() {
	cat >"$WORK/config/config.toml" <<'EOF'
[file-view]
view = "list"

[sidebar]
sidebar-width = 12

[preview]
preview-enabled = false

[status-bar]
transient = true
transient-ms = 8000
EOF
}

# Launch one terminal running tfm. Prints the X window id.
launch_tfm() {
	local title="$1"
	local config="${2:-}"
	case "$TERM_KIND" in
	kitty)
		RUN_KITTY=1
		setsid kitty --title "$title" \
			--listen-on="unix:$WORK/kitty.sock" -o allow_remote_control=yes \
			-o initial_window_width=120 -o initial_window_height=32 \
			-o window_padding_width=0 -o confirm_os_window_close=0 \
			-o focus_visible_window=no \
			"$BIN" ${config:+-c "$config"} "$TREE" >"$WORK/$title.out" 2>&1 &
		CHILD_PIDS+=("$!")
		;;
	ghostty)
		setsid ghostty --title="$title" --window-width=120 --window-height=32 \
			--window-padding-x=0 --window-padding-y=0 --confirm-close-surface=false \
			-e "$BIN" ${config:+-c "$config"} "$TREE" >"$WORK/$title.out" 2>&1 &
		CHILD_PIDS+=("$!")
		;;
	*)
		echo "unknown terminal: $TERM_KIND" >&2
		exit 2
		;;
	esac
	local id=""
	for _ in $(seq 1 100); do
		id="$(xdotool search --name "^$title$" 2>/dev/null | head -1)"
		[ -n "$id" ] && break
		sleep 0.1
	done
	if [ -z "$id" ]; then
		echo "no window for $title" >&2
		return 1
	fi
	# Park every probe window on the same corner so the pointer probes and the
	# calibration columns are deterministic across launches and WMs.
	xdotool windowmove "$id" 0 40 2>/dev/null || true
	CURRENT_WINDOW="$id"
	printf '%s\n' "$id"
}

window_size() {
	xdotool getwindowgeometry --shell "$1" | sed -n 's/^\(WIDTH\|HEIGHT\)=/\1=/p'
}

# Screen-cell size for a window: exact columns and lines are known.
cell_size() {
	local id="$1"
	local geom w h
	geom="$(xdotool getwindowgeometry --shell "$id")"
	w="$(printf '%s\n' "$geom" | sed -n 's/^WIDTH=//p')"
	h="$(printf '%s\n' "$geom" | sed -n 's/^HEIGHT=//p')"
	CELL_W=$((w / 120))
	CELL_H=$((h / 32))
	[ "$CELL_W" -ge 1 ] || CELL_W=1
	[ "$CELL_H" -ge 1 ] || CELL_H=1
	ORIGIN_X="$(printf '%s\n' "$geom" | sed -n 's/^X=//p')"
	ORIGIN_Y="$(printf '%s\n' "$geom" | sed -n 's/^Y=//p')"
}

# --- pointer calibration -------------------------------------------------
# Hyprland scales the window and adds a titlebar, so window-relative pixel
# math is wrong. Probe real clicks instead: find two rows, then two columns,
# and solve the screen <-> cell mapping. Calibration is per launch.

ORIGIN_X=0
ORIGIN_Y=0
CELL_W=9
CELL_H=19
CONTENT_X=0
CONTENT_Y=0
FOLDER_X=0
FOLDER_Y=0
FILE_X=0
FILE_Y=0
BG_X=0
BG_Y=0

# One left click at an absolute screen position. Echoes "index cellx celly"
# when the click landed on an entry row.
probe_click() {
	local x="$1" y="$2"
	local before last
	before="$(wc -l <"$LOG")"
	xdotool mousemove "$x" "$y"
	xdotool click 1
	sleep 2
	# A double-click on a file can launch the desktop opener over the window;
	# take the focus back so every probe (and the drag) reaches tfm.
	xdotool windowfocus "${CURRENT_WINDOW:-}" 2>/dev/null || true
	last="$(tail -n +$((before + 1)) "$LOG" | grep 'press index=' | tail -1)"
	[ -n "$last" ] || return 1
	local rest index cell
	rest="${last#*press index=}"
	index="${rest%% *}"
	rest="${rest#*cell=}"
	cell="${rest%% *}"
	printf '%s %s\n' "$index" "$cell"
}

calibrate() {
	local id="$1" geom
	geom="$(xdotool getwindowgeometry --shell "$id")"
	ORIGIN_X="$(printf '%s\n' "$geom" | sed -n 's/^X=//p')"
	ORIGIN_Y="$(printf '%s\n' "$geom" | sed -n 's/^Y=//p')"
	local offset first_x="" first_y="" first_cr="" second_x="" second_y="" second_cr=""
	local probe index cell cr
	for offset in $(seq 24 11 320); do
		probe="$(probe_click $((ORIGIN_X + 250)) $((ORIGIN_Y + offset)))" || continue
		index="${probe%% *}"
		cell="${probe#* }"
		cr="${cell#*,}"
		if [ "$index" = 0 ] && [ -z "$first_x" ]; then
			first_x=$((ORIGIN_X + 250))
			first_y=$((ORIGIN_Y + offset))
			first_cr="$cr"
		elif [ "$index" = 1 ] && [ -z "$second_x" ]; then
			second_x=$((ORIGIN_X + 250))
			second_y=$((ORIGIN_Y + offset))
			second_cr="$cr"
		fi
		if [ -n "$first_x" ] && [ -n "$second_x" ]; then
			break
		fi
	done
	if [ -z "$first_x" ] || [ -z "$second_x" ] || [ "$first_cr" = "$second_cr" ]; then
		echo "calibration found no two rows" >&2
		return 1
	fi
	local row_span=$((second_cr - first_cr))
	[ "$row_span" -ne 0 ] || return 1
	CELL_H=$(((second_y - first_y) / row_span))
	[ "$CELL_H" -ge 0 ] || CELL_H=$((-CELL_H))
	[ "$CELL_H" -ge 1 ] || CELL_H=1
	CONTENT_Y=$((first_y - first_cr * CELL_H))
	if [ "$CONTENT_Y" -lt 0 ]; then CONTENT_Y=0; fi

	# Two columns on the file row for the horizontal scale. The row can sit a
	# few pixels off the exact probe point, so walk a short vertical window.
	local x1=$((ORIGIN_X + 250)) x2=$((ORIGIN_X + 450))
	local px1="" px2="" file_y dy
	for dy in 0 -4 4 -8 8 -12 12; do
		file_y=$((second_y + dy))
		if px1="$(probe_click "$x1" "$file_y")"; then
			break
		fi
		px1=""
	done
	[ -n "$px1" ] || return 1
	for dy in 0 -4 4 -8 8 -12 12; do
		if px2="$(probe_click "$x2" $((second_y + dy)))"; then
			break
		fi
		px2=""
	done
	[ -n "$px2" ] || return 1
	local c1="${px1#* }" c2="${px2#* }"
	c1="${c1%%,*}"
	c2="${c2%%,*}"
	[ "$c1" != "$c2" ] || return 1
	CELL_W=$(((x2 - x1) / (c2 - c1)))
	[ "$CELL_W" -ge 1 ] || CELL_W=1
	CONTENT_X=$((x1 - c1 * CELL_W))
	# Calibration clicks may have armed a double-click; let the window lapse.
	sleep 2

	FOLDER_Y="$(verified_y 0)" || return 1
	FILE_Y="$(verified_y 1)" || return 1
	FOLDER_X="$(verified_x 40 "$FOLDER_Y")" || return 1
	FILE_X="$(verified_x 40 "$FILE_Y")" || return 1
	BG_X=$((CONTENT_X + 60 * CELL_W + CELL_W / 2))
	BG_Y=$((CONTENT_Y + 20 * CELL_H + CELL_H / 2))
}

# A verified absolute row for one entry index. The walk covers the whole pane
# and the calibrating clicks can land a few pixels off a row boundary.
verified_y() {
	local want="$1" dy y probe index
	for dy in 0 -3 3 -6 6 -9 9 -12 12 20 -20 28 -28; do
		y=$((CONTENT_Y + (want + 1) * CELL_H + CELL_H / 2 + dy))
		probe="$(probe_click $((CONTENT_X + 40 * CELL_W + CELL_W / 2)) "$y")" || continue
		index="${probe%% *}"
		if [ "$index" = "$want" ]; then
			printf '%s\n' "$y"
			return 0
		fi
	done
	return 1
}

# A verified absolute column near content column `column`.
verified_x() {
	local column="$1" y="$2" dx x probe
	for dx in 0 -4 4 -8 8 -12 12; do
		x=$((CONTENT_X + column * CELL_W + CELL_W / 2 + dx))
		probe="$(probe_click "$x" "$y")" || continue
		printf '%s\n' "$x"
		return 0
	done
	return 1
}

# One absolute screen pixel at the centre of a content cell.
cell_xy() {
	local column="$1" row="$2"
	printf '%s %s\n' $((CONTENT_X + column * CELL_W + CELL_W / 2)) $((CONTENT_Y + row * CELL_H + CELL_H / 2))
}

folder_cell() { printf '%s %s\n' "$FOLDER_X" "$FOLDER_Y"; }
file_cell() { printf '%s %s\n' "$FILE_X" "$FILE_Y"; }
background_cell() { printf '%s %s\n' "$BG_X" "$BG_Y"; }

# Focus the window and stand on a known cell before a drag.
warm() {
	xdotool mousemove "$1" "$2"
	[ "${DND_SHOT:-0}" = 1 ] && import -window "${CURRENT_WINDOW:-}" "$WORK/warm.png" 2>/dev/null || true
	xdotool click 1
	sleep 1
	xdotool windowfocus "${CURRENT_WINDOW:-}" 2>/dev/null || true
}

# Drag between two absolute pointer positions.
drag() {
	local from_x="$1" from_y="$2" to_x="$3" to_y="$4" ctrl="${5:-0}"
	if [ "$ctrl" = 1 ]; then
		xdotool keydown ctrl
	fi
	xdotool mousemove "$from_x" "$from_y"
	sleep 0.2
	xdotool mousedown 1
	sleep 0.2
	local step
	for step in 1 2 3 4 5; do
		xdotool mousemove $((from_x + (to_x - from_x) * step / 5)) $((from_y + (to_y - from_y) * step / 5))
		sleep 0.08
	done
	sleep 0.3
	[ "${DND_SHOT:-0}" = 1 ] && import -window "${CURRENT_WINDOW:-$1}" "$WORK/drag.png" 2>/dev/null || true
	xdotool mouseup 1
	if [ "$ctrl" = 1 ]; then
		xdotool keyup ctrl
	fi
}

# Drag between two absolute pointer positions (cross-window).
drag_abs() { drag "$@"; }

capture() {
	local id="$1" name="$2"
	import -window "$id" "$WORK/$name.png" 2>/dev/null || true
}

report() {
	local name="$1" id="$2" title="${3:-}"
	echo "=== $name ==="
	if [ "$TERM_KIND" = kitty ]; then
		kitty @ --to "unix:$WORK/kitty.sock" get-text --match "id:1" 2>/dev/null >"$WORK/$name.screen" || true
	else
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
	echo "--- files ---"
	find "$TREE" -type f -printf '%P %s bytes\n' | sort
}

scenario_dir() {
	make_tree
	local id
	id="$(launch_tfm tfm-dnd-dir "$WORK/config/config.toml")" || return 1
	sleep 1
	calibrate "$id" || exit 1
	read -r fx fy <<<"$(file_cell)"
	read -r tx ty <<<"$(folder_cell)"
	warm "$fx" "$fy"
	drag "$fx" "$fy" "$tx" "$ty"
	sleep 1
	report dir "$id" tfm-dnd-dir
}

scenario_bg() {
	make_tree
	rm -rf "$TREE/dest"
	mkdir -p "$TREE/sub/inner"
	printf 'x\n' >"$TREE/sub/inner/x.txt"
	local id
	id="$(launch_tfm tfm-dnd-bg "$WORK/config/config.toml")" || return 1
	sleep 1
	calibrate "$id" || exit 1
	# sub sorts first (just one folder), drag it onto empty pane space.
	read -r fx fy <<<"$(folder_cell)"
	read -r tx ty <<<"$(background_cell)"
	warm "$fx" "$fy"
	drag "$fx" "$fy" "$tx" "$ty"
	sleep 1
	report bg "$id" tfm-dnd-bg
}

scenario_foreign() {
	make_tree
	local source="$WORK/foreign.txt"
	printf 'foreign\n' >"$source"
	local id
	id="$(launch_tfm tfm-dnd-foreign "$WORK/config/config.toml")" || return 1
	sleep 1
	xdotool windowmove "$id" 0 0
	xdotool windowsize "$id" 1920 1000
	sleep 0.3
	calibrate "$id" || exit 1
	case "$TERM_KIND" in
	kitty)
		setsid kitty --title tfm-dnd-source --override initial_window_width=40 \
			--override initial_window_height=10 --override window_padding_width=0 \
			--override confirm_os_window_close=0 \
			--override allow_remote_control=yes \
			kitty +kitten dnd "$source" >"$WORK/source.out" 2>&1 &
		;;
	ghostty)
		setsid ghostty --title=tfm-dnd-source --window-width=40 --window-height=10 \
			--window-padding-x=0 --window-padding-y=0 --confirm-close-surface=false \
			-e kitty +kitten dnd "$source" >"$WORK/source.out" 2>&1 &
		;;
	esac
	CHILD_PIDS+=("$!")
	local source_id=""
	for _ in $(seq 1 100); do
		source_id="$(xdotool search --name '^tfm-dnd-source$' 2>/dev/null | head -1)"
		[ -n "$source_id" ] && break
		sleep 0.1
	done
	if [ -z "$source_id" ]; then
		echo "the source window never appeared" >&2
		return 1
	fi
	xdotool windowmove "$source_id" 1300 40
	xdotool windowsize "$source_id" 560 600
	sleep 1
	# Absolute endpoints: a cell inside the source window and the target cell
	# inside tfm, both resolved through the pointer's own absolute position.
	xdotool mousemove --window "$source_id" 120 120
	eval "$(xdotool getmouselocation --shell | sed 's/^/SRC_/')"
	read -r tx ty <<<"$(background_cell)"
	xdotool mousemove "$tx" "$ty"
	eval "$(xdotool getmouselocation --shell | sed 's/^/DST_/')"
	drag_abs "$SRC_X" "$SRC_Y" "$DST_X" "$DST_Y"
	sleep 1.5
	report foreign "$id" tfm-dnd-foreign
}

scenario_ghost() {
	make_tree
	local id
	id="$(launch_tfm tfm-dnd-ghost "$WORK/config/config.toml")" || return 1
	sleep 1
	calibrate "$id" || exit 1
	read -r fx fy <<<"$(file_cell)"
	read -r tx ty <<<"$(background_cell)"
	xdotool keydown ctrl
	xdotool mousemove "$fx" "$fy"
	sleep 0.2
	xdotool mousedown 1
	sleep 0.2
	xdotool mousemove $((fx + 8 * CELL_W)) $((fy + 6 * CELL_H))
	sleep 0.2
	xdotool mousemove "$tx" "$ty"
	sleep 2
	capture "$id" ghost
	kitty @ --to "unix:$WORK/kitty.sock" get-text --match "id:1" 2>/dev/null >"$WORK/ghost.screen" || true
	if [ "$TERM_KIND" != kitty ] && [ -f "$WORK/ghost.png" ]; then
		tesseract "$WORK/ghost.png" "$WORK/ghost.ocr" 2>/dev/null || true
		cp "$WORK/ghost.ocr.txt" "$WORK/ghost.screen" 2>/dev/null || true
	fi
	xdotool mouseup 1
	xdotool keyup ctrl
	sleep 1
	echo "=== ghost ==="
	echo "--- log ---"
	cat "$LOG" 2>/dev/null || true
	echo "--- screen hits (mid-drag) ---"
	grep -E "moving [0-9]+ item|Dragging [0-9]+ item" "$WORK/ghost.screen" 2>/dev/null || true
	echo "--- screenshot ---"
	echo "$WORK/ghost.png"
	echo "--- tree ---"
	(cd "$TREE" && find . -mindepth 1 -maxdepth 3 | sort)
}

write_config
STATUS=0
for scenario in "${SCENARIOS[@]}"; do
	: >"$LOG"
	case "$scenario" in
	dir) scenario_dir || STATUS=1 ;;
	bg) scenario_bg || STATUS=1 ;;
	foreign) scenario_foreign || STATUS=1 ;;
	ghost) scenario_ghost || STATUS=1 ;;
	esac
	close_windows
	sleep 1
done

if [ "$STATUS" = 0 ]; then
	echo "ok (logs and screenshots under $WORK)"
fi
exit "$STATUS"