#!/bin/sh
# Network-free integration suite for install.sh.
#
# Runs under dash and bash. Uses a local fixture HTTP server, fake uname and
# getconf commands, and temporary homes and install directories only.

set -u

ROOT=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)
SCRIPT_SRC="$ROOT/install.sh"
FIXTURE_SERVER="$ROOT/tests/support/fixture_server.py"
TTY_RUNNER="$ROOT/tests/support/run_tty.py"

if [ -n "${BASH_VERSION:-}" ]; then
    RUN_SHELL=bash
else
    RUN_SHELL=dash
fi
SHELL_BIN=$(command -v "$RUN_SHELL" || true)
[ -n "$SHELL_BIN" ] || {
    printf 'FAIL: %s is not available\n' "$RUN_SHELL" >&2
    exit 1
}
PYTHON=$(command -v python3)
REAL_PATH=$PATH
NL='
'
ESC_T=$(printf '\033')
CR_T=$(printf '\r')
TILDE=$(printf '~')

WORK=""
CASE=""
HOME=""
TMPDIR=""
FAKEBIN=""
FIXTURE_ROOT=""
SERVER_LOG=""
SERVER_PID=""
PORT=""
BASE_URL=""
SCRIPT=""
TEST_COUNT=0
CAP_RC=0
CAP_OUT=""
CAP_ERR=""
TTY_RC=0
TTY_OUT=""
TTY_ERR=""

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    exit 1
}

assert_eq() {
    if [ "$2" != "$3" ]; then
        printf 'FAIL: %s\n  expected: [%s]\n  actual:   [%s]\n' "$1" "$2" "$3" >&2
        exit 1
    fi
}

assert_rc() {
    if [ "$2" -ne "$3" ]; then
        printf 'FAIL: %s: expected exit %s, got %s\n' "$1" "$2" "$3" >&2
        printf '  stdout: %s\n  stderr: %s\n' "$CAP_OUT" "$CAP_ERR" >&2
        exit 1
    fi
}

assert_contains() {
    case $2 in
        *"$3"*) ;;
        *)
            printf 'FAIL: %s\n  missing: [%s]\n  in:      [%s]\n' "$1" "$3" "$2" >&2
            exit 1
            ;;
    esac
}

assert_not_contains() {
    case $2 in
        *"$3"*)
            printf 'FAIL: %s\n  unexpected: [%s]\n  in:         [%s]\n' "$1" "$3" "$2" >&2
            exit 1
            ;;
    esac
}

assert_file_exists() {
    if [ ! -e "$2" ]; then
        printf 'FAIL: %s: missing path %s\n' "$1" "$2" >&2
        exit 1
    fi
}

assert_file_absent() {
    if [ -e "$2" ] || [ -L "$2" ]; then
        printf 'FAIL: %s: path should be absent: %s\n' "$1" "$2" >&2
        exit 1
    fi
}

assert_dir_exists() {
    if [ ! -d "$2" ]; then
        printf 'FAIL: %s: missing directory %s\n' "$1" "$2" >&2
        exit 1
    fi
}

assert_mode_755() {
    am_mode=$(stat -c '%a' "$2")
    case $am_mode in
        755|0755) ;;
        *)
            printf 'FAIL: %s: expected mode 0755, got %s on %s\n' "$1" "$am_mode" "$2" >&2
            exit 1
            ;;
    esac
}

assert_plain_output() {
    apo_text=$2
    case $apo_text in
        *"$ESC_T"*) fail "$1: plain output contains escape" ;;
        *"$CR_T"*) fail "$1: plain output contains carriage return" ;;
        *"▀"*) fail "$1: plain output contains wordmark" ;;
        *"✓"*) fail "$1: plain output contains unicode check" ;;
    esac
    while IFS= read -r apo_line; do
        [ -n "$apo_line" ] || continue
        case $apo_line in
            tfm:*) ;;
            *) fail "$1: plain line lacks tfm: prefix: [$apo_line]" ;;
        esac
    done <<EOF
$apo_text
EOF
}

assert_has_line() {
    ahl_text=$1
    ahl_line=$2
    ahl_label=$3
    case "${NL}${ahl_text}${NL}" in
        *"${NL}${ahl_line}${NL}"*) ;;
        *)
            printf 'FAIL: %s: missing exact line [%s] in:\n%s\n' "$ahl_label" "$ahl_line" "$ahl_text" >&2
            exit 1
            ;;
    esac
}

assert_log_contains() {
    assert_contains "$1 (server log)" "$(cat "$SERVER_LOG")" "$2"
}

assert_log_absent() {
    assert_not_contains "$1 (server log)" "$(cat "$SERVER_LOG")" "$2"
}

assert_no_stage_files() {
    ans_dir=$1
    for ans_file in "$ans_dir"/.tfm.*; do
        [ -e "$ans_file" ] || [ -L "$ans_file" ] || continue
        fail "temporary stage file left behind: $ans_file"
    done
}

make_fake_platform_tools() {
    mkdir -p "$FAKEBIN"
    cat > "$FAKEBIN/uname" <<'EOF'
#!/bin/sh
case "${1:-}" in
  -s) printf '%s\n' "${FAKE_OS:-Linux}" ;;
  -m) printf '%s\n' "${FAKE_ARCH:-x86_64}" ;;
  *) printf '%s\n' "${FAKE_OS:-Linux}" ;;
esac
EOF
    cat > "$FAKEBIN/getconf" <<'EOF'
#!/bin/sh
if [ "${1:-}" = "GNU_LIBC_VERSION" ]; then
  if [ "${FAKE_GETCONF_RC:-0}" != "0" ]; then
    exit "${FAKE_GETCONF_RC}"
  fi
  printf '%s\n' "${FAKE_GLIBC:-glibc 2.39}"
  exit 0
fi
exit 1
EOF
    chmod 0755 "$FAKEBIN/uname" "$FAKEBIN/getconf"
}

new_case() {
    CASE=$(mktemp -d "$WORK/case.XXXXXX")
    HOME="$CASE/home"
    TMPDIR="$CASE/tmp"
    mkdir -p "$HOME" "$TMPDIR"
    export HOME TMPDIR
    unset XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME
    unset XDG_CONFIG_DIRS XDG_DATA_DIRS XDG_CURRENT_DESKTOP
    unset TFM_INSTALL_DIR TFM_VERSION TFM_CONFIG TFM_CACHE_HOME
    unset TFM_NO_DESKTOP TFM_FAKE_LOG TFM_FAKE_DESKTOP_FAIL
    unset NO_COLOR COLORTERM LANG LC_CTYPE
    LC_ALL=C
    export LC_ALL
    TERM=dumb
    export TERM
    SHELL=/bin/bash
    export SHELL
    PATH="$FAKEBIN:$REAL_PATH"
    export PATH
    : > "$SERVER_LOG"
}

capture() {
    CAP_RC=0
    "$@" >"$WORK/stdout" 2>"$WORK/stderr" || CAP_RC=$?
    CAP_OUT=$(cat "$WORK/stdout")
    CAP_ERR=$(cat "$WORK/stderr")
}

capture_stdin() {
    cs_input=$1
    shift
    CAP_RC=0
    "$@" < "$cs_input" >"$WORK/stdout" 2>"$WORK/stderr" || CAP_RC=$?
    CAP_OUT=$(cat "$WORK/stdout")
    CAP_ERR=$(cat "$WORK/stderr")
}

run_tty() {
    TTY_RC=0
    "$PYTHON" "$TTY_RUNNER" "$WORK/tty.out" "$WORK/tty.err" -- "$RUN_SHELL" "$SCRIPT" "$@" \
        >"$WORK/tty.helper.out" 2>"$WORK/tty.helper.err" || TTY_RC=$?
    TTY_OUT=$(cat "$WORK/tty.out")
    TTY_ERR=$(cat "$WORK/tty.err")
}

make_release() {
    mr_version=$1
    mr_binary_version=$2
    mr_pad=${3:-0}
    mr_dir="$FIXTURE_ROOT/releases/download/v$mr_version"
    mkdir -p "$mr_dir"
    mr_bin="$WORK/bin-$mr_version"
    cat > "$mr_bin" <<EOF
#!/bin/sh
if [ -n "\${TFM_FAKE_LOG:-}" ]; then
  printf '%s\\n' "\$*" >> "\$TFM_FAKE_LOG"
fi
case "\${1:-}" in
  --version)
    printf 'tfm v%s\\n' "$mr_binary_version"
    exit 0
    ;;
  desktop)
    case "\${2:-}" in
      install)
        if [ "\${TFM_FAKE_DESKTOP_FAIL:-}" = "1" ]; then
          printf 'fake desktop failure\\n' >&2
          exit 1
        fi
        printf '%s\\n' "\${HOME:-/tmp}/.local/share/applications/tfm.desktop"
        exit 0
        ;;
      uninstall)
        exit 0
        ;;
    esac
    ;;
esac
exit 1
EOF
    mr_i=0
    while [ "$mr_i" -lt "$mr_pad" ]; do
        printf '# padding line %s abcdefghijklmnopqrstuvwxyz\n' "$mr_i" >> "$mr_bin"
        mr_i=$((mr_i + 1))
    done
    chmod 0755 "$mr_bin"
    gzip -n -c "$mr_bin" > "$mr_dir/tfm-$mr_version-linux-x86_64.gz"
    gzip -n -c "$mr_bin" > "$mr_dir/tfm-$mr_version-linux-aarch64.gz"
    write_sums "$mr_version"
}

write_sums() {
    ws_version=$1
    ws_dir="$FIXTURE_ROOT/releases/download/v$ws_version"
    (
        cd "$ws_dir" || exit 1
        sha256sum "tfm-$ws_version-linux-x86_64.gz" "tfm-$ws_version-linux-aarch64.gz" > SHA256SUMS
    )
}

make_script() {
    ms_out=$1
    ms_tag=$2
    sed -e "s|^RELEASE_BASE_URL=.*|RELEASE_BASE_URL=\"$BASE_URL\"|" \
        -e "s|^DEFAULT_RELEASE_TAG=.*|DEFAULT_RELEASE_TAG=\"$ms_tag\"|" \
        "$SCRIPT_SRC" > "$ms_out"
    chmod +x "$ms_out"
}

make_minbin() {
    mm_dir=$1
    shift
    rm -rf "$mm_dir"
    mkdir -p "$mm_dir"
    for mm_tool in sh curl gzip mktemp chmod mv rm mkdir sha256sum getconf uname; do
        mm_skip=0
        for mm_arg in "$@"; do
            if [ "$mm_arg" = "$mm_tool" ]; then
                mm_skip=1
            fi
        done
        [ "$mm_skip" -eq 0 ] || continue
        case $mm_tool in
            uname) ln -s "$FAKEBIN/uname" "$mm_dir/uname" ;;
            getconf) ln -s "$FAKEBIN/getconf" "$mm_dir/getconf" ;;
            *)
                mm_real=$(command -v "$mm_tool" || true)
                [ -n "$mm_real" ] || fail "minimum PATH helper missing tool $mm_tool"
                ln -s "$mm_real" "$mm_dir/$mm_tool"
                ;;
        esac
    done
}

make_old_binary() {
    mob_dir=${1:-"$HOME/bin"}
    mkdir -p "$mob_dir"
    printf 'old-content\n' > "$mob_dir/tfm"
    chmod 0755 "$mob_dir/tfm"
}

