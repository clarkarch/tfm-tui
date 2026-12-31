#!/bin/sh
# Install or remove the prebuilt tfm release binary.
#
# The script is POSIX sh and never reads stdin after the script itself has been
# parsed, so `curl -fsSL .../install.sh | sh -s -- FLAGS` works unchanged.
# Release packaging rewrites only DEFAULT_RELEASE_TAG; tests rewrite only
# RELEASE_BASE_URL to point at a local fixture server.

DEFAULT_RELEASE_TAG="latest"
RELEASE_BASE_URL="https://github.com/clarkarch/tfm-tui/releases"
RELEASES_URL="https://github.com/clarkarch/tfm-tui/releases"

set -u

LOCALE_NAME="${LC_ALL:-${LC_CTYPE:-${LANG:-}}}"

IS_TTY=0
COLOR=0
UTF8=0
ESC=""
CR=""
TILDE="~"
BLUE=""
DIM=""
GREEN=""
YELLOW=""
RED=""
RESET=""

DRY_RUN=0
NO_VERIFY=0
UNINSTALL_MODE=0
KEEP_DATA=0
NO_DESKTOP=0

VERSION_SET=0
VERSION_ARG=""
DIR_SET=0
DIR_ARG=""

HOME_REAL=""
RESOLVED_DIR=""
DISPLAY_PATH=""
INSTALL_DIR=""
DEST=""
OLD_EXISTS=0

TAG=""
ASSET_VERSION=""
ARCHIVE=""
ARCH=""
GLIBC_VERSION=""
PLATFORM_TEXT=""

TMP_DIR=""
STAGE_PATH=""
CURL_PID=""
PROGRESS_WIDTH=0
CONTENT_TOTAL=""
DOWNLOAD_SIZE="0 B"
SUM_EXPECTED=""
SUM_COUNT=0

DATA_CONFIG=""
DATA_DATA=""
DATA_STATE=""
DATA_CACHE=""
DATA_BASE_PATH=""
DATA_CONFIG_BASE=""
DATA_DATA_BASE=""
DATA_STATE_BASE=""
DATA_CACHE_BASE=""
DESKTOP_APPS=""
DESKTOP_ENTRY_PATH=""
DESKTOP_HICOLOR_ICON=""
DESKTOP_BARE_ICON=""
DESKTOP_SERVICE_FILE=""
DESKTOP_STATE_DIR=""
DESKTOP_RECORD_PATH=""
LEGACY_MARKER_PATH=""
LEGACY_PREV_PATH=""
LEGACY_INSTALL_JSON=""
DESKTOP_CONFIG_MIMEAPPS=""
DESKTOP_DATA_MIMEAPPS=""
LEGACY_OLD_BINARY=""
OLD_BINARY_GZIP=""
LEGACY_TFM_DEFAULT=0
LEGACY_CHANGED_ENTRY=0
LEGACY_CHANGED_ICON=0
LEGACY_CHANGED_SERVICE=0
LEGACY_DRY_RUN=0
DESKTOP_STATUS="skipped"
DESKTOP_DETAIL=""
DESKTOP_DISPLAY=""
PATH_JOIN=""
EXISTING_DATA=""
REMOVED_DATA=""
FAILED_DATA=""
UN_BINARY_EXISTS=0
UN_BINARY_REMOVED=0
DATA_CHILD_PATH=""
TRIMMED=""
VALID_TAG=""
VALID_VERSION=""
ALV_RESULT=""
MESSAGE_PATH=""

SHELL_NAME="unknown"
SHELL_RC=""
SHELL_COMMAND=""
EXPORT_PATH=""
DQ_ESCAPED=""

PATH_STATUS="absent"
PATH_OTHER=""

usage_error() {
    printf 'install.sh: %s\n' "$1" >&2
    printf "Try 'install.sh --help'.\n" >&2
    exit 2
}

print_help() {
    cat <<'EOF'
Install tfm from a GitHub release.

Usage:
  install.sh [OPTIONS]

Options:
  --version VERSION  Install VERSION instead of this script's release.
                     Accepts a tag, with or without the leading v, or "latest".
  --dir DIR          Install into DIR (default: ~/.local/bin).
  --dry-run          Print the plan without changing anything.
  --no-verify        Skip the SHA-256 check.
  --no-desktop       Do not register the desktop entry and icon.
  --uninstall        Remove tfm and its settings, sessions, and caches.
  --keep-data        With --uninstall, keep settings, sessions, and caches.
  -h, --help         Show this help.

Environment:
  TFM_VERSION        Default for --version.
  TFM_INSTALL_DIR    Default for --dir.
  TFM_NO_DESKTOP=1   Skip desktop entry and icon registration.
  NO_COLOR           Disable color.

Examples:
  curl -fsSL https://github.com/clarkarch/tfm-tui/releases/latest/download/install.sh | sh
  curl -fsSL https://github.com/clarkarch/tfm-tui/releases/latest/download/install.sh | sh -s -- --dir "$HOME/bin"
EOF
}

parse_args() {
    while [ "$#" -gt 0 ]; do
        case $1 in
            --version)
                [ "$#" -ge 2 ] || usage_error "--version requires a value"
                VERSION_ARG=$2
                VERSION_SET=1
                shift 2
                ;;
            --version=*)
                VERSION_ARG=${1#*=}
                VERSION_SET=1
                shift
                ;;
            --dir)
                [ "$#" -ge 2 ] || usage_error "--dir requires a value"
                DIR_ARG=$2
                DIR_SET=1
                shift 2
                ;;
            --dir=*)
                DIR_ARG=${1#*=}
                DIR_SET=1
                shift
                ;;
            --dry-run)
                DRY_RUN=1
                shift
                ;;
            --no-verify)
                NO_VERIFY=1
                shift
                ;;
            --no-desktop)
                NO_DESKTOP=1
                shift
                ;;
            --uninstall)
                UNINSTALL_MODE=1
                shift
                ;;
            --keep-data)
                KEEP_DATA=1
                shift
                ;;
            -h|--help)
                print_help
                exit 0
                ;;
            --)
                shift
                if [ "$#" -gt 0 ]; then
                    usage_error "unexpected argument: $1"
                fi
                ;;
            -*)
                usage_error "unknown option: $1"
                ;;
            *)
                usage_error "unexpected argument: $1"
                ;;
        esac
    done
    if [ "$DIR_SET" -eq 1 ] && [ -z "$DIR_ARG" ]; then
        usage_error "--dir requires a non-empty value"
    fi
    if [ "$KEEP_DATA" -eq 1 ] && [ "$UNINSTALL_MODE" -eq 0 ]; then
        usage_error "--keep-data requires --uninstall"
    fi
}

init_rendering() {
    if [ -t 1 ] && [ "${TERM:-}" != "dumb" ]; then
        IS_TTY=1
    else
        IS_TTY=0
    fi
    if [ "$IS_TTY" -eq 1 ] && [ -z "${NO_COLOR+x}" ]; then
        COLOR=1
    else
        COLOR=0
    fi
    case $LOCALE_NAME in
        *[Uu][Tt][Ff]-8*|*[Uu][Tt][Ff]8*) UTF8=1 ;;
        *) UTF8=0 ;;
    esac
    ESC=$(printf '\033')
    CR=$(printf '\r')
    if [ "$COLOR" -eq 1 ]; then
        case ${COLORTERM:-} in
            [Tt][Rr][Uu][Ee][Cc][Oo][Ll][Oo][Rr]|24[Bb][Ii][Tt])
                BLUE="${ESC}[38;2;122;162;247m"
                ;;
            *)
                BLUE="${ESC}[38;5;111m"
                ;;
        esac
        DIM="${ESC}[2m"
        GREEN="${ESC}[32m"
        YELLOW="${ESC}[33m"
        RED="${ESC}[31m"
        RESET="${ESC}[0m"
    else
        BLUE=""
        DIM=""
        GREEN=""
        YELLOW=""
        RED=""
        RESET=""
    fi
}

render_wordmark() {
    if [ "$UTF8" -eq 1 ]; then
        printf '   %s▀█▀ █▀▀ █▀▄▀█%s\n' "$BLUE" "$RESET"
        printf '   %s █  █▀  █ ▀ █%s\n' "$BLUE" "$RESET"
    else
        printf '   %s%s%s\n' "$BLUE" "tfm" "$RESET"
    fi
}

block_header() {
    printf '\n'
    render_wordmark
    printf '\n'
}

block_field() {
    printf '  %s%-11s%s%s\n' "$DIM" "$1" "$RESET" "$2"
}

error_field() {
    printf '  %s%-10s%s%s\n' "$DIM" "$1" "$RESET" "$2"
}

block_success() {
    bs_label=$1
    bs_detail=$2
    if [ "$UTF8" -eq 1 ]; then
        bs_symbol="✓"
    else
        bs_symbol="ok"
    fi
    if [ -n "$bs_detail" ]; then
        printf '  %s%s%s %-12s%s\n' "$GREEN" "$bs_symbol" "$RESET" "$bs_label" "$bs_detail"
    else
        printf '  %s%s%s %s\n' "$GREEN" "$bs_symbol" "$RESET" "$bs_label"
    fi
}

block_warn_skipped() {
    printf '  %s!%s %-12s%s\n' "$YELLOW" "$RESET" "skipped" "SHA-256"
}

plain_info() {
    printf 'tfm: %s\n' "$1"
}

plain_warn() {
    printf 'tfm: warning: %s\n' "$1" >&2
}

fail_begin() {
    if [ "$IS_TTY" -eq 1 ]; then
        block_header >&2
        printf '  %s%s%s %s\n' "$RED" "x" "$RESET" "$1" >&2
    else
        printf 'tfm: error: %s\n' "$1" >&2
    fi
}

fail_blank() {
    if [ "$IS_TTY" -eq 1 ]; then
        printf '\n' >&2
    fi
}

fail_line() {
    if [ "$IS_TTY" -eq 1 ]; then
        printf '  %s\n' "$1" >&2
    else
        printf 'tfm: %s\n' "$1" >&2
    fi
}

fail_field() {
    if [ "$IS_TTY" -eq 1 ]; then
        error_field "$1" "$2" >&2
    else
        printf 'tfm: %s: %s\n' "$1" "$2" >&2
    fi
}

fail_promise() {
    if [ "$IS_TTY" -eq 1 ]; then
        printf '\n  %s\n' "$1" >&2
    else
        printf 'tfm: %s\n' "$1" >&2
    fi
}

fail_output_file() {
    fof_file=$1
    [ -f "$fof_file" ] || return 0
    [ -s "$fof_file" ] || return 0
    fail_blank
    while IFS= read -r fof_line || [ -n "$fof_line" ]; do
        fail_line "$fof_line"
    done < "$fof_file"
}

