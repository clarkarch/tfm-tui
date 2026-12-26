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
  --uninstall        Remove tfm and its settings, sessions, and caches.
  --keep-data        With --uninstall, keep settings, sessions, and caches.
  -h, --help         Show this help.

Environment:
  TFM_VERSION        Default for --version.
  TFM_INSTALL_DIR    Default for --dir.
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
    if [ "$IS_TTY" -eq 1 ]; then
        block_header
        block_field "version" "$TAG"
        block_field "platform" "$PLATFORM_TEXT"
        block_field "location" "$rd_display"
        block_field "archive" "$ARCHIVE"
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
    printf '\n'
    render_path_block
}

cmd_install() {
    detect_platform
    resolve_version
    preflight_destination
    if [ "$IS_TTY" -eq 0 ] && [ "$DRY_RUN" -eq 0 ]; then
        plain_info "installing $TAG for linux $ARCH (glibc $GLIBC_VERSION)"
    fi
    if [ "$DRY_RUN" -eq 1 ]; then
        render_dry_run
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
    if [ "$IS_TTY" -eq 0 ]; then
        plain_info "installed $DEST"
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
        if [ "$rdb_base" = "/" ]; then
            DATA_CHILD_PATH="/tfm"
        else
            DATA_CHILD_PATH="${rdb_base%/}/tfm"
        fi
    else
        DATA_CHILD_PATH=""
    fi
}

build_data_paths() {
    resolve_data_base "${XDG_CONFIG_HOME:-}" ".config"
    DATA_CONFIG=$DATA_CHILD_PATH
    resolve_data_base "${XDG_DATA_HOME:-}" ".local/share"
    DATA_DATA=$DATA_CHILD_PATH
    resolve_data_base "${XDG_STATE_HOME:-}" ".local/state"
    DATA_STATE=$DATA_CHILD_PATH
    resolve_data_base "${XDG_CACHE_HOME:-}" ".cache"
    DATA_CACHE=$DATA_CHILD_PATH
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