assert_old_binary() {
    aob_dir=${1:-"$HOME/bin"}
    aob_content=$(cat "$aob_dir/tfm")
    if [ "$aob_content" != "old-content" ]; then
        fail "old binary changed: expected old-content, got [$aob_content]"
    fi
}

make_data_tree() {
    mkdir -p "$HOME/.config/tfm" "$HOME/.local/share/tfm" "$HOME/.local/state/tfm" "$HOME/.cache/tfm"
    printf 'config\n' > "$HOME/.config/tfm/config.toml"
    printf 'data\n' > "$HOME/.local/share/tfm/data"
    printf 'state\n' > "$HOME/.local/state/tfm/state"
    printf 'cache\n' > "$HOME/.cache/tfm/cache"
    mkdir -p "$HOME/.local/bin"
    printf 'binary\n' > "$HOME/.local/bin/tfm"
    chmod 0755 "$HOME/.local/bin/tfm"
}

run_platform_case() {
    rpc_arch=$1
    capture env FAKE_OS=Linux FAKE_ARCH="$rpc_arch" FAKE_GLIBC="glibc 2.39" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin" --dry-run
    assert_rc "architecture $rpc_arch" 0 "$CAP_RC"
    assert_plain_output "architecture $rpc_arch dry run" "$CAP_OUT"
}

dump_fail() {
    printf '%s\n' "$1" >&2
}

# ---------------------------------------------------------------------------
# Platform, version, and options
# ---------------------------------------------------------------------------

test_platform_architectures() {
    run_platform_case x86_64
    assert_contains "x86_64 platform" "$CAP_OUT" "tfm: platform linux x86_64 (glibc 2.39)"
    assert_contains "x86_64 archive" "$CAP_OUT" "tfm: archive tfm-2.0.0-linux-x86_64.gz"
    run_platform_case amd64
    assert_contains "amd64 platform" "$CAP_OUT" "tfm: platform linux x86_64 (glibc 2.39)"
    run_platform_case aarch64
    assert_contains "aarch64 platform" "$CAP_OUT" "tfm: platform linux aarch64 (glibc 2.39)"
    assert_contains "aarch64 archive" "$CAP_OUT" "tfm: archive tfm-2.0.0-linux-aarch64.gz"
    run_platform_case arm64
    assert_contains "arm64 platform" "$CAP_OUT" "tfm: platform linux aarch64 (glibc 2.39)"

    capture env FAKE_OS=Linux FAKE_ARCH=x86_64 FAKE_GLIBC="glibc 2.35" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin" --dry-run
    assert_rc "glibc 2.35 accepted" 0 "$CAP_RC"
    assert_contains "glibc 2.35 platform" "$CAP_OUT" "tfm: platform linux x86_64 (glibc 2.35)"
}

test_platform_failures() {
    capture env FAKE_OS=Darwin FAKE_ARCH=x86_64 FAKE_GLIBC="glibc 2.39" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin"
    assert_rc "unsupported OS" 1 "$CAP_RC"
    assert_contains "unsupported OS message" "$CAP_ERR" "Requires Linux x86_64 or aarch64 and glibc 2.35 or newer."
    assert_contains "unsupported OS name" "$CAP_ERR" "Darwin"

    capture env FAKE_OS=Linux FAKE_ARCH=riscv64 FAKE_GLIBC="glibc 2.39" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin"
    assert_rc "unsupported arch" 1 "$CAP_RC"
    assert_contains "unsupported arch message" "$CAP_ERR" "Requires Linux x86_64 or aarch64 and glibc 2.35 or newer."
    assert_contains "unsupported arch name" "$CAP_ERR" "riscv64"

    capture env FAKE_OS=Linux FAKE_ARCH=x86_64 FAKE_GLIBC="glibc 2.34" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin"
    assert_rc "old glibc" 1 "$CAP_RC"
    assert_contains "old glibc message" "$CAP_ERR" "older than 2.35"
    assert_contains "old glibc required" "$CAP_ERR" "Requires Linux x86_64 or aarch64 and glibc 2.35 or newer."

    capture env FAKE_OS=Linux FAKE_ARCH=x86_64 FAKE_GETCONF_RC=1 \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin"
    assert_rc "musl getconf failure" 1 "$CAP_RC"
    assert_contains "musl glibc requirement" "$CAP_ERR" "glibc 2.35 or newer is required"

    capture env FAKE_OS=Linux FAKE_ARCH=x86_64 FAKE_GLIBC="musl 1.2.4" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin"
    assert_rc "musl output" 1 "$CAP_RC"
    assert_contains "musl output glibc requirement" "$CAP_ERR" "glibc 2.35 or newer is required"
    assert_log_absent "platform failure before download" "download"
}

test_missing_tools() {
    for mt_tool in sh curl gzip mktemp chmod mv rm mkdir sha256sum getconf uname; do
        make_minbin "$CASE/min-$mt_tool" "$mt_tool"
        capture env PATH="$CASE/min-$mt_tool" TMPDIR="$TMPDIR" HOME="$HOME" \
            LC_ALL=C TERM=dumb SHELL=/bin/bash \
            FAKE_OS=Linux FAKE_ARCH=x86_64 FAKE_GLIBC="glibc 2.39" \
            "$SHELL_BIN" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin"
        assert_rc "missing tool $mt_tool" 1 "$CAP_RC"
        assert_contains "missing tool name $mt_tool" "$CAP_ERR" "missing required tools:"
        assert_contains "missing tool list $mt_tool" "$CAP_ERR" "$mt_tool"
    done
    assert_log_absent "missing tools before download" "download"
}

test_versions_and_tags() {
    capture "$RUN_SHELL" "$SCRIPT" --version 2.1.0 --dir "$HOME/bin"
    assert_rc "tag without v" 0 "$CAP_RC"
    assert_eq "installed tag without v" "tfm v2.1.0" "$("$HOME/bin/tfm" --version)"

    capture "$RUN_SHELL" "$SCRIPT" --version v2.0.0 --dir "$HOME/vbin" --dry-run
    assert_rc "tag with v dry run" 0 "$CAP_RC"
    assert_contains "tag with v version" "$CAP_OUT" "tfm: version v2.0.0"
    assert_contains "tag with v location" "$CAP_OUT" "tfm: location $HOME/vbin/tfm"

    capture env TFM_VERSION=v2.1.0 "$RUN_SHELL" "$SCRIPT" --dir "$HOME/envbin" --dry-run
    assert_rc "env version dry run" 0 "$CAP_RC"
    assert_contains "env version used" "$CAP_OUT" "tfm: version v2.1.0"

    capture env TFM_VERSION=2.0.0 "$RUN_SHELL" "$SCRIPT" --version v2.1.0 --dir "$HOME/flagbin" --dry-run
    assert_rc "flag beats env" 0 "$CAP_RC"
    assert_contains "flag version wins" "$CAP_OUT" "tfm: version v2.1.0"
}

test_versioned_script_and_latest() {
    make_script "$WORK/stamped.sh" "v2.1.0"
    SCRIPT=$WORK/stamped.sh
    capture "$RUN_SHELL" "$SCRIPT" --dir "$HOME/bin"
    assert_rc "stamped script" 0 "$CAP_RC"
    assert_eq "stamped install version" "tfm v2.1.0" "$("$HOME/bin/tfm" --version)"
    assert_log_absent "stamped script skips latest" "/releases/latest"
    assert_log_contains "stamped script downloads its tag" "/releases/download/v2.1.0/"

    SCRIPT=$WORK/install.sh
    capture "$RUN_SHELL" "$SCRIPT" --version latest --dir "$HOME/latest"
    assert_rc "explicit latest" 0 "$CAP_RC"
    assert_eq "explicit latest version" "tfm v2.0.0" "$("$HOME/latest/tfm" --version)"
    assert_log_contains "explicit latest redirect" "/releases/latest"
    assert_log_contains "explicit latest tag URL" "/releases/tag/v2.0.0"
    assert_log_contains "explicit latest archive" "/releases/download/v2.0.0/tfm-2.0.0-linux-x86_64.gz"

    capture env TFM_VERSION=2.0.0 "$RUN_SHELL" "$WORK/stamped.sh" --dir "$HOME/envbin" --dry-run
    assert_rc "env overrides stamped default" 0 "$CAP_RC"
    assert_contains "env beats stamped default" "$CAP_OUT" "tfm: version v2.0.0"
}

test_options_help_and_errors() {
    capture "$RUN_SHELL" "$SCRIPT" --help
    assert_rc "long help" 0 "$CAP_RC"
    assert_eq "help stderr empty" "" "$CAP_ERR"
    assert_contains "help usage" "$CAP_OUT" "Usage:"
    assert_contains "help options" "$CAP_OUT" "--version VERSION"
    assert_contains "help no-desktop option" "$CAP_OUT" "--no-desktop"
    assert_contains "help no-desktop env" "$CAP_OUT" "TFM_NO_DESKTOP=1"
    assert_contains "help environment" "$CAP_OUT" "Environment:"
    assert_contains "help examples" "$CAP_OUT" "Examples:"
    long_help=$CAP_OUT

    capture "$RUN_SHELL" "$SCRIPT" -h
    assert_rc "short help" 0 "$CAP_RC"
    assert_eq "short help same as long" "$long_help" "$CAP_OUT"
    assert_contains "short help options" "$CAP_OUT" "--keep-data"

    capture "$RUN_SHELL" "$SCRIPT" --version
    assert_rc "missing version value" 2 "$CAP_RC"
    assert_contains "missing version message" "$CAP_ERR" "--version requires a value"
    assert_contains "missing version help hint" "$CAP_ERR" "--help"

    capture "$RUN_SHELL" "$SCRIPT" --dir
    assert_rc "missing dir value" 2 "$CAP_RC"
    assert_contains "missing dir message" "$CAP_ERR" "--dir requires a value"
    assert_contains "missing dir help hint" "$CAP_ERR" "--help"

    capture "$RUN_SHELL" "$SCRIPT" --dir ""
    assert_rc "empty dir value" 2 "$CAP_RC"
    assert_contains "empty dir message" "$CAP_ERR" "--dir requires a non-empty value"

    capture "$RUN_SHELL" "$SCRIPT" --unknown
    assert_rc "unknown option" 2 "$CAP_RC"
    assert_contains "unknown option message" "$CAP_ERR" "unknown option: --unknown"
    assert_contains "unknown option help hint" "$CAP_ERR" "--help"

    capture "$RUN_SHELL" "$SCRIPT" extra
    assert_rc "extra argument" 2 "$CAP_RC"
    assert_contains "extra argument message" "$CAP_ERR" "unexpected argument: extra"

    capture "$RUN_SHELL" "$SCRIPT" --keep-data
    assert_rc "keep-data alone" 2 "$CAP_RC"
    assert_contains "keep-data alone message" "$CAP_ERR" "--keep-data requires --uninstall"

    capture "$RUN_SHELL" "$SCRIPT" --version bad/thing --dry-run
    assert_rc "malformed slash version" 2 "$CAP_RC"
    assert_contains "malformed slash help hint" "$CAP_ERR" "--help"

    capture "$RUN_SHELL" "$SCRIPT" --version -2.0.0 --dry-run
    assert_rc "leading dash version" 2 "$CAP_RC"
    assert_contains "leading dash message" "$CAP_ERR" "invalid version"

    capture "$RUN_SHELL" "$SCRIPT" --version "" --dry-run
    assert_rc "empty version" 2 "$CAP_RC"
    assert_contains "empty version message" "$CAP_ERR" "invalid version"

    capture env TFM_VERSION="2 0" "$RUN_SHELL" "$SCRIPT" --dir "$CASE/bin" --dry-run
    assert_rc "whitespace env version" 2 "$CAP_RC"
}