resolve_dir() {
    resolve_dir_raw=$1
    case $resolve_dir_raw in
        "$TILDE")
            resolve_dir_raw=${HOME:-}
            ;;
        \~/*)
            resolve_dir_raw="${HOME:-}/${resolve_dir_raw#??}"
            ;;
    esac
    case $resolve_dir_raw in
        /*) ;;
        *) resolve_dir_raw="${PWD%/}/$resolve_dir_raw" ;;
    esac
    resolve_dir_cur="/"
    resolve_dir_rest=$resolve_dir_raw
    while [ -n "$resolve_dir_rest" ]; do
        resolve_dir_rest=${resolve_dir_rest#/}
        [ -n "$resolve_dir_rest" ] || break
        case $resolve_dir_rest in
            */*)
                resolve_dir_comp=${resolve_dir_rest%%/*}
                resolve_dir_rest=${resolve_dir_rest#*/}
                ;;
            *)
                resolve_dir_comp=$resolve_dir_rest
                resolve_dir_rest=""
                ;;
        esac
        case $resolve_dir_comp in
            ""|".")
                continue
                ;;
            "..")
                if [ "$resolve_dir_cur" != "/" ]; then
                    resolve_dir_cur=${resolve_dir_cur%/*}
                    [ -n "$resolve_dir_cur" ] || resolve_dir_cur="/"
                fi
                continue
                ;;
        esac
        if [ "$resolve_dir_cur" = "/" ]; then
            resolve_dir_cand="/$resolve_dir_comp"
        else
            resolve_dir_cand="$resolve_dir_cur/$resolve_dir_comp"
        fi
        if [ -d "$resolve_dir_cand" ]; then
            if resolve_dir_next=$(CDPATH='' cd -P "$resolve_dir_cand" 2>/dev/null && pwd -P); then
                resolve_dir_cur=$resolve_dir_next
            else
                resolve_dir_cur=$resolve_dir_cand
            fi
        else
            resolve_dir_cur=$resolve_dir_cand
        fi
    done
    if [ -z "$resolve_dir_cur" ]; then
        resolve_dir_cur="/"
    fi
    RESOLVED_DIR=$resolve_dir_cur
}

display_path() {
    display_in=$1
    if [ -n "$HOME_REAL" ]; then
        case $display_in in
            "$HOME_REAL")
                DISPLAY_PATH=$TILDE
                return 0
                ;;
            "$HOME_REAL"/*)
                DISPLAY_PATH="${TILDE}/${display_in#"$HOME_REAL"/}"
                return 0
                ;;
        esac
    fi
    DISPLAY_PATH=$display_in
}

message_path() {
    if [ "$IS_TTY" -eq 1 ]; then
        display_path "$1"
        MESSAGE_PATH=$DISPLAY_PATH
    else
        MESSAGE_PATH=$1
    fi
}

resolve_home() {
    HOME_REAL=""
    if [ -n "${HOME:-}" ]; then
        resolve_dir "$HOME"
        HOME_REAL=$RESOLVED_DIR
    fi
}

resolve_install_location() {
    if [ "$DIR_SET" -eq 1 ]; then
        ril_raw=$DIR_ARG
    elif [ -n "${TFM_INSTALL_DIR:-}" ]; then
        ril_raw=$TFM_INSTALL_DIR
    else
        if [ -z "${HOME:-}" ]; then
            fail_begin "HOME is not set"
            fail_blank
            fail_line "Use --dir DIR or set TFM_INSTALL_DIR."
            exit 1
        fi
        ril_raw="${HOME}/.local/bin"
    fi
    resolve_dir "$ril_raw"
    INSTALL_DIR=$RESOLVED_DIR
    if [ "$INSTALL_DIR" = "/" ]; then
        DEST="/tfm"
    else
        DEST="${INSTALL_DIR%/}/tfm"
    fi
    OLD_EXISTS=0
    if [ -e "$DEST" ] || [ -L "$DEST" ]; then
        OLD_EXISTS=1
    fi
}

install_promise_text() {
    message_path "$DEST"
    if [ "$OLD_EXISTS" -eq 1 ]; then
        printf 'Existing %s was not changed.' "$MESSAGE_PATH"
    else
        printf 'tfm was not installed.'
    fi
}

rename_promise_text() {
    message_path "$DEST"
    if [ "$OLD_EXISTS" -eq 1 ]; then
        printf 'Existing %s remains.' "$MESSAGE_PATH"
    else
        printf 'tfm was not installed.'
    fi
}

validate_version_value() {
    vv_raw=$1
    VALID_TAG=""
    VALID_VERSION=""
    if [ "$vv_raw" = "latest" ]; then
        VALID_TAG="latest"
        VALID_VERSION=""
        return 0
    fi
    case $vv_raw in
        v*)
            VALID_TAG=$vv_raw
            VALID_VERSION=${vv_raw#v}
            ;;
        *)
            VALID_TAG="v$vv_raw"
            VALID_VERSION=$vv_raw
            ;;
    esac
    case $VALID_VERSION in
        ""|-*|*[!A-Za-z0-9._+-]*)
            return 1
            ;;
    esac
    return 0
}

validate_tag() {
    vt_tag=$1
    case $vt_tag in
        v?*)
            vt_rest=${vt_tag#v}
            ;;
        *)
            return 1
            ;;
    esac
    case $vt_rest in
        ""|-*|*[!A-Za-z0-9._+-]*)
            return 1
            ;;
    esac
    return 0
}

detect_platform() {
    if ! command -v uname >/dev/null 2>&1; then
        fail_begin "missing required tools: uname"
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    dp_os=$(uname -s 2>/dev/null) || dp_os=""
    dp_arch_raw=$(uname -m 2>/dev/null) || dp_arch_raw=""
    case $dp_os in
        Linux|linux)
            ;;
        *)
            fail_begin "unsupported system: ${dp_os:-unknown} ${dp_arch_raw:-unknown}"
            fail_blank
            fail_line "Requires Linux x86_64 or aarch64 and glibc 2.35 or newer."
            fail_promise "$(install_promise_text)"
            exit 1
            ;;
    esac
    case $dp_arch_raw in
        x86_64|amd64)
            ARCH="x86_64"
            ;;
        aarch64|arm64)
            ARCH="aarch64"
            ;;
        *)
            fail_begin "unsupported architecture: ${dp_arch_raw:-unknown}"
            fail_blank
            fail_line "Requires Linux x86_64 or aarch64 and glibc 2.35 or newer."
            fail_promise "$(install_promise_text)"
            exit 1
            ;;
    esac

    dp_missing=""
    for dp_tool in sh curl gzip mktemp chmod mv rm mkdir getconf; do
        if ! command -v "$dp_tool" >/dev/null 2>&1; then
            dp_missing="$dp_missing $dp_tool"
        fi
    done
    if [ "$NO_VERIFY" -eq 0 ]; then
        if ! command -v sha256sum >/dev/null 2>&1; then
            dp_missing="$dp_missing sha256sum"
        fi
    fi
    if [ -n "$dp_missing" ]; then
        dp_missing=${dp_missing# }
        fail_begin "missing required tools: $dp_missing"
        fail_blank
        fail_line "Install them and run the installer again."
        fail_promise "$(install_promise_text)"
        exit 1
    fi

    dp_glibc=$(getconf GNU_LIBC_VERSION 2>/dev/null) || dp_glibc=""
    dp_part=""
    case $dp_glibc in
        "glibc "[0-9]*.[0-9]*)
            dp_part=${dp_glibc#glibc }
            ;;
    esac
    dp_valid=1
    dp_major=""
    dp_minor=""
    if [ -n "$dp_part" ]; then
        dp_major=${dp_part%%.*}
        dp_rest=${dp_part#*.}
        dp_minor=${dp_rest%%[!0-9]*}
        case $dp_major in
            ""|*[!0-9]*) dp_valid=0 ;;
        esac
        case $dp_minor in
            ""|*[!0-9]*) dp_valid=0 ;;
        esac
    else
        dp_valid=0
    fi
    if [ "$dp_valid" -eq 0 ]; then
        fail_begin "glibc 2.35 or newer is required"
        fail_blank
        fail_line "Could not determine a supported glibc version (found ${dp_glibc:-none})."
        fail_line "Requires Linux x86_64 or aarch64 and glibc 2.35 or newer."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    GLIBC_VERSION="$dp_major.$dp_minor"
    if [ "$dp_major" -lt 2 ] || { [ "$dp_major" -eq 2 ] && [ "$dp_minor" -lt 35 ]; }; then
        fail_begin "glibc $GLIBC_VERSION is older than 2.35"
        fail_blank
        fail_line "Requires Linux x86_64 or aarch64 and glibc 2.35 or newer."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    PLATFORM_TEXT="linux $ARCH (glibc $GLIBC_VERSION)"
}

resolve_version() {
    if [ "$VERSION_SET" -eq 1 ]; then
        rv_raw=$VERSION_ARG
    elif [ -n "${TFM_VERSION:-}" ]; then
        rv_raw=$TFM_VERSION
    else
        rv_raw=$DEFAULT_RELEASE_TAG
    fi
    if ! validate_version_value "$rv_raw"; then
        usage_error "invalid version '$rv_raw': use letters, digits, '.', '_', '+', '-', or latest"
    fi
    if [ "$rv_raw" = "latest" ]; then
        rv_url="$RELEASE_BASE_URL/latest"
        rv_rc=0
        rv_effective=$(curl -fsSL -o /dev/null -w '%{url_effective}' "$rv_url") || rv_rc=$?
        if [ "$rv_rc" -ne 0 ]; then
            fail_begin "could not resolve latest release"
            fail_blank
            fail_line "curl exited with status $rv_rc while following $rv_url."
            fail_promise "$(install_promise_text)"
            exit 1
        fi
        rv_tag=$rv_effective
        rv_tag=${rv_tag%%\?*}
        rv_tag=${rv_tag%%\#*}
        while [ "${rv_tag%/}" != "$rv_tag" ]; do
            rv_tag=${rv_tag%/}
        done
        rv_tag=${rv_tag##*/}
        if ! validate_tag "$rv_tag"; then
            fail_begin "could not resolve latest release"
            fail_blank
            fail_line "The release redirect did not end in a valid version tag."
            fail_promise "$(install_promise_text)"
            exit 1
        fi
        TAG=$rv_tag
    else
        TAG=$VALID_TAG
    fi
    ASSET_VERSION=${TAG#v}
    ARCHIVE="tfm-${ASSET_VERSION}-linux-${ARCH}.gz"
}

preflight_destination() {
    if [ -d "$DEST" ] && [ ! -L "$DEST" ]; then
        message_path "$DEST"
        fail_begin "a directory already exists at $MESSAGE_PATH"
        fail_blank
        fail_line "Remove it or choose another directory with --dir."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    pf_check=$INSTALL_DIR
    if [ ! -e "$pf_check" ] && [ ! -L "$pf_check" ]; then
        while [ "$pf_check" != "/" ] && [ ! -e "$pf_check" ] && [ ! -L "$pf_check" ]; do
            pf_parent=${pf_check%/*}
            [ -n "$pf_parent" ] || pf_parent="/"
            pf_check=$pf_parent
        done
    fi
    message_path "$INSTALL_DIR"
    pf_dir_display=$MESSAGE_PATH
    if [ ! -d "$pf_check" ]; then
        fail_begin "install directory is not a directory: $pf_dir_display"
        fail_blank
        fail_line "Choose a directory path with --dir."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    if [ ! -w "$pf_check" ] || [ ! -x "$pf_check" ]; then
        fail_begin "install directory is not writable: $pf_dir_display"
        fail_blank
        fail_line "Choose a writable directory with --dir."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
}

render_dry_run() {
    display_path "$DEST"
    rd_display=$DISPLAY_PATH
    if [ -n "$DESKTOP_ENTRY_PATH" ]; then
        rd_desktop=$DESKTOP_ENTRY_PATH
        if ! desktop_enabled; then
            rd_desktop="$rd_desktop (skipped)"
        fi
    else
        rd_desktop="none"
    fi
    if [ "$IS_TTY" -eq 1 ]; then
        block_header
        block_field "version" "$TAG"
        block_field "platform" "$PLATFORM_TEXT"
        block_field "location" "$rd_display"
        block_field "archive" "$ARCHIVE"
        block_field "desktop" "$rd_desktop"
        if [ "$NO_VERIFY" -eq 1 ]; then
            block_field "verify" "skipped"
        else
            block_field "verify" "SHA256SUMS"
        fi
        printf '\n  Dry run. Nothing was changed.\n'
    else
        plain_info "version $TAG"
        plain_info "platform $PLATFORM_TEXT"
        plain_info "location $DEST"
        plain_info "archive $ARCHIVE"
        plain_info "desktop $rd_desktop"
        if [ "$NO_VERIFY" -eq 1 ]; then
            plain_info "verify skipped"
        else
            plain_info "verify SHA256SUMS"
        fi
        plain_info "dry run, nothing changed"
    fi
}

format_size() {
    fs_bytes=$1
    case $fs_bytes in
        ""|*[!0-9]*)
            printf '0 B'
            return 0
            ;;
    esac
    if [ "$fs_bytes" -lt 1000 ]; then
        printf '%s B' "$fs_bytes"
        return 0
    fi
    fs_div=1
    fs_unit=0
    while [ "$fs_unit" -lt 4 ]; do
        fs_next=$((fs_div * 1000))
        if [ "$fs_bytes" -ge "$fs_next" ]; then
            fs_div=$fs_next
            fs_unit=$((fs_unit + 1))
        else
            break
        fi
    done
    case $fs_unit in
        1) fs_suffix="KB" ;;
        2) fs_suffix="MB" ;;
        3) fs_suffix="GB" ;;
        *) fs_suffix="TB" ;;
    esac
    fs_whole=$((fs_bytes / fs_div))
    fs_rem=$((fs_bytes % fs_div))
    fs_tenths=$(( (fs_rem * 10) / fs_div ))
    printf '%s.%s %s' "$fs_whole" "$fs_tenths" "$fs_suffix"
}

trim_spaces() {
    trim_val=$1
    while :; do
        case $trim_val in
            ' '*|'	'*) trim_val=${trim_val#?} ;;
            *) break ;;
        esac
    done
    while :; do
        case $trim_val in
            *' '|*'	'|*"$CR") trim_val=${trim_val%?} ;;
            *) break ;;
        esac
    done
    TRIMMED=$trim_val
}

read_content_length() {
    CONTENT_TOTAL=""
    rcl_file=$1
    [ -f "$rcl_file" ] || return 0
    while IFS= read -r rcl_line || [ -n "$rcl_line" ]; do
        case $rcl_line in
            [Cc][Oo][Nn][Tt][Ee][Nn][Tt]-[Ll][Ee][Nn][Gg][Tt][Hh]:*)
                rcl_val=${rcl_line#*:}
                trim_spaces "$rcl_val"
                rcl_val=$TRIMMED
                case $rcl_val in
                    ""|*[!0-9]*) ;;
                    *) CONTENT_TOTAL=$rcl_val ;;
                esac
                ;;
        esac
    done < "$rcl_file"
}

update_progress() {
    up_bytes=$1
    up_total=$2
    up_size=$(format_size "$up_bytes")
    if [ -n "$up_total" ] && [ "$up_total" -gt 0 ] 2>/dev/null; then
        up_total_size=$(format_size "$up_total")
        up_line="  downloading  $up_size / $up_total_size"
    else
        up_line="  downloading  $up_size"
    fi
    while [ "${#up_line}" -lt "$PROGRESS_WIDTH" ]; do
        up_line="$up_line "
    done
    PROGRESS_WIDTH=${#up_line}
    printf '\r%s' "$up_line"
}

clear_progress_line() {
    [ "$PROGRESS_WIDTH" -gt 0 ] || return 0
    cp_spaces=""
    cp_i=0
    while [ "$cp_i" -lt "$PROGRESS_WIDTH" ]; do
        cp_spaces="${cp_spaces} "
        cp_i=$((cp_i + 1))
    done
    printf '\r%s\r' "$cp_spaces"
    PROGRESS_WIDTH=0
}

fetch_sums() {
    fs_sums_url="$RELEASE_BASE_URL/download/$TAG/SHA256SUMS"
    fs_fetch_rc=0
    curl -fsSL -o "$TMP_DIR/SHA256SUMS" "$fs_sums_url" 2>"$TMP_DIR/curl.err" || fs_fetch_rc=$?
    if [ "$fs_fetch_rc" -ne 0 ]; then
        if [ "$fs_fetch_rc" -eq 22 ]; then
            fail_begin "could not find release $TAG"
            fail_blank
            fail_line "There is no SHA256SUMS in that release."
            fail_line "There is no $ARCHIVE in that release."
            fail_line "Check available versions at $RELEASES_URL"
        else
            fail_begin "could not download SHA256SUMS for $TAG"
            fail_output_file "$TMP_DIR/curl.err"
            fail_line "curl exited with status $fs_fetch_rc."
        fi
        fail_promise "$(install_promise_text)"
        exit 1
    fi

    SUM_EXPECTED=""
    SUM_COUNT=0
    fse_hash=""
    fse_name=""
    while IFS=' 	' read -r fse_hash fse_name || [ -n "${fse_hash:-}" ]; do
        if [ "${fse_name:-}" = "$ARCHIVE" ]; then
            SUM_COUNT=$((SUM_COUNT + 1))
            SUM_EXPECTED=$fse_hash
        fi
    done < "$TMP_DIR/SHA256SUMS"
    if [ "$SUM_COUNT" -eq 0 ]; then
        fail_begin "could not find $ARCHIVE in SHA256SUMS for $TAG"
        fail_blank
        fail_line "Release $TAG has no checksum entry for $ARCHIVE."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    if [ "$SUM_COUNT" -gt 1 ]; then
        fail_begin "could not read SHA256SUMS for $TAG"
        fail_blank
        fail_line "Multiple entries name $ARCHIVE."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
}

download_archive() {
    dl_url="$RELEASE_BASE_URL/download/$TAG/$ARCHIVE"
    dl_path="$TMP_DIR/$ARCHIVE"
    if [ "$IS_TTY" -eq 0 ]; then
        plain_info "downloading $ARCHIVE"
    fi
    if [ "$IS_TTY" -eq 1 ]; then
        PROGRESS_WIDTH=0
        curl -fsSL -D "$TMP_DIR/headers" -o "$dl_path" "$dl_url" 2>"$TMP_DIR/curl.err" &
        CURL_PID=$!
        update_progress 0 ""
        while kill -0 "$CURL_PID" 2>/dev/null; do
            dl_bytes=0
            if [ -f "$dl_path" ] && command -v wc >/dev/null 2>&1; then
                dl_wc=$(wc -c < "$dl_path" 2>/dev/null) || dl_wc=""
                trim_spaces "$dl_wc"
                dl_wc=$TRIMMED
                case $dl_wc in
                    ""|*[!0-9]*) ;;
                    *) dl_bytes=$dl_wc ;;
                esac
            fi
            read_content_length "$TMP_DIR/headers"
            update_progress "$dl_bytes" "$CONTENT_TOTAL"
            if command -v sleep >/dev/null 2>&1; then
                sleep 0.1 2>/dev/null || sleep 1 2>/dev/null || :
            fi
        done
        dl_rc=0
        wait "$CURL_PID" || dl_rc=$?
        CURL_PID=""
        clear_progress_line
    else
        curl -fsSL -o "$dl_path" "$dl_url" 2>"$TMP_DIR/curl.err" &
        CURL_PID=$!
        dl_rc=0
        wait "$CURL_PID" || dl_rc=$?
        CURL_PID=""
    fi
    if [ "$dl_rc" -ne 0 ]; then
        if [ "$dl_rc" -eq 22 ]; then
            fail_begin "could not find release $TAG"
            fail_blank
            fail_line "There is no $ARCHIVE in that release."
            fail_line "Check available versions at $RELEASES_URL"
        else
            fail_begin "could not download $ARCHIVE"
            fail_output_file "$TMP_DIR/curl.err"
            fail_line "curl exited with status $dl_rc."
        fi
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    dl_bytes=0
    if command -v wc >/dev/null 2>&1; then
        dl_wc=$(wc -c < "$dl_path" 2>/dev/null) || dl_wc=""
        trim_spaces "$dl_wc"
        dl_wc=$TRIMMED
        case $dl_wc in
            ""|*[!0-9]*) ;;
            *) dl_bytes=$dl_wc ;;
        esac
    fi
    DOWNLOAD_SIZE=$(format_size "$dl_bytes")
    if [ "$IS_TTY" -eq 0 ]; then
        plain_info "downloaded $DOWNLOAD_SIZE"
    fi
}

verify_checksum() {
    if ! command -v sha256sum >/dev/null 2>&1; then
        fail_begin "missing required tools: sha256sum"
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    vc_rc=0
    vc_out=$(sha256sum "$TMP_DIR/$ARCHIVE" 2>"$TMP_DIR/sha.err") || vc_rc=$?
    if [ "$vc_rc" -ne 0 ]; then
        fail_begin "could not compute SHA-256 for $ARCHIVE"
        fail_output_file "$TMP_DIR/sha.err"
        fail_line "sha256sum exited with status $vc_rc."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    vc_actual=${vc_out%%[ 	]*}
    if [ "$vc_actual" != "$SUM_EXPECTED" ]; then
        fail_begin "could not verify $ARCHIVE"
        fail_blank
        fail_field "expected" "$SUM_EXPECTED"
        fail_field "actual" "$vc_actual"
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    if [ "$IS_TTY" -eq 0 ]; then
        plain_info "verified SHA-256"
    fi
}

extract_and_smoke() {
    es_rc=0
    gzip -dc "$TMP_DIR/$ARCHIVE" > "$TMP_DIR/tfm" 2>"$TMP_DIR/gzip.err" || es_rc=$?
    if [ "$es_rc" -ne 0 ]; then
        fail_begin "could not decompress $ARCHIVE"
        fail_output_file "$TMP_DIR/gzip.err"
        fail_line "gzip exited with status $es_rc."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    es_rc=0
    chmod 0755 "$TMP_DIR/tfm" 2>"$TMP_DIR/chmod.err" || es_rc=$?
    if [ "$es_rc" -ne 0 ]; then
        fail_begin "could not prepare $ARCHIVE"
        fail_output_file "$TMP_DIR/chmod.err"
        fail_line "chmod exited with status $es_rc."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    es_rc=0
    es_out=$(CDPATH='' cd "$TMP_DIR" && ./tfm --version </dev/null 2>"$TMP_DIR/smoke.err") || es_rc=$?
    if [ "$es_rc" -ne 0 ]; then
        fail_begin "could not run tfm from $ARCHIVE"
        fail_output_file "$TMP_DIR/smoke.err"
        if [ -n "$es_out" ]; then
            fail_line "$es_out"
        fi
        fail_line "tfm --version exited with status $es_rc."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    es_expected="tfm $TAG"
    if [ "$es_out" != "$es_expected" ]; then
        fail_begin "unexpected version from $ARCHIVE"
        fail_blank
        fail_field "reported" "$es_out"
        fail_field "expected" "$es_expected"
        fail_promise "$(install_promise_text)"
        exit 1
    fi
}

install_binary() {
    message_path "$INSTALL_DIR"
    ib_display_dir=$MESSAGE_PATH
    OLD_BINARY_GZIP=""
    if [ -f "$DEST" ] && [ ! -L "$DEST" ] && [ -n "$TMP_DIR" ] &&
        is_regular_file "$INSTALL_DIR/terminal-file-manager"; then
        if gzip -c "$DEST" > "$TMP_DIR/tfm-old.gz" 2>/dev/null; then
            OLD_BINARY_GZIP="$TMP_DIR/tfm-old.gz"
        fi
    fi
    ib_rc=0
    mkdir -p "$INSTALL_DIR" 2>"$TMP_DIR/mkdir.err" || ib_rc=$?
    if [ "$ib_rc" -ne 0 ]; then
        fail_begin "could not write install directory $ib_display_dir"
        fail_output_file "$TMP_DIR/mkdir.err"
        fail_line "mkdir exited with status $ib_rc."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    ib_rc=0
    STAGE_PATH=$(mktemp "$INSTALL_DIR/.tfm.XXXXXX" 2>"$TMP_DIR/stage-mktemp.err") || ib_rc=$?
    if [ "$ib_rc" -ne 0 ] || [ -z "$STAGE_PATH" ]; then
        fail_begin "could not write install directory $ib_display_dir"
        fail_output_file "$TMP_DIR/stage-mktemp.err"
        fail_line "mktemp exited with status $ib_rc."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    ib_rc=0
    gzip -dc "$TMP_DIR/$ARCHIVE" > "$STAGE_PATH" 2>"$TMP_DIR/stage.err" || ib_rc=$?
    if [ "$ib_rc" -ne 0 ]; then
        fail_begin "could not write install directory $ib_display_dir"
        fail_output_file "$TMP_DIR/stage.err"
        fail_line "gzip exited with status $ib_rc."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    ib_rc=0
    chmod 0755 "$STAGE_PATH" 2>"$TMP_DIR/stage.err" || ib_rc=$?
    if [ "$ib_rc" -ne 0 ]; then
        fail_begin "could not write install directory $ib_display_dir"
        fail_output_file "$TMP_DIR/stage.err"
        fail_line "chmod exited with status $ib_rc."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    ib_rc=0
    mv -f "$STAGE_PATH" "$DEST" 2>"$TMP_DIR/mv.err" || ib_rc=$?
    if [ "$ib_rc" -ne 0 ]; then
        fail_begin "could not write install directory $ib_display_dir"
        fail_output_file "$TMP_DIR/mv.err"
        fail_line "mv exited with status $ib_rc."
        fail_promise "$(rename_promise_text)"
        exit 1
    fi
    STAGE_PATH=""
}

compute_path_status() {
    ps_dir_present=0
    ps_found=0
    ps_first=""
    if [ -n "${PATH:-}" ]; then
        ps_rest=$PATH
        while :; do
            case $ps_rest in
                *:*)
                    ps_entry=${ps_rest%%:*}
                    ps_rest=${ps_rest#*:}
                    ps_more=1
                    ;;
                *)
                    ps_entry=$ps_rest
                    ps_more=0
                    ;;
            esac
            if [ -z "$ps_entry" ]; then
                ps_entry="."
            fi
            resolve_dir "$ps_entry"
            ps_dir=$RESOLVED_DIR
            if [ "$ps_dir" = "$INSTALL_DIR" ]; then
                ps_dir_present=1
            fi
            if [ "$ps_found" -eq 0 ]; then
                if [ "$ps_dir" = "/" ]; then
                    ps_candidate="/tfm"
                else
                    ps_candidate="${ps_dir%/}/tfm"
                fi
                if [ -f "$ps_candidate" ] && [ -x "$ps_candidate" ]; then
                    ps_first=$ps_candidate
                    ps_found=1
                fi
            fi
            [ "$ps_more" -eq 1 ] || break
        done
    fi
    PATH_OTHER=""
    if [ "$ps_found" -eq 1 ] && [ "$ps_first" = "$DEST" ]; then
        PATH_STATUS="selected"
    elif [ "$ps_dir_present" -eq 1 ] && [ "$ps_found" -eq 1 ]; then
        PATH_STATUS="shadow"
        PATH_OTHER=$ps_first
    else
        PATH_STATUS="absent"
    fi
}

detect_shell() {
    ds_base=${SHELL:-}
    ds_base=${ds_base##*/}
    case $ds_base in
        bash|zsh|fish) SHELL_NAME=$ds_base ;;
        *) SHELL_NAME="unknown" ;;
    esac
}