test_options_precedence_dirs_and_dry_run() {
    capture env TFM_VERSION=2.1.0 TFM_INSTALL_DIR="$CASE/envbin" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/flagbin" --dry-run
    assert_rc "option precedence dry run" 0 "$CAP_RC"
    assert_contains "flag version precedence" "$CAP_OUT" "tfm: version v2.0.0"
    assert_contains "flag dir precedence" "$CAP_OUT" "tfm: location $CASE/flagbin/tfm"

    capture env TFM_VERSION=2.1.0 TFM_INSTALL_DIR="$CASE/envbin" \
        "$RUN_SHELL" "$SCRIPT" --dry-run
    assert_rc "env precedence dry run" 0 "$CAP_RC"
    assert_contains "env version precedence" "$CAP_OUT" "tfm: version v2.1.0"
    assert_contains "env dir precedence" "$CAP_OUT" "tfm: location $CASE/envbin/tfm"

    capture env TFM_VERSION="" TFM_INSTALL_DIR="" "$RUN_SHELL" "$SCRIPT" --dry-run
    assert_rc "empty env ignored" 0 "$CAP_RC"
    assert_contains "empty env version default latest" "$CAP_OUT" "tfm: version v2.0.0"
    assert_contains "empty env dir default" "$CAP_OUT" "tfm: location $HOME/.local/bin/tfm"
    assert_log_contains "default latest request" "/releases/latest"

    capture "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "${TILDE}/mybin" --dry-run
    assert_rc "tilde dir" 0 "$CAP_RC"
    assert_contains "tilde dir expansion" "$CAP_OUT" "tfm: location $HOME/mybin/tfm"

    old_pwd=$PWD
    cd "$CASE" || fail "could not cd to case"
    capture "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "relbin" --dry-run
    cd "$old_pwd" || fail "could not restore pwd"
    assert_rc "relative dir" 0 "$CAP_RC"
    assert_contains "relative dir resolution" "$CAP_OUT" "tfm: location $CASE/relbin/tfm"

    : > "$SERVER_LOG"
    capture "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/new/nested" --dry-run
    assert_rc "dry run" 0 "$CAP_RC"
    assert_plain_output "dry run plain" "$CAP_OUT"
    assert_contains "dry run version" "$CAP_OUT" "tfm: version v2.0.0"
    assert_not_contains "dry run not installing" "$CAP_OUT" "tfm: installing"
    assert_file_absent "dry run target absent" "$CASE/new"
    assert_file_absent "dry run home bin absent" "$HOME/.local/bin"
    assert_eq "dry run temp dir untouched" "" "$(ls -A "$TMPDIR")"
    assert_eq "dry run no requests" "" "$(cat "$SERVER_LOG")"
}

test_sh_stdin_arguments() {
    capture_stdin "$SCRIPT_SRC" "$RUN_SHELL" -s -- --version 2.0.0 --dir "$HOME/stdinbin" --dry-run
    assert_rc "stdin script with args" 0 "$CAP_RC"
    assert_contains "stdin args applied" "$CAP_OUT" "tfm: location $HOME/stdinbin/tfm"

    MADE_STDIN="$WORK/install-stdin.sh"
    make_script "$MADE_STDIN" "latest"
    capture_stdin "$MADE_STDIN" "$RUN_SHELL" -s -- --version 2.1.0 --dir "$HOME/stdininst"
    assert_rc "stdin install with args" 0 "$CAP_RC"
    assert_eq "stdin install version" "tfm v2.1.0" "$("$HOME/stdininst/tfm" --version)"
}

# ---------------------------------------------------------------------------
# Install flow
# ---------------------------------------------------------------------------

test_install_success_and_replace() {
    capture env PATH="$HOME/bin:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "fresh install" 0 "$CAP_RC"
    assert_contains "fresh install stdout" "$CAP_OUT" "tfm: installed $HOME/bin/tfm"
    assert_contains "fresh install run line" "$CAP_OUT" "tfm: run tfm"
    assert_plain_output "fresh install plain" "$CAP_OUT"
    assert_file_exists "installed binary" "$HOME/bin/tfm"
    assert_mode_755 "installed binary mode" "$HOME/bin/tfm"
    assert_eq "installed version" "tfm v2.0.0" "$("$HOME/bin/tfm" --version)"
    assert_no_stage_files "$HOME/bin"
    assert_eq "success temp cleanup" "" "$(ls -A "$TMPDIR")"

    printf 'old-content\n' > "$HOME/bin/tfm"
    chmod 0644 "$HOME/bin/tfm"
    capture env PATH="$HOME/bin:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.1.0 --dir "$HOME/bin"
    assert_rc "replace install" 0 "$CAP_RC"
    assert_eq "replaced version" "tfm v2.1.0" "$("$HOME/bin/tfm" --version)"
    assert_mode_755 "replaced mode" "$HOME/bin/tfm"
    assert_no_stage_files "$HOME/bin"
    assert_eq "replace temp cleanup" "" "$(ls -A "$TMPDIR")"
}

test_install_destination_failures() {
    make_old_binary
    mkdir -p "$HOME/dirbin/tfm"
    capture "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/dirbin"
    assert_rc "directory at destination" 1 "$CAP_RC"
    assert_contains "directory at destination message" "$CAP_ERR" "a directory already exists at"
    assert_dir_exists "destination directory remains" "$HOME/dirbin/tfm"
    assert_old_binary "$HOME/bin"
    assert_no_stage_files "$HOME/dirbin"
    assert_eq "destination failure temp cleanup" "" "$(ls -A "$TMPDIR")"

    if [ "$(id -u)" -ne 0 ]; then
        mkdir -p "$HOME/ro"
        chmod 0555 "$HOME/ro"
        capture "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/ro/bin"
        assert_rc "unwritable destination" 1 "$CAP_RC"
        assert_contains "unwritable destination message" "$CAP_ERR" "install directory is not writable"
        assert_file_absent "unwritable child not created" "$HOME/ro/bin"
        chmod 0755 "$HOME/ro"
    fi
}

test_install_spaces_and_metacharacters() {
    weird_dir="$CASE/dir with space & star* dollar\$ quote'"
    capture "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$weird_dir"
    assert_rc "metacharacter dir" 0 "$CAP_RC"
    assert_file_exists "metacharacter binary" "$weird_dir/tfm"
    assert_eq "metacharacter version" "tfm v2.0.0" "$("$weird_dir/tfm" --version)"
    assert_mode_755 "metacharacter mode" "$weird_dir/tfm"
    assert_no_stage_files "$weird_dir"
    assert_eq "metacharacter temp cleanup" "" "$(ls -A "$TMPDIR")"
}

test_download_missing_release_and_checksum() {
    capture "$RUN_SHELL" "$SCRIPT" --version 9.9.9 --dir "$HOME/bin"
    assert_rc "missing release" 1 "$CAP_RC"
    assert_contains "missing release message" "$CAP_ERR" "could not find release v9.9.9"
    assert_contains "missing release promise" "$CAP_ERR" "tfm was not installed."
    assert_file_absent "missing release no binary" "$HOME/bin/tfm"
    assert_log_contains "missing release requested sums" "/releases/download/v9.9.9/SHA256SUMS"
    assert_log_absent "missing release stops before archive" ".gz"
    assert_eq "missing release temp cleanup" "" "$(ls -A "$TMPDIR")"

    make_release 9.1.0 9.1.0
    rm -f "$FIXTURE_ROOT/releases/download/v9.1.0/SHA256SUMS"
    : > "$SERVER_LOG"
    make_old_binary
    capture "$RUN_SHELL" "$SCRIPT" --version 9.1.0 --dir "$HOME/bin"
    assert_rc "missing checksum file" 1 "$CAP_RC"
    assert_contains "missing checksum file message" "$CAP_ERR" "SHA256SUMS"
    assert_contains "missing checksum release tag" "$CAP_ERR" "v9.1.0"
    assert_old_binary
    assert_log_contains "missing checksum requested sums" "/releases/download/v9.1.0/SHA256SUMS"
    assert_log_absent "missing checksum stops before archive" ".gz"
    assert_eq "missing checksum temp cleanup" "" "$(ls -A "$TMPDIR")"
}

test_download_checksum_entry_errors() {
    make_release 9.2.0 9.2.0
    (
        cd "$FIXTURE_ROOT/releases/download/v9.2.0" || exit 1
        printf '%s  %s\n' "$(sha256sum tfm-9.2.0-linux-aarch64.gz | cut -d' ' -f1)" \
            "tfm-9.2.0-linux-aarch64.gz" > SHA256SUMS
    )
    : > "$SERVER_LOG"
    make_old_binary
    capture "$RUN_SHELL" "$SCRIPT" --version 9.2.0 --dir "$HOME/bin"
    assert_rc "missing checksum entry" 1 "$CAP_RC"
    assert_contains "missing entry archive name" "$CAP_ERR" "tfm-9.2.0-linux-x86_64.gz"
    assert_contains "missing entry sums name" "$CAP_ERR" "SHA256SUMS"
    assert_old_binary
    assert_log_absent "missing entry stops before archive" "tfm-9.2.0-linux-x86_64.gz"
    assert_eq "missing entry temp cleanup" "" "$(ls -A "$TMPDIR")"

    make_release 9.3.0 9.3.0
    (
        cd "$FIXTURE_ROOT/releases/download/v9.3.0" || exit 1
        sha256sum tfm-9.3.0-linux-x86_64.gz tfm-9.3.0-linux-aarch64.gz > SHA256SUMS
        sha256sum tfm-9.3.0-linux-x86_64.gz >> SHA256SUMS
    )
    : > "$SERVER_LOG"
    make_old_binary
    capture "$RUN_SHELL" "$SCRIPT" --version 9.3.0 --dir "$HOME/bin"
    assert_rc "duplicate checksum entry" 1 "$CAP_RC"
    assert_contains "duplicate entry message" "$CAP_ERR" "Multiple entries name tfm-9.3.0-linux-x86_64.gz."
    assert_old_binary
    assert_log_absent "duplicate entry stops before archive" "tfm-9.3.0-linux-x86_64.gz"
    assert_eq "duplicate entry temp cleanup" "" "$(ls -A "$TMPDIR")"
}