shell_rc_text() {
    case $SHELL_NAME in
        bash) SHELL_RC="${TILDE}/.bashrc" ;;
        zsh) SHELL_RC="${TILDE}/.zshrc" ;;
        fish) SHELL_RC="${TILDE}/.config/fish/config.fish" ;;
        *) SHELL_RC="your shell startup file" ;;
    esac
}

dq_escape() {
    dq_in=$1
    dq_out=""
    while [ -n "$dq_in" ]; do
        dq_rest=${dq_in#?}
        dq_ch=${dq_in%"$dq_rest"}
        case $dq_ch in
            "\\") dq_out="${dq_out}\\" ;;
            '"') dq_out="${dq_out}\"" ;;
            '$') dq_out="${dq_out}\$" ;;
            '`') dq_out="${dq_out}\`" ;;
            *) dq_out="${dq_out}${dq_ch}" ;;
        esac
        dq_in=$dq_rest
    done
    DQ_ESCAPED=$dq_out
}

export_path_expr() {
    ep_dir=$1
    if [ -n "$HOME_REAL" ]; then
        if [ "$ep_dir" = "$HOME_REAL" ]; then
            EXPORT_PATH="\$HOME"
            return 0
        fi
        case $ep_dir in
            "$HOME_REAL"/*)
                ep_suffix=${ep_dir#"$HOME_REAL"/}
                dq_escape "$ep_suffix"
                EXPORT_PATH="\$HOME/$DQ_ESCAPED"
                return 0
                ;;
        esac
    fi
    dq_escape "$ep_dir"
    EXPORT_PATH=$DQ_ESCAPED
}

shell_command_for_path() {
    sc_display=$1
    case $SHELL_NAME in
        fish)
            case $sc_display in
                *[!A-Za-z0-9._/~-]*)
                    export_path_expr "$INSTALL_DIR"
                    SHELL_COMMAND="fish_add_path \"$EXPORT_PATH\""
                    ;;
                *)
                    SHELL_COMMAND="fish_add_path $sc_display"
                    ;;
            esac
            ;;
        *)
            export_path_expr "$INSTALL_DIR"
            SHELL_COMMAND="export PATH=\"$EXPORT_PATH:\$PATH\""
            ;;
    esac
}

render_path_block() {
    detect_shell
    shell_rc_text
    display_path "$INSTALL_DIR"
    rpb_dir_display=$DISPLAY_PATH
    case $PATH_STATUS in
        selected)
            printf '  Run: tfm\n'
            ;;
        absent)
            shell_command_for_path "$rpb_dir_display"
            printf '  Next: add %s to PATH, then open a new terminal\n\n' "$rpb_dir_display"
            printf '    %s\n\n' "$SHELL_COMMAND"
            case $SHELL_NAME in
                unknown)
                    printf '  Add that line to your shell startup file to keep it.\n'
                    ;;
                *)
                    printf '  Add that line to %s to keep it.\n' "$SHELL_RC"
                    ;;
            esac
            ;;
        shadow)
            display_path "$DEST"
            rpb_dest_display=$DISPLAY_PATH
            display_path "$PATH_OTHER"
            rpb_other_display=$DISPLAY_PATH
            printf '  Next: another tfm comes first on PATH\n\n'
            printf '  %s%-11s%s%s\n' "$DIM" "installed" "$RESET" "$rpb_dest_display"
            printf '  %s%-11s%s%s\n' "$DIM" "on PATH" "$RESET" "$rpb_other_display"
            ;;
    esac
}

render_plain_path_result() {
    detect_shell
    shell_rc_text
    case $PATH_STATUS in
        selected)
            plain_info "run tfm"
            ;;
        absent)
            case $SHELL_NAME in
                bash)
                    plain_info "add $INSTALL_DIR to PATH (see ~/.bashrc)"
                    ;;
                zsh)
                    plain_info "add $INSTALL_DIR to PATH (see ~/.zshrc)"
                    ;;
                fish)
                    plain_info "run fish_add_path $INSTALL_DIR (see ~/.config/fish/config.fish)"
                    ;;
                *)
                    plain_info "add $INSTALL_DIR to PATH (see your shell startup file)"
                    ;;
            esac
            ;;
        shadow)
            plain_info "PATH uses $PATH_OTHER; installed $DEST"
            ;;
    esac
}

render_tty_install_result() {
    display_path "$DEST"
    rt_display=$DISPLAY_PATH
    block_header
    block_field "version" "$TAG"
    block_field "platform" "$PLATFORM_TEXT"
    block_field "location" "$rt_display"
    printf '\n'
    block_success "downloaded" "$DOWNLOAD_SIZE"
    if [ "$NO_VERIFY" -eq 1 ]; then
        block_warn_skipped >&2
    else
        block_success "verified" "SHA-256"
    fi
    block_success "installed" ""
    if [ "$DESKTOP_STATUS" = "ok" ]; then
        block_success "desktop" "$DESKTOP_DISPLAY"
    elif [ "$DESKTOP_STATUS" = "skipped" ]; then
        block_success "desktop" "skipped"
    fi
    printf '\n'
    render_path_block
}

cmd_install() {
    detect_platform
    resolve_version
    preflight_destination
    build_data_paths
    if [ "$IS_TTY" -eq 0 ] && [ "$DRY_RUN" -eq 0 ]; then
        plain_info "installing $TAG for linux $ARCH (glibc $GLIBC_VERSION)"
    fi
    if [ "$DRY_RUN" -eq 1 ]; then
        render_dry_run
        legacy_cleanup 1
        return 0
    fi
    tmp_rc=0
    TMP_DIR=$(mktemp -d "${TMPDIR:-/tmp}/tfm-install.XXXXXX") || tmp_rc=$?
    if [ "$tmp_rc" -ne 0 ] || [ -z "$TMP_DIR" ]; then
        fail_begin "could not create temporary directory"
        fail_blank
        fail_line "mktemp exited with status $tmp_rc."
        fail_promise "$(install_promise_text)"
        exit 1
    fi
    if [ "$NO_VERIFY" -eq 0 ]; then
        fetch_sums
    fi
    download_archive
    if [ "$NO_VERIFY" -eq 1 ]; then
        if [ "$IS_TTY" -eq 0 ]; then
            plain_warn "SHA-256 skipped"
        fi
    else
        verify_checksum
    fi
    extract_and_smoke
    install_binary
    legacy_cleanup 0
    install_desktop
    if [ "$IS_TTY" -eq 0 ]; then
        plain_info "installed $DEST"
        if [ "$DESKTOP_STATUS" = "ok" ]; then
            plain_info "desktop $DESKTOP_DETAIL"
        elif [ "$DESKTOP_STATUS" = "skipped" ]; then
            plain_info "desktop skipped"
        fi
    fi
    compute_path_status
    if [ "$IS_TTY" -eq 1 ]; then
        render_tty_install_result
    else
        render_plain_path_result
    fi
    return 0
}

append_list_value() {
    alv_list=$1
    alv_value=$2
    if [ -z "$alv_list" ]; then
        ALV_RESULT=$alv_value
    else
        ALV_RESULT="${alv_list}
${alv_value}"
    fi
}

resolve_data_base() {
    rdb_xdg=$1
    rdb_fallback=$2
    rdb_base=""
    if [ -n "$rdb_xdg" ]; then
        case $rdb_xdg in
            /*)
                resolve_dir "$rdb_xdg"
                rdb_base=$RESOLVED_DIR
                ;;
        esac
    fi
    if [ -z "$rdb_base" ] && [ -n "$HOME_REAL" ]; then
        if [ "$HOME_REAL" = "/" ]; then
            rdb_base="/${rdb_fallback#/}"
        else
            rdb_base="${HOME_REAL%/}/${rdb_fallback#/}"
        fi
    fi
    if [ -n "$rdb_base" ]; then
        DATA_BASE_PATH=$rdb_base
        if [ "$rdb_base" = "/" ]; then
            DATA_CHILD_PATH="/tfm"
        else
            DATA_CHILD_PATH="${rdb_base%/}/tfm"
        fi
    else
        DATA_BASE_PATH=""
        DATA_CHILD_PATH=""
    fi
}

join_base() {
    jb_base=$1
    jb_rel=$2
    if [ "$jb_base" = "/" ]; then
        PATH_JOIN="/$jb_rel"
    else
        PATH_JOIN="${jb_base%/}/$jb_rel"
    fi
}

build_data_paths() {
    resolve_data_base "${XDG_CONFIG_HOME:-}" ".config"
    DATA_CONFIG=$DATA_CHILD_PATH
    DATA_CONFIG_BASE=$DATA_BASE_PATH
    resolve_data_base "${XDG_DATA_HOME:-}" ".local/share"
    DATA_DATA=$DATA_CHILD_PATH
    DATA_DATA_BASE=$DATA_BASE_PATH
    resolve_data_base "${XDG_STATE_HOME:-}" ".local/state"
    DATA_STATE=$DATA_CHILD_PATH
    DATA_STATE_BASE=$DATA_BASE_PATH
    resolve_data_base "${XDG_CACHE_HOME:-}" ".cache"
    DATA_CACHE=$DATA_CHILD_PATH
    DATA_CACHE_BASE=$DATA_BASE_PATH

    DESKTOP_APPS=""
    DESKTOP_ENTRY_PATH=""
    DESKTOP_HICOLOR_ICON=""
    DESKTOP_BARE_ICON=""
    DESKTOP_SERVICE_FILE=""
    DESKTOP_CONFIG_MIMEAPPS=""
    DESKTOP_DATA_MIMEAPPS=""
    DESKTOP_STATE_DIR=""
    DESKTOP_RECORD_PATH=""
    LEGACY_MARKER_PATH=""
    LEGACY_PREV_PATH=""
    LEGACY_INSTALL_JSON=""
    if [ -n "$DATA_DATA_BASE" ]; then
        join_base "$DATA_DATA_BASE" "applications"
        DESKTOP_APPS=$PATH_JOIN
        DESKTOP_ENTRY_PATH="$DESKTOP_APPS/tfm.desktop"
        join_base "$DATA_DATA_BASE" "icons/hicolor/scalable/apps/tfm.svg"
        DESKTOP_HICOLOR_ICON=$PATH_JOIN
        join_base "$DATA_DATA_BASE" "icons/tfm.svg"
        DESKTOP_BARE_ICON=$PATH_JOIN
        join_base "$DATA_DATA_BASE" "dbus-1/services/org.freedesktop.FileManager1.service"
        DESKTOP_SERVICE_FILE=$PATH_JOIN
        join_base "$DATA_DATA_BASE" "applications/mimeapps.list"
        DESKTOP_DATA_MIMEAPPS=$PATH_JOIN
        join_base "$DATA_DATA_BASE" "tfm/install.json"
        LEGACY_INSTALL_JSON=$PATH_JOIN
    fi
    if [ -n "$DATA_STATE_BASE" ]; then
        join_base "$DATA_STATE_BASE" "tfm"
        DESKTOP_STATE_DIR=$PATH_JOIN
        DESKTOP_RECORD_PATH="$DESKTOP_STATE_DIR/default-manager.json"
        LEGACY_MARKER_PATH="$DESKTOP_STATE_DIR/default-file-manager"
        LEGACY_PREV_PATH="$DESKTOP_STATE_DIR/default-file-manager.prev"
    fi
    if [ -n "$DATA_CONFIG_BASE" ]; then
        join_base "$DATA_CONFIG_BASE" "mimeapps.list"
        DESKTOP_CONFIG_MIMEAPPS=$PATH_JOIN
    fi
}

desktop_enabled() {
    if [ "$NO_DESKTOP" -eq 1 ]; then
        return 1
    fi
    if [ "${TFM_NO_DESKTOP:-}" = "1" ]; then
        return 1
    fi
    return 0
}

is_regular_file() {
    [ -f "$1" ] && [ ! -L "$1" ]
}

file_contains() {
    fc_path=$1
    fc_needle=$2
    [ -f "$fc_path" ] || return 1
    while IFS= read -r fc_line || [ -n "$fc_line" ]; do
        case $fc_line in
            *"$fc_needle"*) return 0 ;;
        esac
    done < "$fc_path"
    return 1
}

is_old_desktop_entry() {
    iod_path=$1
    [ -f "$iod_path" ] || return 1
    file_contains "$iod_path" "Name=tfm" || return 1
    file_contains "$iod_path" "Icon=tfm" || return 1
    file_contains "$iod_path" "MimeType=inode/directory;" || return 1
    if file_contains "$iod_path" "X-Tfm-Managed=true"; then
        return 1
    fi
    return 0
}

is_old_tfm_icon() {
    ioi_path=$1
    [ -f "$ioi_path" ] || return 1
    while IFS= read -r ioi_line || [ -n "$ioi_line" ]; do
        case $ioi_line in
            *"tfm logo"*|*"3.9 5.9 18.35 14.95"*|*"folder + >_ prompt"*) return 0 ;;
        esac
    done < "$ioi_path"
    return 1
}

is_tfm_service_file() {
    its_path=$1
    [ -f "$its_path" ] || return 1
    file_contains "$its_path" "Name=org.freedesktop.FileManager1" || return 1
    file_contains "$its_path" "--filemanager-service" || return 1
    return 0
}

is_old_install_json() {
    ioj_path=$1
    [ -f "$ioj_path" ] || return 1
    file_contains "$ioj_path" '"channel"' || return 1
    file_contains "$ioj_path" '"version"' || return 1
    file_contains "$ioj_path" '"dest"' || return 1
    file_contains "$ioj_path" '"installedAt"' || return 1
    return 0
}

legacy_valid_prev() {
    lvp_value=$1
    [ -n "$lvp_value" ] || return 1
    case $lvp_value in
        -*) return 1 ;;
        *.desktop) ;;
        *) return 1 ;;
    esac
    case $lvp_value in
        *"	"*|*"$CR"*) return 1 ;;
    esac
    case $lvp_value in
        /*)
            [ "${#lvp_value}" -le 4096 ] || return 1
            return 0
            ;;
    esac
    [ "${#lvp_value}" -le 255 ] || return 1
    case $lvp_value in
        *[!A-Za-z0-9._@+-]*) return 1 ;;
    esac
    return 0
}

json_escape() {
    je_in=$1
    je_out=""
    while [ -n "$je_in" ]; do
        je_rest=${je_in#?}
        je_ch=${je_in%"$je_rest"}
        case $je_ch in
            "\\") je_out="${je_out}\\\\" ;;
            '"') je_out="${je_out}\\\"" ;;
            "$CR") je_out="${je_out}\\r" ;;
            *) je_out="${je_out}${je_ch}" ;;
        esac
        je_in=$je_rest
    done
    JE_ESCAPED=$je_out
}

write_atomic_text() {
    wat_path=$1
    wat_content=$2
    wat_mode=$3
    wat_parent=${wat_path%/*}
    [ -n "$wat_parent" ] || wat_parent="."
    if ! mkdir -p "$wat_parent" 2>/dev/null; then
        plain_warn "couldn't create $wat_parent"
        return 1
    fi
    wat_rc=0
    wat_tmp=$(mktemp "$wat_parent/.tfm-desktop.XXXXXX" 2>/dev/null) || wat_rc=$?
    if [ "$wat_rc" -ne 0 ] || [ -z "$wat_tmp" ]; then
        plain_warn "couldn't write $wat_path"
        return 1
    fi
    if printf '%s' "$wat_content" > "$wat_tmp" 2>/dev/null &&
        chmod "$wat_mode" "$wat_tmp" 2>/dev/null &&
        mv -f "$wat_tmp" "$wat_path" 2>/dev/null; then
        return 0
    fi
    rm -f "$wat_tmp" 2>/dev/null || :
    plain_warn "couldn't write $wat_path"
    return 1
}

legacy_remove_file() {
    lrf_path=$1
    [ -e "$lrf_path" ] || [ -L "$lrf_path" ] || return 0
    lrf_rc=0
    rm -f "$lrf_path" 2>/dev/null || lrf_rc=$?
    if [ "$lrf_rc" -ne 0 ] || [ -e "$lrf_path" ] || [ -L "$lrf_path" ]; then
        plain_warn "couldn't remove legacy $lrf_path"
    fi
}

refresh_desktop_caches() {
    if [ -n "$DESKTOP_APPS" ] && command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "$DESKTOP_APPS" >/dev/null 2>&1 || :
    fi
    if [ -n "$DATA_DATA_BASE" ] && command -v gtk-update-icon-cache >/dev/null 2>&1; then
        join_base "$DATA_DATA_BASE" "icons/hicolor"
        rdc_icons=$PATH_JOIN
        gtk-update-icon-cache -f -t "$rdc_icons" >/dev/null 2>&1 || :
    fi
}

files_equal() {
    fe_left=$1
    fe_right=$2
    if command -v cmp >/dev/null 2>&1; then
        cmp -s "$fe_left" "$fe_right"
        return $?
    fi
    if command -v sha256sum >/dev/null 2>&1; then
        fe_a=$(sha256sum < "$fe_left" 2>/dev/null) || return 1
        fe_b=$(sha256sum < "$fe_right" 2>/dev/null) || return 1
        [ "$fe_a" = "$fe_b" ] && return 0
    fi
    return 1
}

legacy_prepare_old_binary() {
    LEGACY_OLD_BINARY=""
    if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
        if is_regular_file "$DEST"; then
            LEGACY_OLD_BINARY=$DEST
        fi
        return 0
    fi
    if [ -n "$OLD_BINARY_GZIP" ] && [ -f "$OLD_BINARY_GZIP" ] && [ -n "$TMP_DIR" ]; then
        if gzip -dc "$OLD_BINARY_GZIP" > "$TMP_DIR/tfm-old" 2>/dev/null; then
            LEGACY_OLD_BINARY="$TMP_DIR/tfm-old"
        fi
    fi
}

legacy_terminal_link_owned() {
    ltl_path=$1
    [ -L "$ltl_path" ] || return 1
    command -v readlink >/dev/null 2>&1 || return 1
    ltl_target=$(readlink "$ltl_path" 2>/dev/null) || return 1
    case $ltl_target in
        "$DEST"|"tfm"|"./tfm"|"$INSTALL_DIR/tfm") return 0 ;;
    esac
    return 1
}

legacy_copy_owned() {
    lco_path=$1
    is_regular_file "$lco_path" || return 1
    [ -n "$LEGACY_OLD_BINARY" ] || return 1
    [ -f "$LEGACY_OLD_BINARY" ] || return 1
    files_equal "$lco_path" "$LEGACY_OLD_BINARY"
}

read_first_line() {
    rfl_path=$1
    rfl_value=""
    if [ -f "$rfl_path" ]; then
        if IFS= read -r rfl_value < "$rfl_path" 2>/dev/null; then
            :
        else
            rfl_value=""
        fi
    fi
    trim_spaces "$rfl_value"
    LEGACY_LINE_VALUE=$TRIMMED
}

mimeapps_has_tfm_line() {
    maht_path=$1
    [ -f "$maht_path" ] || return 1
    while IFS= read -r maht_line || [ -n "$maht_line" ]; do
        trim_spaces "$maht_line"
        if [ "$TRIMMED" = "inode/directory=tfm.desktop" ]; then
            return 0
        fi
    done < "$maht_path"
    return 1
}

mimeapps_file_directory_default() {
    mafdd_path=$1
    [ -f "$mafdd_path" ] || return 1
    mafdd_section=""
    while IFS= read -r mafdd_line || [ -n "$mafdd_line" ]; do
        trim_spaces "$mafdd_line"
        case $TRIMMED in
            '['*']')
                mafdd_section=$TRIMMED
                ;;
            inode/directory=*)
                [ "$mafdd_section" = "[Default Applications]" ] || continue
                mafdd_value=${TRIMMED#inode/directory=}
                mafdd_first=${mafdd_value%%;*}
                trim_spaces "$mafdd_first"
                if [ -n "$TRIMMED" ]; then
                    FILE_DIRECTORY_DEFAULT=$TRIMMED
                    return 0
                fi
                ;;
        esac
    done < "$mafdd_path"
    return 1
}

mimeapps_dir_directory_default() {
    mad_path=$1
    [ -d "$mad_path" ] || return 1
    mad_desktops=${XDG_CURRENT_DESKTOP:-}
    while [ -n "$mad_desktops" ]; do
        mad_desktop=${mad_desktops%%:*}
        case $mad_desktops in
            *:*) mad_desktops=${mad_desktops#*:} ;;
            *) mad_desktops="" ;;
        esac
        [ -n "$mad_desktop" ] || continue
        mad_lower=$mad_desktop
        if command -v tr >/dev/null 2>&1; then
            mad_lower=$(printf '%s' "$mad_desktop" | LC_ALL=C tr 'A-Z' 'a-z')
        fi
        if [ -f "$mad_path/$mad_lower-mimeapps.list" ] &&
            mimeapps_file_directory_default "$mad_path/$mad_lower-mimeapps.list"; then
            EXPLICIT_DIRECTORY_DEFAULT=$FILE_DIRECTORY_DEFAULT
            return 0
        fi
    done
    if [ -f "$mad_path/mimeapps.list" ] && mimeapps_file_directory_default "$mad_path/mimeapps.list"; then
        EXPLICIT_DIRECTORY_DEFAULT=$FILE_DIRECTORY_DEFAULT
        return 0
    fi
    return 1
}

data_dir_directory_default() {
    dadd_dir=$1
    [ -n "$dadd_dir" ] || return 1
    if [ -f "$dadd_dir/applications/mimeapps.list" ] &&
        mimeapps_file_directory_default "$dadd_dir/applications/mimeapps.list"; then
        EXPLICIT_DIRECTORY_DEFAULT=$FILE_DIRECTORY_DEFAULT
        return 0
    fi
    if [ -f "$dadd_dir/applications/defaults.list" ] &&
        mimeapps_file_directory_default "$dadd_dir/applications/defaults.list"; then
        EXPLICIT_DIRECTORY_DEFAULT=$FILE_DIRECTORY_DEFAULT
        return 0
    fi
    return 1
}

config_dirs_directory_default() {
    ccdd_rest=${XDG_CONFIG_DIRS:-/etc/xdg}
    while [ -n "$ccdd_rest" ]; do
        ccdd_dir=${ccdd_rest%%:*}
        case $ccdd_rest in
            *:*) ccdd_rest=${ccdd_rest#*:} ;;
            *) ccdd_rest="" ;;
        esac
        [ -n "$ccdd_dir" ] || continue
        case $ccdd_dir in
            /*) ;;
            *) continue ;;
        esac
        if mimeapps_dir_directory_default "$ccdd_dir"; then
            return 0
        fi
    done
    return 1
}

data_dirs_directory_default() {
    dddd_rest=${XDG_DATA_DIRS:-/usr/local/share:/usr/share}
    while [ -n "$dddd_rest" ]; do
        dddd_dir=${dddd_rest%%:*}
        case $dddd_rest in
            *:*) dddd_rest=${dddd_rest#*:} ;;
            *) dddd_rest="" ;;
        esac
        [ -n "$dddd_dir" ] || continue
        case $dddd_dir in
            /*) ;;
            *) continue ;;
        esac
        if data_dir_directory_default "$dddd_dir"; then
            return 0
        fi
    done
    return 1
}

explicit_mimeapps_directory_default() {
    EXPLICIT_DIRECTORY_DEFAULT=""
    if [ -n "$DATA_CONFIG_BASE" ] && mimeapps_dir_directory_default "$DATA_CONFIG_BASE"; then
        return 0
    fi
    if config_dirs_directory_default; then
        return 0
    fi
    if [ -n "$DATA_DATA_BASE" ] && data_dir_directory_default "$DATA_DATA_BASE"; then
        return 0
    fi
    if data_dirs_directory_default; then
        return 0
    fi
    return 1
}

legacy_probe_default() {
    explicit_mimeapps_directory_default
    LEGACY_TFM_DEFAULT=0
    if [ "$EXPLICIT_DIRECTORY_DEFAULT" = "tfm.desktop" ]; then
        LEGACY_TFM_DEFAULT=1
    fi
}

legacy_plan_remove() {
    printf 'tfm: would remove %s\n' "$1"
}

legacy_import_marker() {
    lim_marker=0
    lim_prev=0
    if [ -n "$LEGACY_MARKER_PATH" ] && { [ -e "$LEGACY_MARKER_PATH" ] || [ -L "$LEGACY_MARKER_PATH" ]; }; then
        lim_marker=1
    fi
    if [ -n "$LEGACY_PREV_PATH" ] && { [ -e "$LEGACY_PREV_PATH" ] || [ -L "$LEGACY_PREV_PATH" ]; }; then
        lim_prev=1
    fi
    if [ "$lim_marker" -eq 0 ] && [ "$lim_prev" -eq 0 ]; then
        if [ "$LEGACY_TFM_DEFAULT" -eq 1 ] && [ -n "$DESKTOP_RECORD_PATH" ] && [ ! -e "$DESKTOP_RECORD_PATH" ]; then
            : # live tfm default without old files still gets an accepted record below
        else
            return 0
        fi
    fi
    if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
        if [ "$lim_marker" -eq 1 ]; then
            printf 'tfm: would migrate legacy %s\n' "$LEGACY_MARKER_PATH"
        fi
        if [ "$lim_prev" -eq 1 ]; then
            legacy_plan_remove "$LEGACY_PREV_PATH"
        fi
        return 0
    fi
    lim_ok=1
    if [ -n "$DESKTOP_RECORD_PATH" ] && [ ! -e "$DESKTOP_RECORD_PATH" ]; then
        lim_answer=""
        if [ "$LEGACY_TFM_DEFAULT" -eq 1 ] || [ "$LEGACY_OLD_ANSWER" = "yes" ]; then
            lim_answer="yes"
        elif [ "$LEGACY_OLD_ANSWER" = "no" ]; then
            lim_answer="no"
        elif [ "$LEGACY_OLD_ANSWER" = "failed" ]; then
            lim_answer="failed"
        fi
        lim_prev_json=""
        if legacy_valid_prev "$LEGACY_OLD_PREV"; then
            json_escape "$LEGACY_OLD_PREV"
            lim_prev_json=$JE_ESCAPED
        fi
        if [ -n "$lim_answer" ] && [ -n "$lim_prev_json" ]; then
            lim_json=$(printf '{"version":1,"answer":"%s","previous":"%s"}' "$lim_answer" "$lim_prev_json")
        elif [ -n "$lim_answer" ]; then
            lim_json=$(printf '{"version":1,"answer":"%s"}' "$lim_answer")
        elif [ -n "$lim_prev_json" ]; then
            lim_json=$(printf '{"version":1,"previous":"%s"}' "$lim_prev_json")
        else
            lim_json='{"version":1}'
        fi
        lim_json="$lim_json
"
        if ! write_atomic_text "$DESKTOP_RECORD_PATH" "$lim_json" 0600; then
            lim_ok=0
        fi
    fi
    if [ "$lim_ok" -eq 1 ]; then
        if [ "$lim_marker" -eq 1 ]; then
            legacy_remove_file "$LEGACY_MARKER_PATH"
        fi
        if [ "$lim_prev" -eq 1 ]; then
            legacy_remove_file "$LEGACY_PREV_PATH"
        fi
    fi
}

legacy_write_service() {
    dq_escape "$DEST"
    lws_exec=$DQ_ESCAPED
    lws_body="[D-BUS Service]
Name=org.freedesktop.FileManager1
Exec=\"$lws_exec\" --filemanager-service
X-Tfm-Managed=true
"
    write_atomic_text "$DESKTOP_SERVICE_FILE" "$lws_body" 0644
}

legacy_remove_mimeapps_line() {
    lrm_path=$1
    [ -f "$lrm_path" ] || return 0
    lrm_parent=${lrm_path%/*}
    [ -n "$lrm_parent" ] || lrm_parent="."
    lrm_rc=0
    lrm_tmp=$(mktemp "$lrm_parent/.tfm-mimeapps.XXXXXX" 2>/dev/null) || lrm_rc=$?
    if [ "$lrm_rc" -ne 0 ] || [ -z "$lrm_tmp" ]; then
        plain_warn "couldn't edit $lrm_path"
        return 0
    fi
    lrm_changed=0
    while IFS= read -r lrm_line || [ -n "$lrm_line" ]; do
        trim_spaces "$lrm_line"
        if [ "$TRIMMED" = "inode/directory=tfm.desktop" ]; then
            lrm_changed=1
        else
            printf '%s\n' "$lrm_line" >> "$lrm_tmp"
        fi
    done < "$lrm_path"
    if [ "$lrm_changed" -eq 1 ]; then
        chmod 0644 "$lrm_tmp" 2>/dev/null || :
        if ! mv -f "$lrm_tmp" "$lrm_path" 2>/dev/null; then
            rm -f "$lrm_tmp" 2>/dev/null || :
            plain_warn "couldn't edit $lrm_path"
            return 0
        fi
    else
        rm -f "$lrm_tmp" 2>/dev/null || :
    fi
}

legacy_block_matches_install() {
    lbmi_line=$1
    case $lbmi_line in
        *"$INSTALL_DIR"*|*"$DEST"*) return 0 ;;
    esac
    if [ -n "$HOME_REAL" ]; then
        case $INSTALL_DIR in
            "$HOME_REAL")
                case $lbmi_line in
                    *'$HOME'*|*'~'*) return 0 ;;
                esac
                ;;
            "$HOME_REAL"/*)
                lbmi_rel=${INSTALL_DIR#"$HOME_REAL"/}
                case $lbmi_line in
                    *"\$HOME/$lbmi_rel"*|*"~/$lbmi_rel"*) return 0 ;;
                esac
                ;;
        esac
    fi
    return 1
}

legacy_cleanup_path_block_in() {
    lcpb_rcfile=$1
    [ -f "$lcpb_rcfile" ] || return 0
    file_contains "$lcpb_rcfile" "# tfm PATH" || return 0
    if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
        printf 'tfm: would check PATH block in %s\n' "$lcpb_rcfile"
        return 0
    fi
    lcpb_parent=${lcpb_rcfile%/*}
    [ -n "$lcpb_parent" ] || lcpb_parent="."
    lcpb_rc=0
    lcpb_tmp=$(mktemp "$lcpb_parent/.tfm-rc.XXXXXX" 2>/dev/null) || lcpb_rc=$?
    if [ "$lcpb_rc" -ne 0 ] || [ -z "$lcpb_tmp" ]; then
        plain_warn "couldn't edit $lcpb_rcfile"
        return 0
    fi
    lcpb_marker=0
    lcpb_changed=0
    while IFS= read -r lcpb_line || [ -n "$lcpb_line" ]; do
        if [ "$lcpb_marker" -eq 1 ]; then
            lcpb_marker=0
            if legacy_block_matches_install "$lcpb_line"; then
                printf '# tfm PATH\n' >> "$lcpb_tmp"
                printf '%s\n' "$lcpb_line" >> "$lcpb_tmp"
            else
                lcpb_changed=1
            fi
            continue
        fi
        if [ "$lcpb_line" = "# tfm PATH" ]; then
            lcpb_marker=1
        else
            printf '%s\n' "$lcpb_line" >> "$lcpb_tmp"
        fi
    done < "$lcpb_rcfile"
    if [ "$lcpb_marker" -eq 1 ]; then
        printf '# tfm PATH\n' >> "$lcpb_tmp"
    fi
    if [ "$lcpb_changed" -eq 1 ]; then
        if ! mv -f "$lcpb_tmp" "$lcpb_rcfile" 2>/dev/null; then
            rm -f "$lcpb_tmp" 2>/dev/null || :
            plain_warn "couldn't edit $lcpb_rcfile"
        fi
    else
        rm -f "$lcpb_tmp" 2>/dev/null || :
    fi
}

legacy_cleanup_path_blocks() {
    if [ -n "${HOME:-}" ]; then
        legacy_cleanup_path_block_in "$HOME/.bashrc"
        legacy_cleanup_path_block_in "$HOME/.bash_profile"
        legacy_cleanup_path_block_in "$HOME/.profile"
        legacy_cleanup_path_block_in "${ZDOTDIR:-$HOME}/.zshrc"
        legacy_cleanup_path_block_in "$HOME/.config/fish/config.fish"
    fi
    if [ -n "$DATA_CONFIG_BASE" ]; then
        join_base "$DATA_CONFIG_BASE" "fish/config.fish"
        legacy_cleanup_path_block_in "$PATH_JOIN"
    fi
}

legacy_cleanup() {
    LEGACY_DRY_RUN=$1
    LEGACY_CHANGED_ENTRY=0
    LEGACY_CHANGED_ICON=0
    LEGACY_CHANGED_SERVICE=0
    legacy_prepare_old_binary
    read_first_line "$LEGACY_MARKER_PATH"
    LEGACY_OLD_ANSWER=$LEGACY_LINE_VALUE
    read_first_line "$LEGACY_PREV_PATH"
    LEGACY_OLD_PREV=$LEGACY_LINE_VALUE
    legacy_probe_default
    if [ "$LEGACY_OLD_ANSWER" = "yes" ]; then
        LEGACY_TFM_DEFAULT=1
    fi

    if [ -n "$DESKTOP_ENTRY_PATH" ] && is_old_desktop_entry "$DESKTOP_ENTRY_PATH"; then
        if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
            if desktop_enabled; then
                printf 'tfm: would replace %s\n' "$DESKTOP_ENTRY_PATH"
            else
                legacy_plan_remove "$DESKTOP_ENTRY_PATH"
            fi
        else
            legacy_remove_file "$DESKTOP_ENTRY_PATH"
        fi
        LEGACY_CHANGED_ENTRY=1
    fi
    for lc_icon in "$DESKTOP_HICOLOR_ICON" "$DESKTOP_BARE_ICON"; do
        [ -n "$lc_icon" ] || continue
        if is_old_tfm_icon "$lc_icon"; then
            if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
                if desktop_enabled; then
                    printf 'tfm: would replace %s\n' "$lc_icon"
                else
                    legacy_plan_remove "$lc_icon"
                fi
            else
                legacy_remove_file "$lc_icon"
            fi
            LEGACY_CHANGED_ICON=1
        fi
    done

    if [ -n "$LEGACY_INSTALL_JSON" ] && is_old_install_json "$LEGACY_INSTALL_JSON"; then
        if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
            legacy_plan_remove "$LEGACY_INSTALL_JSON"
        else
            legacy_remove_file "$LEGACY_INSTALL_JSON"
        fi
    fi

    lc_second="$INSTALL_DIR/terminal-file-manager"
    if legacy_terminal_link_owned "$lc_second" || legacy_copy_owned "$lc_second"; then
        if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
            legacy_plan_remove "$lc_second"
        else
            legacy_remove_file "$lc_second"
        fi
    fi
    for lc_file in "$INSTALL_DIR/tfm.bak" "$INSTALL_DIR/tfm-ffmpeg" "$INSTALL_DIR/tfm-aot"; do
        [ -n "$lc_file" ] || continue
        if is_regular_file "$lc_file"; then
            if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
                legacy_plan_remove "$lc_file"
            else
                legacy_remove_file "$lc_file"
            fi
        fi
    done

    legacy_import_marker

    if [ -n "$DESKTOP_SERVICE_FILE" ] && is_tfm_service_file "$DESKTOP_SERVICE_FILE"; then
        lc_service_managed=0
        if file_contains "$DESKTOP_SERVICE_FILE" "X-Tfm-Managed=true"; then
            lc_service_managed=1
        fi
        if desktop_enabled && { [ "$LEGACY_TFM_DEFAULT" -eq 1 ] || [ "$lc_service_managed" -eq 1 ]; }; then
            if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
                printf 'tfm: would rewrite %s\n' "$DESKTOP_SERVICE_FILE"
            else
                if legacy_write_service; then
                    LEGACY_CHANGED_SERVICE=1
                fi
            fi
        else
            if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
                legacy_plan_remove "$DESKTOP_SERVICE_FILE"
            else
                legacy_remove_file "$DESKTOP_SERVICE_FILE"
            fi
            LEGACY_CHANGED_SERVICE=1
        fi
    fi

    lc_keep_mime=0
    if desktop_enabled && [ "$LEGACY_TFM_DEFAULT" -eq 1 ]; then
        lc_keep_mime=1
    fi
    if [ "$lc_keep_mime" -eq 0 ]; then
        for lc_mime in "$DESKTOP_CONFIG_MIMEAPPS" "$DESKTOP_DATA_MIMEAPPS"; do
            [ -n "$lc_mime" ] || continue
            if mimeapps_has_tfm_line "$lc_mime"; then
                if [ "$LEGACY_DRY_RUN" -eq 1 ]; then
                    printf 'tfm: would remove inode/directory=tfm.desktop from %s\n' "$lc_mime"
                else
                    legacy_remove_mimeapps_line "$lc_mime"
                fi
            fi
        done
    fi

    legacy_cleanup_path_blocks

    if [ "$LEGACY_DRY_RUN" -eq 0 ]; then
        if [ "$LEGACY_CHANGED_ENTRY" -eq 1 ] || [ "$LEGACY_CHANGED_ICON" -eq 1 ] || [ "$LEGACY_CHANGED_SERVICE" -eq 1 ]; then
            refresh_desktop_caches
        fi
    fi
}

install_desktop() {
    DESKTOP_STATUS="skipped"
    DESKTOP_DETAIL=""
    DESKTOP_DISPLAY=""
    if ! desktop_enabled; then
        return 0
    fi
    id_rc=0
    "$DEST" desktop install >"$TMP_DIR/desktop.out" 2>"$TMP_DIR/desktop.err" || id_rc=$?
    if [ "$id_rc" -eq 0 ]; then
        read_first_line "$TMP_DIR/desktop.out"
        DESKTOP_STATUS="ok"
        DESKTOP_DETAIL=$LEGACY_LINE_VALUE
        if [ -n "$DESKTOP_DETAIL" ]; then
            display_path "$DESKTOP_DETAIL"
            DESKTOP_DISPLAY=$DISPLAY_PATH
        else
            display_path "$DESKTOP_ENTRY_PATH"
            DESKTOP_DISPLAY=$DISPLAY_PATH
        fi
    else
        DESKTOP_STATUS="warn"
        read_first_line "$TMP_DIR/desktop.err"
        if [ -n "$LEGACY_LINE_VALUE" ]; then
            DESKTOP_DETAIL=$LEGACY_LINE_VALUE
        else
            DESKTOP_DETAIL="tfm desktop install exited with status $id_rc"
        fi
        plain_warn "desktop $DESKTOP_DETAIL"
    fi
}

collect_existing_data() {
    EXISTING_DATA=""
    for ced_path in "$DATA_CONFIG" "$DATA_DATA" "$DATA_STATE" "$DATA_CACHE"; do
        [ -n "$ced_path" ] || continue
        if [ -e "$ced_path" ] || [ -L "$ced_path" ]; then
            append_list_value "$EXISTING_DATA" "$ced_path"
            EXISTING_DATA=$ALV_RESULT
        fi
    done
}

render_data_fields() {
    rdf_suffix=$1
    rdf_first=1
    [ -n "$EXISTING_DATA" ] || return 0
    printf '%s\n' "$EXISTING_DATA" | while IFS= read -r rdf_path; do
        [ -n "$rdf_path" ] || continue
        display_path "$rdf_path"
        rdf_display=$DISPLAY_PATH
        if [ "$rdf_first" -eq 1 ]; then
            block_field "data" "$rdf_display$rdf_suffix"
            rdf_first=0
        else
            printf '             %s%s\n' "$rdf_display" "$rdf_suffix"
        fi
    done
}

render_uninstall_dry_run() {
    if [ "$IS_TTY" -eq 1 ]; then
        block_header
        rud_fields=0
        if [ "$UN_BINARY_EXISTS" -eq 1 ]; then
            display_path "$DEST"
            block_field "binary" "$DISPLAY_PATH"
            rud_fields=1
        fi
        if [ -n "$EXISTING_DATA" ]; then
            if [ "$KEEP_DATA" -eq 1 ]; then
                render_data_fields " (kept)"
            else
                render_data_fields ""
            fi
            rud_fields=1
        fi
        rud_desktop_first=1
        for rud_path in "$DESKTOP_ENTRY_PATH" "$DESKTOP_HICOLOR_ICON" "$DESKTOP_BARE_ICON" \
            "$DESKTOP_SERVICE_FILE" "$LEGACY_MARKER_PATH" "$LEGACY_PREV_PATH" "$DESKTOP_RECORD_PATH" \
            "$LEGACY_INSTALL_JSON" "$INSTALL_DIR/terminal-file-manager" "$INSTALL_DIR/tfm.bak" \
            "$INSTALL_DIR/tfm-ffmpeg" "$INSTALL_DIR/tfm-aot"; do
            [ -n "$rud_path" ] || continue
            [ -e "$rud_path" ] || [ -L "$rud_path" ] || continue
            display_path "$rud_path"
            if [ "$rud_desktop_first" -eq 1 ]; then
                block_field "desktop" "$DISPLAY_PATH"
                rud_desktop_first=0
            else
                printf '             %s\n' "$DISPLAY_PATH"
            fi
            rud_fields=1
        done
        if [ "$rud_fields" -eq 1 ]; then
            printf '\n'
        fi
        printf '  Dry run. Nothing was changed.\n'
    else
        if [ "$UN_BINARY_EXISTS" -eq 1 ]; then
            plain_info "would remove $DEST"
        fi
        if [ -n "$EXISTING_DATA" ]; then
            while IFS= read -r rdr_path; do
                [ -n "$rdr_path" ] || continue
                if [ "$KEEP_DATA" -eq 1 ]; then
                    plain_info "would keep $rdr_path"
                else
                    plain_info "would remove $rdr_path"
                fi
            done <<EOF
$EXISTING_DATA
EOF
        fi
        for rdr_path in "$DESKTOP_ENTRY_PATH" "$DESKTOP_HICOLOR_ICON" "$DESKTOP_BARE_ICON" \
            "$DESKTOP_SERVICE_FILE" "$LEGACY_MARKER_PATH" "$LEGACY_PREV_PATH" "$DESKTOP_RECORD_PATH" \
            "$LEGACY_INSTALL_JSON" "$INSTALL_DIR/terminal-file-manager" "$INSTALL_DIR/tfm.bak" \
            "$INSTALL_DIR/tfm-ffmpeg" "$INSTALL_DIR/tfm-aot"; do
            [ -n "$rdr_path" ] || continue
            [ -e "$rdr_path" ] || [ -L "$rdr_path" ] || continue
            plain_info "would remove $rdr_path"
        done
        plain_info "dry run, nothing changed"
    fi
}

render_uninstall_success_plain() {
    if [ "$KEEP_DATA" -eq 0 ] && [ -n "$REMOVED_DATA" ]; then
        while IFS= read -r rus_data; do
            [ -n "$rus_data" ] || continue
            plain_info "removed $rus_data"
        done <<EOF
$REMOVED_DATA
EOF
    fi
    if [ "$UN_BINARY_REMOVED" -eq 1 ]; then
        plain_info "removed $DEST"
    fi
    if [ "$KEEP_DATA" -eq 1 ]; then
        plain_info "settings and data were kept"
    else
        plain_info "settings, sessions, and caches were removed"
    fi
}

render_uninstall_success() {
    block_header
    rus_fields=0
    if [ "$UN_BINARY_EXISTS" -eq 1 ]; then
        display_path "$DEST"
        block_field "binary" "$DISPLAY_PATH"
        rus_fields=1
    fi
    if [ "$KEEP_DATA" -eq 0 ] && [ -n "$EXISTING_DATA" ]; then
        render_data_fields ""
        rus_fields=1
    fi
    if [ "$rus_fields" -eq 1 ]; then
        printf '\n'
    fi
    if [ "$KEEP_DATA" -eq 0 ]; then
        rus_steps=0
        if [ -n "$REMOVED_DATA" ]; then
            block_success "removed" "data"
            rus_steps=1
        fi
        if [ "$UN_BINARY_REMOVED" -eq 1 ]; then
            block_success "removed" "binary"
            rus_steps=1
        fi
        if [ "$rus_steps" -eq 1 ]; then
            printf '\n'
        fi
        printf '  Settings, sessions, and caches were removed.\n'
    else
        if [ "$UN_BINARY_REMOVED" -eq 1 ]; then
            block_success "removed" "binary"
            printf '\n'
        fi
        printf '  Settings and data were kept.\n'
    fi
}

data_failure_promise_text() {
    if [ "$UN_BINARY_EXISTS" -eq 1 ]; then
        message_path "$DEST"
        printf 'Existing %s was left in place.' "$MESSAGE_PATH"
    else
        printf 'The binary was not touched.'
    fi
}

render_data_failure() {
    if [ "$IS_TTY" -eq 1 ]; then
        block_header >&2
        printf '  %s%s%s %s\n' "$RED" "x" "$RESET" "could not remove tfm data" >&2
        printf '\n' >&2
        printf '%s\n' "$FAILED_DATA" | while IFS= read -r rf_path; do
            [ -n "$rf_path" ] || continue
            display_path "$rf_path"
            printf '  %s\n' "$DISPLAY_PATH" >&2
        done
        printf '\n  %s\n' "$(data_failure_promise_text)" >&2
    else
        if [ -n "$REMOVED_DATA" ]; then
            while IFS= read -r rf_data; do
                [ -n "$rf_data" ] || continue
                plain_info "removed $rf_data"
            done <<EOF
$REMOVED_DATA
EOF
        fi
        fail_begin "could not remove tfm data"
        while IFS= read -r rf_path; do
            [ -n "$rf_path" ] || continue
            fail_line "$rf_path"
        done <<EOF
$FAILED_DATA
EOF
        fail_promise "$(data_failure_promise_text)"
    fi
}

binary_failure_promise_text() {
    if [ -e "$DEST" ] || [ -L "$DEST" ]; then
        message_path "$DEST"
        printf 'Existing %s was left in place.' "$MESSAGE_PATH"
    else
        printf 'tfm was not removed.'
    fi
}

uninstall_restore_previous() {
    read_first_line "$LEGACY_PREV_PATH"
    ur_prev=$LEGACY_LINE_VALUE
    if ! legacy_valid_prev "$ur_prev"; then
        return 0
    fi
    read_first_line "$LEGACY_MARKER_PATH"
    ur_answer=$LEGACY_LINE_VALUE
    legacy_probe_default
    if [ "$LEGACY_TFM_DEFAULT" -ne 1 ] && [ "$ur_answer" != "yes" ]; then
        return 0
    fi
    if command -v xdg-mime >/dev/null 2>&1; then
        xdg-mime default "$ur_prev" inode/directory >/dev/null 2>&1 || :
    fi
}

uninstall_remove_plain() {
    urp_path=$1
    [ -e "$urp_path" ] || [ -L "$urp_path" ] || return 0
    if [ -d "$urp_path" ] && [ ! -L "$urp_path" ]; then
        return 0
    fi
    urp_rc=0
    rm -f "$urp_path" 2>/dev/null || urp_rc=$?
    if [ "$urp_rc" -eq 0 ] && [ ! -e "$urp_path" ] && [ ! -L "$urp_path" ]; then
        plain_info "removed $urp_path"
    else
        plain_warn "couldn't remove $urp_path"
    fi
}

uninstall_remove_regular() {
    urr_path=$1
    if is_regular_file "$urr_path"; then
        uninstall_remove_plain "$urr_path"
    fi
}

uninstall_remove_path_blocks() {
    [ -n "${HOME:-}" ] || return 0
    for urpb_rcfile in "$HOME/.bashrc" "$HOME/.bash_profile" "$HOME/.profile" \
        "${ZDOTDIR:-$HOME}/.zshrc" "$HOME/.config/fish/config.fish"; do
        [ -f "$urpb_rcfile" ] || continue
        file_contains "$urpb_rcfile" "# tfm PATH" || continue
        urpb_changed=${urpb_rcfile%/*}
        [ -n "$urpb_changed" ] || urpb_changed="."
        urpb_rc=0
        urpb_tmp=$(mktemp "$urpb_changed/.tfm-rc.XXXXXX" 2>/dev/null) || urpb_rc=$?
        if [ "$urpb_rc" -ne 0 ] || [ -z "$urpb_tmp" ]; then
            plain_warn "couldn't edit $urpb_rcfile"
            continue
        fi
        urpb_marker=0
        urpb_removed=0
        while IFS= read -r urpb_line || [ -n "$urpb_line" ]; do
            if [ "$urpb_marker" -eq 1 ]; then
                urpb_marker=0
                urpb_removed=1
                continue
            fi
            if [ "$urpb_line" = "# tfm PATH" ]; then
                urpb_marker=1
            else
                printf '%s\n' "$urpb_line" >> "$urpb_tmp"
            fi
        done < "$urpb_rcfile"
        if [ "$urpb_removed" -eq 1 ]; then
            if ! mv -f "$urpb_tmp" "$urpb_rcfile" 2>/dev/null; then
                rm -f "$urpb_tmp" 2>/dev/null || :
                plain_warn "couldn't edit $urpb_rcfile"
            else
                plain_info "removed the PATH line from $urpb_rcfile"
            fi
        else
            rm -f "$urpb_tmp" 2>/dev/null || :
        fi
    done
}

desktop_uninstall() {
    DESKTOP_UNINSTALL_CHANGED=0
    if [ "$DRY_RUN" -eq 1 ]; then
        return 0
    fi
    if [ -f "$DEST" ] && [ -x "$DEST" ]; then
        "$DEST" desktop uninstall >/dev/null 2>&1 || :
    fi
    uninstall_restore_previous
    if [ -n "$DESKTOP_ENTRY_PATH" ]; then
        if [ -e "$DESKTOP_ENTRY_PATH" ] || [ -L "$DESKTOP_ENTRY_PATH" ]; then
            uninstall_remove_plain "$DESKTOP_ENTRY_PATH"
            DESKTOP_UNINSTALL_CHANGED=1
        fi
    fi
    for du_icon in "$DESKTOP_HICOLOR_ICON" "$DESKTOP_BARE_ICON"; do
        [ -n "$du_icon" ] || continue
        if [ -e "$du_icon" ] || [ -L "$du_icon" ]; then
            uninstall_remove_plain "$du_icon"
            DESKTOP_UNINSTALL_CHANGED=1
        fi
    done
    if [ -n "$DESKTOP_SERVICE_FILE" ] && { [ -e "$DESKTOP_SERVICE_FILE" ] || [ -L "$DESKTOP_SERVICE_FILE" ]; }; then
        uninstall_remove_plain "$DESKTOP_SERVICE_FILE"
        DESKTOP_UNINSTALL_CHANGED=1
    fi
    if [ -n "$LEGACY_MARKER_PATH" ] && { [ -e "$LEGACY_MARKER_PATH" ] || [ -L "$LEGACY_MARKER_PATH" ]; }; then
        uninstall_remove_plain "$LEGACY_MARKER_PATH"
    fi
    if [ -n "$LEGACY_PREV_PATH" ] && { [ -e "$LEGACY_PREV_PATH" ] || [ -L "$LEGACY_PREV_PATH" ]; }; then
        uninstall_remove_plain "$LEGACY_PREV_PATH"
    fi
    if [ -n "$DESKTOP_RECORD_PATH" ] && { [ -e "$DESKTOP_RECORD_PATH" ] || [ -L "$DESKTOP_RECORD_PATH" ]; }; then
        uninstall_remove_plain "$DESKTOP_RECORD_PATH"
    fi
    if [ -n "$LEGACY_INSTALL_JSON" ] && is_old_install_json "$LEGACY_INSTALL_JSON"; then
        uninstall_remove_plain "$LEGACY_INSTALL_JSON"
    fi
    if [ -n "$INSTALL_DIR" ]; then
        if [ -L "$INSTALL_DIR/terminal-file-manager" ] || [ -f "$INSTALL_DIR/terminal-file-manager" ]; then
            uninstall_remove_plain "$INSTALL_DIR/terminal-file-manager"
        fi
        uninstall_remove_regular "$INSTALL_DIR/tfm.bak"
        uninstall_remove_regular "$INSTALL_DIR/tfm-ffmpeg"
        uninstall_remove_regular "$INSTALL_DIR/tfm-aot"
    fi
    uninstall_remove_path_blocks
    if [ "$DESKTOP_UNINSTALL_CHANGED" -eq 1 ]; then
        refresh_desktop_caches
    fi
}

cmd_uninstall() {
    build_data_paths
    collect_existing_data
    UN_BINARY_EXISTS=0
    if [ -e "$DEST" ] || [ -L "$DEST" ]; then
        UN_BINARY_EXISTS=1
    fi
    if [ "$DRY_RUN" -eq 1 ]; then
        render_uninstall_dry_run
        return 0
    fi
    desktop_uninstall
    REMOVED_DATA=""
    FAILED_DATA=""
    if [ "$KEEP_DATA" -eq 0 ]; then
        for cu_path in "$DATA_CONFIG" "$DATA_DATA" "$DATA_STATE" "$DATA_CACHE"; do
            [ -n "$cu_path" ] || continue
            if [ ! -e "$cu_path" ] && [ ! -L "$cu_path" ]; then
                continue
            fi
            cu_rc=0
            cu_out=$(rm -rf "$cu_path" 2>&1) || cu_rc=$?
            if [ "$cu_rc" -eq 0 ] && [ ! -e "$cu_path" ] && [ ! -L "$cu_path" ]; then
                append_list_value "$REMOVED_DATA" "$cu_path"
                REMOVED_DATA=$ALV_RESULT
            else
                append_list_value "$FAILED_DATA" "$cu_path"
                FAILED_DATA=$ALV_RESULT
                if [ -n "$cu_out" ]; then
                    printf '%s\n' "$cu_out" >&2
                fi
            fi
        done
    fi
    if [ -n "$FAILED_DATA" ]; then
        render_data_failure
        exit 1
    fi
    UN_BINARY_REMOVED=0
    if [ "$UN_BINARY_EXISTS" -eq 1 ]; then
        if [ -d "$DEST" ] && [ ! -L "$DEST" ]; then
            message_path "$DEST"
            fail_begin "could not remove binary at $MESSAGE_PATH"
            fail_blank
            fail_line "A directory is in the way."
            exit 1
        fi
        cu_rc=0
        cu_out=$(rm -f "$DEST" 2>&1) || cu_rc=$?
        if [ "$cu_rc" -eq 0 ] && [ ! -e "$DEST" ] && [ ! -L "$DEST" ]; then
            UN_BINARY_REMOVED=1
        else
            message_path "$DEST"
            fail_begin "could not remove binary at $MESSAGE_PATH"
            if [ -n "$cu_out" ]; then
                fail_line "$cu_out"
            fi
            fail_line "rm exited with status $cu_rc."
            fail_promise "$(binary_failure_promise_text)"
            exit 1
        fi
    fi
    if [ "$IS_TTY" -eq 1 ]; then
        render_uninstall_success
    else
        render_uninstall_success_plain
    fi
    return 0
}

# shellcheck disable=SC2329 # trap handler called by the shell
cleanup() {
    cleanup_status=$?
    trap - 0
    if [ -n "${CURL_PID:-}" ]; then
        kill "$CURL_PID" 2>/dev/null || :
        wait "$CURL_PID" 2>/dev/null || :
        CURL_PID=""
    fi
    if [ -n "${STAGE_PATH:-}" ]; then
        rm -f "$STAGE_PATH" 2>/dev/null || :
        STAGE_PATH=""
    fi
    if [ -n "${TMP_DIR:-}" ]; then
        rm -rf "$TMP_DIR" 2>/dev/null || :
        TMP_DIR=""
    fi
    exit "$cleanup_status"
}

# shellcheck disable=SC2329 # trap handler called by the shell
on_signal_int() {
    exit 130
}

# shellcheck disable=SC2329 # trap handler called by the shell
on_signal_term() {
    exit 143
}

main() {
    init_rendering
    parse_args "$@"
    resolve_home
    resolve_install_location
    if [ "$UNINSTALL_MODE" -eq 1 ]; then
        cmd_uninstall
    else
        cmd_install
    fi
    exit 0
}

trap cleanup 0
trap on_signal_int INT
trap on_signal_term TERM

main "$@"