test_download_checksum_mismatch() {
    make_release 9.4.0 9.4.0
    zero64=$(printf '%064d' 0)
    (
        cd "$FIXTURE_ROOT/releases/download/v9.4.0" || exit 1
        printf '%s  %s\n' "$zero64" "tfm-9.4.0-linux-x86_64.gz" > SHA256SUMS
    )
    : > "$SERVER_LOG"
    make_old_binary
    capture "$RUN_SHELL" "$SCRIPT" --version 9.4.0 --dir "$HOME/bin"
    assert_rc "checksum mismatch" 1 "$CAP_RC"
    assert_contains "mismatch cause" "$CAP_ERR" "could not verify tfm-9.4.0-linux-x86_64.gz"
    assert_contains "mismatch expected field" "$CAP_ERR" "expected: $zero64"
    assert_contains "mismatch actual field" "$CAP_ERR" "actual: "
    assert_contains "mismatch existing promise" "$CAP_ERR" "Existing $HOME/bin/tfm was not changed."
    assert_old_binary
    assert_log_contains "mismatch downloaded archive" "tfm-9.4.0-linux-x86_64.gz"
    assert_eq "mismatch temp cleanup" "" "$(ls -A "$TMPDIR")"
    assert_no_stage_files "$HOME/bin"
}

test_verify_skipped_and_missing_sha256sum() {
    capture "$RUN_SHELL" "$SCRIPT" --no-verify --version 2.0.0 --dir "$HOME/bin"
    assert_rc "skipped verify install" 0 "$CAP_RC"
    assert_contains "skipped warning" "$CAP_ERR" "tfm: warning: SHA-256 skipped"
    assert_not_contains "skipped no verified line" "$CAP_OUT" "verified SHA-256"
    assert_log_absent "skipped no sums fetch" "SHA256SUMS"
    assert_eq "skipped installed version" "tfm v2.0.0" "$("$HOME/bin/tfm" --version)"
    assert_eq "skipped temp cleanup" "" "$(ls -A "$TMPDIR")"

    : > "$SERVER_LOG"
    make_minbin "$CASE/min-no-sha" sha256sum
    capture env PATH="$CASE/min-no-sha" TMPDIR="$TMPDIR" HOME="$HOME" \
        LC_ALL=C TERM=dumb SHELL=/bin/bash \
        FAKE_OS=Linux FAKE_ARCH=x86_64 FAKE_GLIBC="glibc 2.39" \
        "$SHELL_BIN" "$SCRIPT" --version 2.0.0 --dir "$HOME/nosha"
    assert_rc "missing sha256sum" 1 "$CAP_RC"
    assert_contains "missing sha256sum name" "$CAP_ERR" "sha256sum"
    assert_file_absent "missing sha256sum no install" "$HOME/nosha/tfm"
    assert_log_absent "missing sha256sum before download" "download"
}

test_gzip_and_smoke_failures() {
    make_release 9.5.0 9.5.0
    mr_gz="$FIXTURE_ROOT/releases/download/v9.5.0/tfm-9.5.0-linux-x86_64.gz"
    mr_size=$(wc -c < "$mr_gz")
    mr_half=$((mr_size / 2))
    head -c "$mr_half" "$mr_gz" > "$mr_gz.tmp"
    mv "$mr_gz.tmp" "$mr_gz"
    write_sums 9.5.0
    : > "$SERVER_LOG"
    make_old_binary
    capture "$RUN_SHELL" "$SCRIPT" --version 9.5.0 --dir "$HOME/bin"
    assert_rc "truncated gzip" 1 "$CAP_RC"
    assert_contains "truncated gzip cause" "$CAP_ERR" "could not decompress tfm-9.5.0-linux-x86_64.gz"
    assert_old_binary
    assert_eq "truncated gzip temp cleanup" "" "$(ls -A "$TMPDIR")"
    assert_no_stage_files "$HOME/bin"

    make_release 9.6.0 9.6.9
    : > "$SERVER_LOG"
    make_old_binary
    capture "$RUN_SHELL" "$SCRIPT" --version 9.6.0 --dir "$HOME/bin"
    assert_rc "version mismatch" 1 "$CAP_RC"
    assert_contains "version mismatch cause" "$CAP_ERR" "unexpected version from tfm-9.6.0-linux-x86_64.gz"
    assert_contains "version mismatch reported" "$CAP_ERR" "reported: tfm v9.6.9"
    assert_contains "version mismatch expected" "$CAP_ERR" "expected: tfm v9.6.0"
    assert_old_binary
    assert_eq "version mismatch temp cleanup" "" "$(ls -A "$TMPDIR")"
    assert_no_stage_files "$HOME/bin"
}

test_signal_cleanup() {
    for sc_sig in TERM INT; do
        : > "$SERVER_LOG"
        sc_bin="$HOME/bin-$sc_sig"
        env --default-signal=INT --default-signal=TERM \
            PATH="$FAKEBIN:$REAL_PATH" "$RUN_SHELL" "$SCRIPT" \
            --version 2.2.0 --dir "$sc_bin" >"$WORK/sig.out" 2>"$WORK/sig.err" &
        sc_pid=$!
        sc_i=0
        while [ "$sc_i" -lt 200 ]; do
            case "$(cat "$SERVER_LOG")" in
                *"tfm-2.2.0-linux-x86_64.gz"*) break ;;
            esac
            sleep 0.05
            sc_i=$((sc_i + 1))
        done
        sc_found=0
        for sc_tmp in "$TMPDIR"/tfm-install.*; do
            [ -d "$sc_tmp" ] || continue
            sc_found=1
        done
        [ "$sc_found" -eq 1 ] || fail "signal $sc_sig: installer temp dir not observed"
        kill "-$sc_sig" "$sc_pid"
        sc_rc=0
        wait "$sc_pid" || sc_rc=$?
        case $sc_sig in
            TERM) assert_rc "TERM exit status" 143 "$sc_rc" ;;
            INT) assert_rc "INT exit status" 130 "$sc_rc" ;;
        esac
        assert_eq "signal $sc_sig temp cleanup" "" "$(ls -A "$TMPDIR")"
        assert_file_absent "signal $sc_sig no binary" "$sc_bin/tfm"
        assert_no_stage_files "$sc_bin"
    done
}

# ---------------------------------------------------------------------------
# Uninstall
# ---------------------------------------------------------------------------

test_uninstall_default_and_keep_data() {
    make_data_tree
    capture "$RUN_SHELL" "$SCRIPT" --uninstall
    assert_rc "uninstall default" 0 "$CAP_RC"
    assert_plain_output "uninstall default plain" "$CAP_OUT"
    expected_default="tfm: removed $HOME/.config/tfm
tfm: removed $HOME/.local/share/tfm
tfm: removed $HOME/.local/state/tfm
tfm: removed $HOME/.cache/tfm
tfm: removed $HOME/.local/bin/tfm
tfm: settings, sessions, and caches were removed"
    assert_eq "uninstall default order and output" "$expected_default" "$CAP_OUT"
    assert_eq "uninstall default stderr" "" "$CAP_ERR"
    assert_file_absent "config removed" "$HOME/.config/tfm"
    assert_file_absent "data removed" "$HOME/.local/share/tfm"
    assert_file_absent "state removed" "$HOME/.local/state/tfm"
    assert_file_absent "cache removed" "$HOME/.cache/tfm"
    assert_file_absent "binary removed" "$HOME/.local/bin/tfm"
    assert_dir_exists "config parent remains" "$HOME/.config"
    assert_dir_exists "data parent remains" "$HOME/.local/share"
    assert_dir_exists "state parent remains" "$HOME/.local/state"
    assert_dir_exists "cache parent remains" "$HOME/.cache"
    assert_dir_exists "install directory remains" "$HOME/.local/bin"
    assert_log_absent "uninstall no network" "/releases/"

    new_case
    make_data_tree
    capture "$RUN_SHELL" "$SCRIPT" --uninstall --keep-data
    assert_rc "uninstall keep data" 0 "$CAP_RC"
    expected_keep="tfm: removed $HOME/.local/bin/tfm
tfm: settings and data were kept"
    assert_eq "uninstall keep data output" "$expected_keep" "$CAP_OUT"
    assert_eq "uninstall keep data stderr" "" "$CAP_ERR"
    assert_file_absent "keep data binary removed" "$HOME/.local/bin/tfm"
    assert_dir_exists "keep config" "$HOME/.config/tfm"
    assert_dir_exists "keep data" "$HOME/.local/share/tfm"
    assert_dir_exists "keep state" "$HOME/.local/state/tfm"
    assert_dir_exists "keep cache" "$HOME/.cache/tfm"
    assert_file_exists "keep config file" "$HOME/.config/tfm/config.toml"
}

test_uninstall_absent_and_keep_data_usage() {
    make_data_tree
    rm -f "$HOME/.local/bin/tfm"
    capture "$RUN_SHELL" "$SCRIPT" --uninstall
    assert_rc "absent binary uninstall" 0 "$CAP_RC"
    assert_not_contains "absent binary no binary line" "$CAP_OUT" ".local/bin/tfm"
    assert_file_absent "absent binary data purged" "$HOME/.config/tfm"
    assert_file_absent "absent binary data dir purged" "$HOME/.cache/tfm"

    new_case
    capture "$RUN_SHELL" "$SCRIPT" --uninstall
    assert_rc "all absent uninstall" 0 "$CAP_RC"
    assert_eq "all absent summary" "tfm: settings, sessions, and caches were removed" "$CAP_OUT"
    assert_eq "all absent stderr" "" "$CAP_ERR"

    new_case
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    run_tty --uninstall
    assert_rc "tty all absent uninstall" 0 "$TTY_RC"
    assert_contains "tty all absent wordmark" "$TTY_OUT" "   ▀█▀ █▀▀ █▀▄▀█"
    assert_has_line "$TTY_OUT" "  Settings, sessions, and caches were removed." "tty all absent summary"
    case $TTY_OUT in
        *"$NL$NL$NL"*) fail "tty all absent has extra blank lines" ;;
    esac

    new_case
    capture "$RUN_SHELL" "$SCRIPT" --keep-data
    assert_rc "keep-data usage" 2 "$CAP_RC"
    assert_contains "keep-data usage message" "$CAP_ERR" "--keep-data requires --uninstall"
    assert_contains "keep-data usage help" "$CAP_ERR" "--help"
}

test_uninstall_xdg_and_overrides() {
    make_data_tree
    xdg_cfg="$CASE/xdg-config"
    xdg_cache="$CASE/xdg-cache"
    alt_cfg="$CASE/alt/config.toml"
    alt_cache="$CASE/alt/cache/tfm"
    mkdir -p "$xdg_cfg/tfm" "$xdg_cache/tfm" "$CASE/alt/cache/tfm" "$CASE/rel-data/tfm"
    printf 'xdgconfig\n' > "$xdg_cfg/tfm/c.toml"
    printf 'xdgcache\n' > "$xdg_cache/tfm/c"
    printf 'altconfig\n' > "$alt_cfg"
    printf 'altcache\n' > "$alt_cache/c"
    # Add data under the fallback locations as well as the stale default cache.
    mkdir -p "$HOME/.local/share/tfm" "$HOME/.local/state/tfm" "$HOME/.cache/tfm"
    printf 'fallback data\n' > "$HOME/.local/share/tfm/data"
    printf 'fallback state\n' > "$HOME/.local/state/tfm/state"
    printf 'unused cache\n' > "$HOME/.cache/tfm/cache"
    old_pwd=$PWD
    cd "$CASE" || fail "cd case for relative xdg"
    capture env XDG_CONFIG_HOME="$xdg_cfg" XDG_DATA_HOME="rel-data" XDG_STATE_HOME="" \
        XDG_CACHE_HOME="$xdg_cache" TFM_CONFIG="$alt_cfg" TFM_CACHE_HOME="$CASE/alt/cache" \
        "$RUN_SHELL" "$SCRIPT" --uninstall
    cd "$old_pwd" || fail "restore pwd after xdg"
    assert_rc "xdg uninstall" 0 "$CAP_RC"
    assert_file_absent "xdg config removed" "$xdg_cfg/tfm"
    assert_file_absent "fallback data removed" "$HOME/.local/share/tfm"
    assert_file_absent "fallback state removed" "$HOME/.local/state/tfm"
    assert_file_absent "xdg cache removed" "$xdg_cache/tfm"
    assert_file_absent "binary removed with xdg" "$HOME/.local/bin/tfm"
    assert_dir_exists "relative data untouched" "$CASE/rel-data/tfm"
    assert_dir_exists "default config untouched when xdg set" "$HOME/.config/tfm"
    assert_dir_exists "default cache untouched when xdg set" "$HOME/.cache/tfm"
    assert_file_exists "alt config untouched" "$alt_cfg"
    assert_file_exists "alt cache untouched" "$alt_cache/c"
}

test_uninstall_missing_paths_and_symlinks() {
    mkdir -p "$HOME/.config/tfm" "$HOME/.local/bin" "$HOME/.local/share"
    printf 'cfg\n' > "$HOME/.config/tfm/config.toml"
    target_dir="$CASE/target-tfm"
    target_bin="$CASE/old-tfm"
    mkdir -p "$target_dir"
    printf 'target\n' > "$target_dir/file"
    printf 'old target\n' > "$target_bin"
    ln -s "$target_dir" "$HOME/.local/share/tfm"
    ln -s "$target_bin" "$HOME/.local/bin/tfm"
    capture "$RUN_SHELL" "$SCRIPT" --uninstall
    assert_rc "symlink uninstall" 0 "$CAP_RC"
    assert_file_absent "config removed" "$HOME/.config/tfm"
    assert_file_absent "data symlink removed" "$HOME/.local/share/tfm"
    assert_dir_exists "data symlink target remains" "$target_dir"
    assert_file_exists "data symlink target file remains" "$target_dir/file"
    assert_file_absent "binary symlink removed" "$HOME/.local/bin/tfm"
    assert_file_exists "binary symlink target remains" "$target_bin"
    assert_dir_exists "install dir remains with symlink" "$HOME/.local/bin"
    assert_log_absent "symlink uninstall no network" "/releases/"

    new_case
    mkdir -p "$HOME/.local/bin"
    printf 'bin\n' > "$HOME/.local/bin/tfm"
    capture "$RUN_SHELL" "$SCRIPT" --uninstall
    assert_rc "missing data paths skipped" 0 "$CAP_RC"
    assert_eq "missing data output" "tfm: removed $HOME/.local/bin/tfm
tfm: settings, sessions, and caches were removed" "$CAP_OUT"
    assert_eq "missing data stderr" "" "$CAP_ERR"
}

test_uninstall_partial_failure() {
    if [ "$(id -u)" -eq 0 ]; then
        return 0
    fi
    make_data_tree
    chmod 0555 "$HOME/.config"
    capture "$RUN_SHELL" "$SCRIPT" --uninstall
    assert_rc "partial data failure" 1 "$CAP_RC"
    assert_contains "partial failure failed path" "$CAP_ERR" "$HOME/.config/tfm"
    assert_contains "partial failure message" "$CAP_ERR" "could not remove tfm data"
    assert_contains "partial failure promise" "$CAP_ERR" "Existing $HOME/.local/bin/tfm was left in place."
    assert_dir_exists "failed data remains" "$HOME/.config/tfm"
    assert_file_exists "binary left in place" "$HOME/.local/bin/tfm"
    assert_file_absent "other data removed" "$HOME/.local/share/tfm"
    assert_file_absent "other state removed" "$HOME/.local/state/tfm"
    assert_file_absent "other cache removed" "$HOME/.cache/tfm"
    chmod 0755 "$HOME/.config"
}

test_uninstall_directory_destination() {
    mkdir -p "$HOME/.local/bin/tfm" "$HOME/.config/tfm"
    capture "$RUN_SHELL" "$SCRIPT" --uninstall
    assert_rc "uninstall directory destination" 1 "$CAP_RC"
    assert_contains "directory destination message" "$CAP_ERR" "could not remove binary at"
    assert_dir_exists "directory destination remains" "$HOME/.local/bin/tfm"
    assert_file_absent "data removed before binary failure" "$HOME/.config/tfm"
}

test_uninstall_dry_run() {
    make_data_tree
    rm -rf "$HOME/.local/state/tfm"
    capture "$RUN_SHELL" "$SCRIPT" --uninstall --dry-run
    assert_rc "uninstall dry run" 0 "$CAP_RC"
    expected_dry="tfm: would remove $HOME/.local/bin/tfm
tfm: would remove $HOME/.config/tfm
tfm: would remove $HOME/.local/share/tfm
tfm: would remove $HOME/.cache/tfm
tfm: dry run, nothing changed"
    assert_eq "uninstall dry run output" "$expected_dry" "$CAP_OUT"
    assert_file_exists "dry run binary untouched" "$HOME/.local/bin/tfm"
    assert_file_exists "dry run config untouched" "$HOME/.config/tfm/config.toml"
    assert_file_exists "dry run cache untouched" "$HOME/.cache/tfm/cache"

    capture "$RUN_SHELL" "$SCRIPT" --uninstall --keep-data --dry-run
    assert_rc "uninstall dry run keep data" 0 "$CAP_RC"
    assert_contains "dry run keep binary" "$CAP_OUT" "tfm: would remove $HOME/.local/bin/tfm"
    assert_contains "dry run keep config" "$CAP_OUT" "tfm: would keep $HOME/.config/tfm"
    assert_contains "dry run keep cache" "$CAP_OUT" "tfm: would keep $HOME/.cache/tfm"
    assert_not_contains "dry run keep no remove data" "$CAP_OUT" "would remove $HOME/.config/tfm"

    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    run_tty --uninstall --keep-data --dry-run
    assert_rc "tty uninstall dry run" 0 "$TTY_RC"
    assert_contains "tty dry run keep mark" "$TTY_OUT" "${TILDE}/.config/tfm (kept)"
    assert_contains "tty dry run keeps data" "$TTY_OUT" "(kept)"
    assert_contains "tty dry run unchanged note" "$TTY_OUT" "Dry run. Nothing was changed."
}

test_uninstall_minimal_path_no_network() {
    make_data_tree
    min_rm_dir="$CASE/rm-only"
    mkdir -p "$min_rm_dir"
    rm_real=$(command -v rm)
    ln -s "$rm_real" "$min_rm_dir/rm"
    capture env PATH="$min_rm_dir" HOME="$HOME" TMPDIR="$TMPDIR" \
        LC_ALL=C TERM=dumb SHELL=/bin/bash \
        "$SHELL_BIN" "$SCRIPT" --uninstall
    assert_rc "uninstall minimal path" 0 "$CAP_RC"
    assert_file_absent "uninstall minimal binary gone" "$HOME/.local/bin/tfm"
    assert_file_absent "uninstall minimal data gone" "$HOME/.config/tfm"
    assert_log_absent "uninstall minimal no network" "/releases/"
}

# ---------------------------------------------------------------------------
# PATH reporting
# ---------------------------------------------------------------------------

test_path_reporting_plain() {
    make_bashrc="$HOME/.bashrc"
    printf 'before bashrc\n' > "$make_bashrc"
    printf 'before zshrc\n' > "$HOME/.zshrc"
    mkdir -p "$HOME/.config/fish"
    printf 'before fish\n' > "$HOME/.config/fish/config.fish"

    capture env PATH="$FAKEBIN:$REAL_PATH" SHELL=/bin/bash \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "absent PATH install" 0 "$CAP_RC"
    assert_contains "bash plain hint" "$CAP_OUT" "tfm: add $HOME/bin to PATH (see ~/.bashrc)"
    assert_not_contains "absent PATH no run line" "$CAP_OUT" "tfm: run tfm"
    assert_eq "bashrc untouched" "before bashrc" "$(cat "$HOME/.bashrc")"
    assert_eq "zshrc untouched" "before zshrc" "$(cat "$HOME/.zshrc")"
    assert_eq "fish config untouched" "before fish" "$(cat "$HOME/.config/fish/config.fish")"

    new_case
    capture env PATH="$FAKEBIN:$REAL_PATH" SHELL=/bin/zsh \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "zsh absent PATH" 0 "$CAP_RC"
    assert_contains "zsh plain hint" "$CAP_OUT" "tfm: add $HOME/bin to PATH (see ~/.zshrc)"

    new_case
    capture env PATH="$FAKEBIN:$REAL_PATH" SHELL=/usr/bin/fish \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "fish absent PATH" 0 "$CAP_RC"
    assert_contains "fish plain hint" "$CAP_OUT" "tfm: run fish_add_path $HOME/bin (see ~/.config/fish/config.fish)"

    new_case
    capture env PATH="$FAKEBIN:$REAL_PATH" SHELL= \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "unknown shell absent PATH" 0 "$CAP_RC"
    assert_contains "unknown shell plain hint" "$CAP_OUT" "tfm: add $HOME/bin to PATH (see your shell startup file)"

    new_case
    capture env PATH="$HOME/bin:$FAKEBIN:$REAL_PATH" SHELL=/bin/bash \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "selected PATH install" 0 "$CAP_RC"
    assert_contains "selected PATH run line" "$CAP_OUT" "tfm: run tfm"
    assert_not_contains "selected PATH no hint" "$CAP_OUT" "add $HOME/bin to PATH"

    new_case
    other_dir="$CASE/other"
    mkdir -p "$other_dir"
    printf '#!/bin/sh\nprintf "other\\n"\n' > "$other_dir/tfm"
    chmod 0755 "$other_dir/tfm"
    capture env PATH="$other_dir:$HOME/bin:$FAKEBIN:$REAL_PATH" SHELL=/bin/bash \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "shadow PATH install" 0 "$CAP_RC"
    assert_contains "shadow plain hint" "$CAP_OUT" "tfm: PATH uses $other_dir/tfm; installed $HOME/bin/tfm"
    assert_not_contains "shadow no run line" "$CAP_OUT" "tfm: run tfm"

    new_case
    mkdir -p "$HOME/realbin"
    ln -s "$HOME/realbin" "$CASE/linkbin"
    capture env PATH="$CASE/linkbin:$FAKEBIN:$REAL_PATH" SHELL=/bin/bash \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/realbin"
    assert_rc "physical PATH install" 0 "$CAP_RC"
    assert_contains "physical path selected" "$CAP_OUT" "tfm: run tfm"
    assert_not_contains "physical path not shadow" "$CAP_OUT" "PATH uses "
}

test_path_reporting_tty_hints() {
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    capture env PATH="$FAKEBIN:$REAL_PATH" SHELL=/bin/bash \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "bash hint install" 0 "$CAP_RC"
    # Re-run through a PTY for the block hint.
    SHELL=/bin/bash
    export SHELL
    run_tty --version 2.0.0 --dir "$HOME/bin2"
    assert_rc "tty bash hint" 0 "$TTY_RC"
    assert_has_line "$TTY_OUT" "  Next: add ~/bin2 to PATH, then open a new terminal" "tty bash next"
    assert_has_line "$TTY_OUT" "    export PATH=\"\$HOME/bin2:\$PATH\"" "tty bash export"
    assert_has_line "$TTY_OUT" "  Add that line to ~/.bashrc to keep it." "tty bash rc"

    new_case
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    SHELL=/usr/bin/fish
    export SHELL
    run_tty --version 2.0.0 --dir "$HOME/bin2"
    assert_rc "tty fish hint" 0 "$TTY_RC"
    assert_has_line "$TTY_OUT" "  Next: add ~/bin2 to PATH, then open a new terminal" "tty fish next"
    assert_has_line "$TTY_OUT" "    fish_add_path ~/bin2" "tty fish command"
    assert_has_line "$TTY_OUT" "  Add that line to ~/.config/fish/config.fish to keep it." "tty fish rc"

    run_tty --version 2.0.0 --dir "$HOME/bin space"
    assert_rc "tty fish quoted hint" 0 "$TTY_RC"
    assert_has_line "$TTY_OUT" "    fish_add_path \"\$HOME/bin space\"" "tty fish quoted command"

    new_case
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    other_dir="$CASE/other"
    mkdir -p "$other_dir"
    printf '#!/bin/sh\nprintf "other\\n"\n' > "$other_dir/tfm"
    chmod 0755 "$other_dir/tfm"
    PATH="$other_dir:$HOME/bin:$FAKEBIN:$REAL_PATH"
    export PATH
    SHELL=/bin/bash
    export SHELL
    run_tty --version 2.0.0 --dir "$HOME/bin"
    assert_rc "tty shadow" 0 "$TTY_RC"
    assert_contains "tty shadow header" "$TTY_OUT" "Next: another tfm comes first on PATH"
    assert_contains "tty shadow installed" "$TTY_OUT" "${TILDE}/bin/tfm"
    assert_contains "tty shadow other" "$TTY_OUT" "$other_dir/tfm"
}

# ---------------------------------------------------------------------------
# Rendering and progress
# ---------------------------------------------------------------------------

test_rendering_plain_and_stderr() {
    capture "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "plain rendering install" 0 "$CAP_RC"
    assert_plain_output "plain rendering stdout" "$CAP_OUT"
    assert_contains "plain rendering has tfm lines" "$CAP_OUT" "tfm: installing v2.0.0 for linux x86_64 (glibc 2.39)"
    assert_contains "plain rendering download start" "$CAP_OUT" "tfm: downloading tfm-2.0.0-linux-x86_64.gz"
    assert_contains "plain rendering download end" "$CAP_OUT" "tfm: downloaded "
    assert_contains "plain rendering verified" "$CAP_OUT" "tfm: verified SHA-256"
    assert_contains "plain rendering installed" "$CAP_OUT" "tfm: installed $HOME/bin/tfm"
    assert_eq "plain success stderr" "" "$CAP_ERR"

    new_case
    make_release 9.7.0 9.7.0
    zero64=$(printf '%064d' 0)
    (
        cd "$FIXTURE_ROOT/releases/download/v9.7.0" || exit 1
        printf '%s  %s\n' "$zero64" "tfm-9.7.0-linux-x86_64.gz" > SHA256SUMS
    )
    make_old_binary
    capture "$RUN_SHELL" "$SCRIPT" --version 9.7.0 --dir "$HOME/bin"
    assert_rc "plain failure install" 1 "$CAP_RC"
    assert_contains "plain failure stderr cause" "$CAP_ERR" "tfm: error: could not verify"
    assert_contains "plain failure stderr old promise" "$CAP_ERR" "tfm: Existing $HOME/bin/tfm was not changed."
    assert_contains "plain failure stdout progress" "$CAP_OUT" "tfm: installing v9.7.0"
    assert_not_contains "plain failure promise not on stdout" "$CAP_OUT" "was not changed"
}

test_rendering_tty_wordmark_color_and_alignment() {
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    COLORTERM=truecolor
    export COLORTERM
    unset NO_COLOR || true
    run_tty --version 2.0.0 --dir "$HOME/bin" --dry-run
    assert_rc "tty color dry run" 0 "$TTY_RC"
    assert_contains "truecolor wordmark top" "$TTY_OUT" "   ${ESC_T}[38;2;122;162;247m▀█▀ █▀▀ █▀▄▀█${ESC_T}[0m"
    assert_contains "truecolor wordmark bottom" "$TTY_OUT" "   ${ESC_T}[38;2;122;162;247m █  █▀  █ ▀ █${ESC_T}[0m"
    assert_has_line "$TTY_OUT" "  Dry run. Nothing was changed." "dry run ending"

    new_case
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    unset COLORTERM NO_COLOR || true
    run_tty --version 2.0.0 --dir "$HOME/bin" --dry-run
    assert_rc "tty 256 fallback dry run" 0 "$TTY_RC"
    assert_contains "256 blue wordmark" "$TTY_OUT" "   ${ESC_T}[38;5;111m▀█▀ █▀▀ █▀▄▀█${ESC_T}[0m"
    assert_not_contains "256 no truecolor" "$TTY_OUT" "38;2;"

    new_case
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    run_tty --version 2.0.0 --dir "$HOME/bin" --dry-run
    assert_rc "tty NO_COLOR dry run" 0 "$TTY_RC"
    assert_not_contains "NO_COLOR disables escapes" "$TTY_OUT" "${ESC_T}["
    assert_contains "NO_COLOR wordmark plain" "$TTY_OUT" "   ▀█▀ █▀▀ █▀▄▀█"
    assert_has_line "$TTY_OUT" "  version    v2.0.0" "aligned version"
    assert_has_line "$TTY_OUT" "  platform   linux x86_64 (glibc 2.39)" "aligned platform"
    assert_has_line "$TTY_OUT" "  location   ~/bin/tfm" "aligned location"
    assert_has_line "$TTY_OUT" "  archive    tfm-2.0.0-linux-x86_64.gz" "aligned archive"
    assert_has_line "$TTY_OUT" "  verify     SHA256SUMS" "aligned verify"

    new_case
    TERM=xterm-256color
    export TERM
    LC_ALL=C
    export LC_ALL
    unset COLORTERM NO_COLOR || true
    run_tty --version 2.0.0 --dir "$HOME/bin" --dry-run
    assert_rc "ascii fallback dry run" 0 "$TTY_RC"
    assert_contains "ascii fallback title" "$TTY_OUT" "   ${ESC_T}[38;5;111mtfm${ESC_T}[0m"
    assert_not_contains "ascii fallback no block glyphs" "$TTY_OUT" "▀"
    assert_not_contains "ascii fallback no check" "$TTY_OUT" "✓"

    new_case
    TERM=dumb
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    run_tty --version 2.0.0 --dir "$HOME/bin" --dry-run
    assert_rc "TERM dumb dry run" 0 "$TTY_RC"
    assert_plain_output "TERM dumb plain" "$TTY_OUT"
    assert_not_contains "TERM dumb no wordmark" "$TTY_OUT" "▀"
}

test_rendering_tty_ascii_symbols_and_stderr() {
    TERM=xterm-256color
    export TERM
    LC_ALL=C
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    run_tty --version 2.0.0 --dir "$HOME/bin"
    assert_rc "tty ascii install" 0 "$TTY_RC"
    assert_not_contains "ascii install no unicode block" "$TTY_OUT" "▀"
    assert_not_contains "ascii install no unicode check" "$TTY_OUT" "✓"
    assert_contains "ascii install ok downloaded" "$TTY_OUT" "  ok downloaded  "
    assert_contains "ascii install ok installed" "$TTY_OUT" "  ok installed"

    new_case
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    make_old_binary
    run_tty --version 9.9.9 --dir "$HOME/bin"
    assert_rc "tty missing release" 1 "$TTY_RC"
    assert_contains "tty failure wordmark" "$TTY_ERR" "▀█▀ █▀▀ █▀▄▀█"
    assert_contains "tty failure cause" "$TTY_ERR" "could not find release v9.9.9"
    assert_contains "tty failure existing promise" "$TTY_ERR" "Existing ~/bin/tfm was not changed."
    assert_not_contains "tty failure stdout no wordmark" "$TTY_OUT" "▀"
    assert_not_contains "tty failure stdout no cause" "$TTY_OUT" "could not find release"

    new_case
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    run_tty --version 9.9.9 --dir "$HOME/bin"
    assert_rc "tty missing release absent" 1 "$TTY_RC"
    assert_contains "tty absent promise" "$TTY_ERR" "tfm was not installed."
    assert_not_contains "tty absent no existing wording" "$TTY_ERR" "was not changed"

    new_case
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    run_tty --no-verify --version 2.0.0 --dir "$HOME/bin"
    assert_rc "tty skipped verify" 0 "$TTY_RC"
    assert_contains "tty skipped warning stderr" "$TTY_ERR" "skipped     SHA-256"
    assert_not_contains "tty skipped warning not stdout" "$TTY_OUT" "skipped     SHA-256"
    assert_contains "tty skipped downloaded" "$TTY_OUT" "downloaded  "
    assert_contains "tty skipped installed" "$TTY_OUT" "installed"
}

test_rendering_tty_progress_and_cleanup() {
    TERM=xterm-256color
    export TERM
    LC_ALL=C.UTF-8
    export LC_ALL
    NO_COLOR=1
    export NO_COLOR
    run_tty --version 2.2.0 --dir "$HOME/bin"
    assert_rc "tty progress install" 0 "$TTY_RC"
    assert_contains "tty progress line" "$TTY_OUT" "${CR_T}  downloading  "
    assert_contains "tty progress bytes" "$TTY_OUT" " B / "
    assert_contains "tty progress clear" "$TTY_OUT" "${CR_T}"
    assert_contains "tty progress final installed" "$TTY_OUT" "installed"
    assert_eq "tty progress temp cleanup" "" "$(ls -A "$TMPDIR")"
    assert_no_stage_files "$HOME/bin"
}

test_desktop_install_calls_and_skips() {
    fake_log="$CASE/fake.log"
    capture env TFM_FAKE_LOG="$fake_log" "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "desktop install success" 0 "$CAP_RC"
    assert_eq "desktop install plain stderr" "" "$CAP_ERR"
    assert_contains "desktop install output path" "$CAP_OUT" "tfm: desktop $HOME/.local/share/applications/tfm.desktop"
    assert_contains "desktop install invocation" "$(cat "$fake_log")" "desktop install"

    new_case
    fake_log="$CASE/fake.log"
    capture env TFM_FAKE_LOG="$fake_log" TFM_NO_DESKTOP=1 \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "TFM_NO_DESKTOP install" 0 "$CAP_RC"
    assert_contains "TFM_NO_DESKTOP skipped line" "$CAP_OUT" "tfm: desktop skipped"
    if [ -f "$fake_log" ] && grep -q "desktop install" "$fake_log" 2>/dev/null; then
        fail "TFM_NO_DESKTOP still invoked desktop install"
    fi

    new_case
    fake_log="$CASE/fake.log"
    capture env TFM_FAKE_LOG="$fake_log" "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin" --no-desktop
    assert_rc "--no-desktop install" 0 "$CAP_RC"
    assert_contains "--no-desktop skipped line" "$CAP_OUT" "tfm: desktop skipped"
    if [ -f "$fake_log" ] && grep -q "desktop install" "$fake_log" 2>/dev/null; then
        fail "--no-desktop still invoked desktop install"
    fi

    new_case
    capture env TFM_FAKE_DESKTOP_FAIL=1 "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin"
    assert_rc "desktop failure warns" 0 "$CAP_RC"
    assert_contains "desktop failure warning" "$CAP_ERR" "tfm: warning: desktop"
    assert_contains "desktop failure keeps install" "$CAP_OUT" "tfm: installed $HOME/bin/tfm"

    new_case
    fake_log="$CASE/fake.log"
    capture env TFM_FAKE_LOG="$fake_log" "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$HOME/bin" --dry-run
    assert_rc "desktop dry run" 0 "$CAP_RC"
    assert_contains "desktop dry run target" "$CAP_OUT" "tfm: desktop $HOME/.local/share/applications/tfm.desktop"
    if [ -f "$fake_log" ] && [ -s "$fake_log" ]; then
        fail "dry-run invoked the binary: $(cat "$fake_log")"
    fi
    assert_file_absent "desktop dry run writes nothing" "$HOME/.local/share/applications/tfm.desktop"
}

test_desktop_uninstall_binary_and_fallback() {
    make_data_tree
    fake_log="$CASE/fake.log"
    cat > "$HOME/.local/bin/tfm" <<'EOF'
#!/bin/sh
if [ -n "${TFM_FAKE_LOG:-}" ]; then
  printf '%s\n' "$*" >> "$TFM_FAKE_LOG"
fi
exit 0
EOF
    chmod 0755 "$HOME/.local/bin/tfm"
    mkdir -p "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/scalable/apps" \
        "$HOME/.local/share/icons" "$HOME/.local/share/dbus-1/services" \
        "$HOME/.local/state/tfm"
    printf 'old entry\n' > "$HOME/.local/share/applications/tfm.desktop"
    printf 'old icon\n' > "$HOME/.local/share/icons/hicolor/scalable/apps/tfm.svg"
    printf 'old icon\n' > "$HOME/.local/share/icons/tfm.svg"
    printf 'old service\n' > "$HOME/.local/share/dbus-1/services/org.freedesktop.FileManager1.service"
    printf 'yes\n' > "$HOME/.local/state/tfm/default-file-manager"
    printf 'old.desktop\n' > "$HOME/.local/state/tfm/default-file-manager.prev"
    capture env TFM_FAKE_LOG="$fake_log" "$RUN_SHELL" "$SCRIPT" --uninstall
    assert_rc "uninstall calls desktop uninstall" 0 "$CAP_RC"
    assert_contains "uninstall desktop invocation" "$(cat "$fake_log")" "desktop uninstall"
    assert_file_absent "uninstall fallback entry" "$HOME/.local/share/applications/tfm.desktop"
    assert_file_absent "uninstall fallback icon" "$HOME/.local/share/icons/hicolor/scalable/apps/tfm.svg"
    assert_file_absent "uninstall fallback bare icon" "$HOME/.local/share/icons/tfm.svg"
    assert_file_absent "uninstall fallback service" "$HOME/.local/share/dbus-1/services/org.freedesktop.FileManager1.service"
    assert_file_absent "uninstall fallback marker" "$HOME/.local/state/tfm/default-file-manager"

    new_case
    mkdir -p "$HOME/.local/share/applications" "$HOME/.local/share/icons/hicolor/scalable/apps" \
        "$HOME/.local/share/icons"
    printf 'old entry\n' > "$HOME/.local/share/applications/tfm.desktop"
    printf 'old icon\n' > "$HOME/.local/share/icons/hicolor/scalable/apps/tfm.svg"
    printf 'old icon\n' > "$HOME/.local/share/icons/tfm.svg"
    capture "$RUN_SHELL" "$SCRIPT" --uninstall
    assert_rc "uninstall absent binary fallback" 0 "$CAP_RC"
    assert_file_absent "absent binary fallback entry" "$HOME/.local/share/applications/tfm.desktop"
    assert_file_absent "absent binary fallback icon" "$HOME/.local/share/icons/hicolor/scalable/apps/tfm.svg"
    assert_file_absent "absent binary fallback bare icon" "$HOME/.local/share/icons/tfm.svg"
}

make_legacy_fixture() {
    mf_bin="$CASE/bin dir"
    mf_data="$CASE/xdg data"
    mf_state="$CASE/xdg state"
    mf_config="$CASE/xdg config"
    mkdir -p "$mf_bin" "$mf_data/applications" "$mf_data/icons/hicolor/scalable/apps" \
        "$mf_data/icons" "$mf_data/tfm" "$mf_data/dbus-1/services" \
        "$mf_state/tfm" "$mf_config/tfm" "$mf_config"
    printf 'old binary\n' > "$mf_bin/tfm"
    chmod 0755 "$mf_bin/tfm"
    printf '[Desktop Entry]\nType=Application\nName=tfm\nExec=/old/tfm %%u\nTryExec=tfm\nIcon=tfm\nTerminal=true\nMimeType=inode/directory;\n' \
        > "$mf_data/applications/tfm.desktop"
    printf '<svg xmlns="http://www.w3.org/2000/svg" viewBox="3.9 5.9 18.35 14.95">\n  <!-- tfm logo: folder + >_ prompt -->\n</svg>\n' \
        > "$mf_data/icons/hicolor/scalable/apps/tfm.svg"
    cp "$mf_data/icons/hicolor/scalable/apps/tfm.svg" "$mf_data/icons/tfm.svg"
    printf '{"channel":"release","version":"1.0.0","ref":"","dest":"old","installedAt":"now"}\n' \
        > "$mf_data/tfm/install.json"
    printf 'keep-data\n' > "$mf_data/tfm/keep"
    printf 'yes\n' > "$mf_state/tfm/default-file-manager"
    printf 'org.gnome.Nautilus.desktop\n' > "$mf_state/tfm/default-file-manager.prev"
    printf 'session\n' > "$mf_state/tfm/session.json"
    printf 'config\n' > "$mf_config/tfm/config.toml"
    printf '[Default Applications]\ninode/directory=tfm.desktop\n' > "$mf_config/mimeapps.list"
    cat > "$mf_data/dbus-1/services/org.freedesktop.FileManager1.service" <<EOF
[D-BUS Service]
Name=org.freedesktop.FileManager1
Exec=/old/tfm --filemanager-service
EOF
    printf 'bak\n' > "$mf_bin/tfm.bak"
    printf 'ffmpeg\n' > "$mf_bin/tfm-ffmpeg"
    printf 'aot\n' > "$mf_bin/tfm-aot"
    printf 'unrelated\n' > "$mf_bin/unrelated"
    printf 'target\n' > "$mf_bin/other-target"
    ln -s "$mf_bin/other-target" "$mf_bin/other-link"
    ln -s "$mf_bin/tfm" "$mf_bin/terminal-file-manager"
    printf 'before\n# tfm PATH\nexport PATH="$HOME/oldbin:$PATH"\nafter\n' > "$HOME/.bashrc"
    printf '#!/bin/sh\nprintf "tfm.desktop\\n"\n' > "$CASE/xdg-mime"
    chmod 0755 "$CASE/xdg-mime"
}

test_legacy_cleanup_migrates_and_cleans_fixture() {
    make_legacy_fixture
    fake_log="$CASE/fake.log"
    capture env XDG_DATA_HOME="$CASE/xdg data" XDG_STATE_HOME="$CASE/xdg state" \
        XDG_CONFIG_HOME="$CASE/xdg config" TFM_FAKE_LOG="$fake_log" \
        PATH="$CASE:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin dir"
    assert_rc "legacy install" 0 "$CAP_RC"
    assert_eq "legacy install stderr" "" "$CAP_ERR"
    assert_contains "legacy desktop install invoked" "$(cat "$fake_log")" "desktop install"
    assert_file_absent "legacy old entry replaced or removed" "$CASE/xdg data/applications/tfm.desktop"
    assert_file_absent "legacy old icon replaced or removed" "$CASE/xdg data/icons/hicolor/scalable/apps/tfm.svg"
    assert_file_absent "legacy old bare icon replaced or removed" "$CASE/xdg data/icons/tfm.svg"
    assert_file_absent "legacy dangling link removed" "$CASE/bin dir/terminal-file-manager"
    assert_file_absent "legacy tfm.bak removed" "$CASE/bin dir/tfm.bak"
    assert_file_absent "legacy tfm-ffmpeg removed" "$CASE/bin dir/tfm-ffmpeg"
    assert_file_absent "legacy tfm-aot removed" "$CASE/bin dir/tfm-aot"
    assert_file_exists "legacy unrelated file kept" "$CASE/bin dir/unrelated"
    assert_file_exists "legacy unrelated symlink kept" "$CASE/bin dir/other-link"
    assert_file_absent "legacy install.json removed" "$CASE/xdg data/tfm/install.json"
    assert_file_exists "legacy data sibling kept" "$CASE/xdg data/tfm/keep"
    assert_file_exists "config kept" "$CASE/xdg config/tfm/config.toml"
    assert_file_exists "session kept" "$CASE/xdg state/tfm/session.json"
    assert_file_absent "old marker removed" "$CASE/xdg state/tfm/default-file-manager"
    assert_file_absent "old prev removed" "$CASE/xdg state/tfm/default-file-manager.prev"
    assert_file_exists "new record migrated" "$CASE/xdg state/tfm/default-manager.json"
    assert_contains "new record accepted" "$(cat "$CASE/xdg state/tfm/default-manager.json")" '"answer":"yes"'
    assert_contains "new record previous" "$(cat "$CASE/xdg state/tfm/default-manager.json")" '"previous":"org.gnome.Nautilus.desktop"'
    assert_contains "service rewritten managed" "$(cat "$CASE/xdg data/dbus-1/services/org.freedesktop.FileManager1.service")" "X-Tfm-Managed=true"
    assert_contains "service rewritten to new binary" "$(cat "$CASE/xdg data/dbus-1/services/org.freedesktop.FileManager1.service")" "$CASE/bin dir/tfm"
    assert_contains "mimeapps line kept" "$(cat "$CASE/xdg config/mimeapps.list")" "inode/directory=tfm.desktop"
    assert_not_contains "old PATH block removed" "$(cat "$HOME/.bashrc")" "# tfm PATH"
    assert_contains "other rc lines kept" "$(cat "$HOME/.bashrc")" "before"
    assert_contains "other rc after kept" "$(cat "$HOME/.bashrc")" "after"

    record_before="$(cat "$CASE/xdg state/tfm/default-manager.json")"
    service_before="$(cat "$CASE/xdg data/dbus-1/services/org.freedesktop.FileManager1.service")"
    capture env XDG_DATA_HOME="$CASE/xdg data" XDG_STATE_HOME="$CASE/xdg state" \
        XDG_CONFIG_HOME="$CASE/xdg config" TFM_FAKE_LOG="$fake_log" \
        PATH="$CASE:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin dir"
    assert_rc "legacy second install idempotent" 0 "$CAP_RC"
    assert_eq "legacy second install record same" "$record_before" "$(cat "$CASE/xdg state/tfm/default-manager.json")"
    assert_eq "legacy second install service same" "$service_before" \
        "$(cat "$CASE/xdg data/dbus-1/services/org.freedesktop.FileManager1.service")"
    assert_file_exists "legacy second install keeps data" "$CASE/xdg data/tfm/keep"
}

test_legacy_cleanup_no_desktop_clears_old_icon_and_entry() {
    make_legacy_fixture
    capture env XDG_DATA_HOME="$CASE/xdg data" XDG_STATE_HOME="$CASE/xdg state" \
        XDG_CONFIG_HOME="$CASE/xdg config" \
        PATH="$CASE:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin dir" --no-desktop
    assert_rc "legacy no-desktop install" 0 "$CAP_RC"
    assert_file_absent "no-desktop old entry removed" "$CASE/xdg data/applications/tfm.desktop"
    assert_file_absent "no-desktop old icon removed" "$CASE/xdg data/icons/hicolor/scalable/apps/tfm.svg"
    assert_file_absent "no-desktop old bare icon removed" "$CASE/xdg data/icons/tfm.svg"
    assert_file_absent "no-desktop old service removed" "$CASE/xdg data/dbus-1/services/org.freedesktop.FileManager1.service"
    assert_not_contains "no-desktop mimeapps line removed" "$(cat "$CASE/xdg config/mimeapps.list")" "inode/directory=tfm.desktop"
    assert_file_exists "no-desktop record still migrated" "$CASE/xdg state/tfm/default-manager.json"
}

test_legacy_cleanup_dry_run_plans_without_writing() {
    make_legacy_fixture
    capture env XDG_DATA_HOME="$CASE/xdg data" XDG_STATE_HOME="$CASE/xdg state" \
        XDG_CONFIG_HOME="$CASE/xdg config" \
        PATH="$CASE:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin dir" --dry-run
    assert_rc "legacy dry run" 0 "$CAP_RC"
    assert_contains "legacy dry run entry" "$CAP_OUT" "$CASE/xdg data/applications/tfm.desktop"
    assert_contains "legacy dry run bak" "$CAP_OUT" "$CASE/bin dir/tfm.bak"
    assert_contains "legacy dry run install.json" "$CAP_OUT" "$CASE/xdg data/tfm/install.json"
    assert_file_exists "dry run entry kept" "$CASE/xdg data/applications/tfm.desktop"
    assert_file_exists "dry run icon kept" "$CASE/xdg data/icons/tfm.svg"
    assert_file_exists "dry run marker kept" "$CASE/xdg state/tfm/default-file-manager"
    assert_file_exists "dry run bak kept" "$CASE/bin dir/tfm.bak"
    assert_file_absent "dry run record absent" "$CASE/xdg state/tfm/default-manager.json"
}

test_legacy_cleanup_failure_warns_without_failing() {
    if [ "$(id -u)" -eq 0 ]; then
        return 0
    fi
    make_legacy_fixture
    chmod 0555 "$CASE/xdg state/tfm"
    capture env XDG_DATA_HOME="$CASE/xdg data" XDG_STATE_HOME="$CASE/xdg state" \
        XDG_CONFIG_HOME="$CASE/xdg config" \
        PATH="$CASE:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin dir"
    chmod 0755 "$CASE/xdg state/tfm"
    assert_rc "legacy failure still installs" 0 "$CAP_RC"
    assert_contains "legacy failure warns" "$CAP_ERR" "tfm: warning:"
    assert_file_exists "legacy failure keeps binary" "$CASE/bin dir/tfm"
}

test_legacy_cleanup_keeps_managed_service_when_not_default() {
    managed_data="$CASE/managed data"
    mkdir -p "$managed_data/dbus-1/services" "$CASE/xdg state"
    cat > "$managed_data/dbus-1/services/org.freedesktop.FileManager1.service" <<'EOF'
[D-BUS Service]
Name=org.freedesktop.FileManager1
Exec="/old path/tfm" --filemanager-service
X-Tfm-Managed=true
EOF
    printf '#!/bin/sh\nprintf "elio.desktop\\n"\n' > "$CASE/xdg-mime"
    chmod 0755 "$CASE/xdg-mime"
    capture env XDG_DATA_HOME="$managed_data" XDG_STATE_HOME="$CASE/xdg state" \
        PATH="$CASE:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin dir"
    assert_rc "managed service install" 0 "$CAP_RC"
    assert_file_exists "managed service kept" "$managed_data/dbus-1/services/org.freedesktop.FileManager1.service"
    assert_contains "managed service refreshed" \
        "$(cat "$managed_data/dbus-1/services/org.freedesktop.FileManager1.service")" "$CASE/bin dir/tfm"
}

test_legacy_cleanup_removes_copy_of_old_binary() {
    make_legacy_fixture
    rm -f "$CASE/bin dir/terminal-file-manager"
    cp "$CASE/bin dir/tfm" "$CASE/bin dir/terminal-file-manager"
    capture env XDG_DATA_HOME="$CASE/xdg data" XDG_STATE_HOME="$CASE/xdg state" \
        XDG_CONFIG_HOME="$CASE/xdg config" \
        PATH="$CASE:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin dir"
    assert_rc "legacy copy install" 0 "$CAP_RC"
    assert_file_absent "legacy old binary copy removed" "$CASE/bin dir/terminal-file-manager"
}

test_legacy_cleanup_ignores_cache_only_tfm_default() {
    mkdir -p "$CASE/xdg data/applications" "$CASE/xdg state/tfm" "$CASE/xdg config"
    printf '[MIME Cache]\ninode/directory=tfm.desktop;\n' > "$CASE/xdg data/applications/mimeinfo.cache"
    printf '#!/bin/sh\nprintf "tfm.desktop\\n"\n' > "$CASE/xdg-mime"
    chmod 0755 "$CASE/xdg-mime"
    capture env XDG_DATA_HOME="$CASE/xdg data" XDG_STATE_HOME="$CASE/xdg state" \
        XDG_CONFIG_HOME="$CASE/xdg config" \
        XDG_CONFIG_DIRS="$CASE/xdg config" XDG_DATA_DIRS="$CASE/xdg data" \
        PATH="$CASE:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin dir"
    assert_rc "cache-only install" 0 "$CAP_RC"
    assert_file_absent "cache-only tfm does not create an accepted record" \
        "$CASE/xdg state/tfm/default-manager.json"
}

test_legacy_cleanup_accepts_explicit_mimeapps_tfm_default() {
    mkdir -p "$CASE/xdg data/applications" "$CASE/xdg state/tfm" "$CASE/xdg config"
    printf '[Default Applications]\ninode/directory=tfm.desktop\n' > "$CASE/xdg config/mimeapps.list"
    printf '#!/bin/sh\nprintf "elio.desktop\\n"\n' > "$CASE/xdg-mime"
    chmod 0755 "$CASE/xdg-mime"
    capture env XDG_DATA_HOME="$CASE/xdg data" XDG_STATE_HOME="$CASE/xdg state" \
        XDG_CONFIG_HOME="$CASE/xdg config" \
        XDG_CONFIG_DIRS="$CASE/xdg config" XDG_DATA_DIRS="$CASE/xdg data" \
        PATH="$CASE:$FAKEBIN:$REAL_PATH" \
        "$RUN_SHELL" "$SCRIPT" --version 2.0.0 --dir "$CASE/bin dir"
    assert_rc "explicit mimeapps install" 0 "$CAP_RC"
    assert_file_exists "explicit mimeapps creates a record" "$CASE/xdg state/tfm/default-manager.json"
    assert_contains "explicit mimeapps record is accepted" \
        "$(cat "$CASE/xdg state/tfm/default-manager.json")" '"answer":"yes"'
}

run_test() {
    test_name=$1
    new_case
    "$test_name"
    TEST_COUNT=$((TEST_COUNT + 1))
    printf 'ok %s\n' "$test_name"
}

test_main() {
    make_fake_platform_tools
    mkdir -p "$FIXTURE_ROOT/releases/download"
    make_release 2.0.0 2.0.0 0
    make_release 2.1.0 2.1.0 0
    make_release 2.2.0 2.2.0 120

    "$PYTHON" "$FIXTURE_SERVER" "$FIXTURE_ROOT" "$WORK/port" "$SERVER_LOG" &
    SERVER_PID=$!
    i=0
    while [ ! -s "$WORK/port" ] && [ "$i" -lt 100 ]; do
        sleep 0.05
        i=$((i + 1))
    done
    [ -s "$WORK/port" ] || fail "fixture server did not start"
    PORT=$(cat "$WORK/port")
    BASE_URL="http://127.0.0.1:$PORT/releases"
    make_script "$WORK/install.sh" "latest"
    SCRIPT="$WORK/install.sh"

    run_test test_platform_architectures
    run_test test_platform_failures
    run_test test_missing_tools
    run_test test_versions_and_tags
    run_test test_versioned_script_and_latest
    run_test test_options_help_and_errors
    run_test test_options_precedence_dirs_and_dry_run
    run_test test_sh_stdin_arguments
    run_test test_install_success_and_replace
    run_test test_install_destination_failures
    run_test test_install_spaces_and_metacharacters
    run_test test_download_missing_release_and_checksum
    run_test test_download_checksum_entry_errors
    run_test test_download_checksum_mismatch
    run_test test_verify_skipped_and_missing_sha256sum
    run_test test_gzip_and_smoke_failures
    run_test test_signal_cleanup
    run_test test_uninstall_default_and_keep_data
    run_test test_uninstall_absent_and_keep_data_usage
    run_test test_uninstall_xdg_and_overrides
    run_test test_uninstall_missing_paths_and_symlinks
    run_test test_uninstall_partial_failure
    run_test test_uninstall_directory_destination
    run_test test_uninstall_dry_run
    run_test test_uninstall_minimal_path_no_network
    run_test test_path_reporting_plain
    run_test test_path_reporting_tty_hints
    run_test test_rendering_plain_and_stderr
    run_test test_rendering_tty_wordmark_color_and_alignment
    run_test test_rendering_tty_ascii_symbols_and_stderr
    run_test test_rendering_tty_progress_and_cleanup
    run_test test_desktop_install_calls_and_skips
    run_test test_desktop_uninstall_binary_and_fallback
    run_test test_legacy_cleanup_migrates_and_cleans_fixture
    run_test test_legacy_cleanup_no_desktop_clears_old_icon_and_entry
    run_test test_legacy_cleanup_dry_run_plans_without_writing
    run_test test_legacy_cleanup_failure_warns_without_failing
    run_test test_legacy_cleanup_keeps_managed_service_when_not_default
    run_test test_legacy_cleanup_removes_copy_of_old_binary
    run_test test_legacy_cleanup_ignores_cache_only_tfm_default
    run_test test_legacy_cleanup_accepts_explicit_mimeapps_tfm_default
    printf 'ok %s tests\n' "$TEST_COUNT"
}

cleanup_tests() {
    cleanup_rc=$?
    trap - 0
    if [ -n "${SERVER_PID:-}" ]; then
        kill "$SERVER_PID" 2>/dev/null || true
        wait "$SERVER_PID" 2>/dev/null || true
        SERVER_PID=""
    fi
    if [ -n "${WORK:-}" ] && [ -d "$WORK" ]; then
        rm -rf "$WORK"
    fi
    exit "$cleanup_rc"
}

WORK=$(mktemp -d "${TMPDIR:-/tmp}/tfm-install-test.XXXXXX")
FAKEBIN="$WORK/fakebin"
FIXTURE_ROOT="$WORK/fixtures"
SERVER_LOG="$WORK/server.log"
trap cleanup_tests 0
test_main
