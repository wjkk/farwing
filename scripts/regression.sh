#!/usr/bin/env bash
# Farwing automated acceptance & major-release regression runner (L0 / L1 / L2 / L3).
# See docs/acceptance-test-plan.md for the full test case specification.
set -uo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="/opt/homebrew/opt/llvm/bin:/opt/homebrew/opt/lld/bin:${HOME}/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:${PATH}"

MODE="quick"
REMOTE_DIRECT=""
REMOTE_CODE=""
REMOTE_SECONDS=12
SERVER_URL=""
WITH_LOOPBACK=0
WITH_SERVER=""
SKIP_XWIN=0
SKIP_PACKAGE=0
REPORT_PATH=""

usage() {
    cat <<'EOF'
Usage: scripts/regression.sh [OPTIONS]

Run automated Farwing acceptance & regression tests (L0–L3) and generate a Markdown report.

Options:
  --mode <quick|full>       Test depth (default: quick)
                              quick: L0 invariants + L1 core crates + L2 CLI/probe/host/service
                              full : quick + release 0-warn + feature matrix + Windows xwin
                                     + farwing-server tests + .app/.dmg packaging & smoke
  --remote-direct <H:P>     Run L3 live cross-platform streaming smoke against HOST:PORT
  --remote-code <CODE>      Optional guest access code for --remote-direct
  --remote-seconds <N>      Duration in seconds for L3 live stream capture (default: 12)
  --server-url <URL>        Run optional L3 server probe check against Farwing Server URL
  --with-loopback           Enable L2.7 local macOS Host <-> Viewer loopback streaming test
  --with-server             Include farwing-server test suite even in quick mode
  --skip-server             Skip farwing-server test suite in full mode
  --skip-xwin               Skip Windows cargo-xwin cross-check in full mode
  --skip-package            Skip .app/.dmg packaging & verification in full mode
  --report <PATH>           Write Markdown report to PATH (default: target/regression/report-*.md)
  -h, --help                Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --mode)
            MODE="${2:?--mode requires quick or full}"
            shift 2
            ;;
        --remote-direct)
            REMOTE_DIRECT="${2:?--remote-direct requires HOST:PORT}"
            shift 2
            ;;
        --remote-code)
            REMOTE_CODE="${2:?--remote-code requires a value}"
            shift 2
            ;;
        --remote-seconds)
            REMOTE_SECONDS="${2:?--remote-seconds requires seconds}"
            shift 2
            ;;
        --server-url)
            SERVER_URL="${2:?--server-url requires a URL}"
            shift 2
            ;;
        --with-loopback)
            WITH_LOOPBACK=1
            shift
            ;;
        --with-server)
            WITH_SERVER="1"
            shift
            ;;
        --skip-server)
            WITH_SERVER="0"
            shift
            ;;
        --skip-xwin)
            SKIP_XWIN=1
            shift
            ;;
        --skip-package)
            SKIP_PACKAGE=1
            shift
            ;;
        --report)
            REPORT_PATH="${2:?--report requires a path}"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "error: unknown option '$1'" >&2
            usage >&2
            exit 2
            ;;
    esac
done

if [[ "${MODE}" != "quick" && "${MODE}" != "full" ]]; then
    echo "error: unsupported --mode '${MODE}' (expected quick or full)" >&2
    exit 2
fi

if [[ -z "${WITH_SERVER}" ]]; then
    if [[ "${MODE}" == "full" ]]; then
        WITH_SERVER="1"
    else
        WITH_SERVER="0"
    fi
fi

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "error: scripts/regression.sh targets macOS host regression" >&2
    exit 1
fi

VERSION="$(awk -F'"' '/^version[[:space:]]*=/ { print $2; exit }' "${ROOT_DIR}/Cargo.toml")"
GIT_SHA="$(git -C "${ROOT_DIR}" rev-parse --short HEAD 2>/dev/null || echo unknown)"
GIT_BRANCH="$(git -C "${ROOT_DIR}" rev-parse --abbrev-ref HEAD 2>/dev/null || echo unknown)"
TIMESTAMP="$(date +"%Y%m%d-%H%M%S")"
RUN_PID="$$"
PROF_BASE="reg-${RUN_PID}"
PROF_HOST="reg-h-${RUN_PID}"
PROF_CTRL="reg-c-${RUN_PID}"

if [[ -z "${REPORT_PATH}" ]]; then
    REPORT_PATH="${ROOT_DIR}/target/regression/report-v${VERSION}-${MODE}-${TIMESTAMP}.md"
fi
mkdir -p "$(dirname "${REPORT_PATH}")"

WORK_DIR="$(mktemp -d "${TMPDIR:-/tmp}/farwing-regression.${RUN_PID}.XXXXXX")"
BG_PIDS=()

cleanup() {
    local pid
    for pid in "${BG_PIDS[@]:-}"; do
        if [[ -n "${pid}" ]] && kill -0 "${pid}" 2>/dev/null; then
            kill -TERM "${pid}" 2>/dev/null || true
            sleep 0.3
            kill -KILL "${pid}" 2>/dev/null || true
        fi
    done

    # Clean up any isolated LaunchAgents and profile directories created by this run.
    local prof plist
    for prof in "${PROF_BASE}" "${PROF_HOST}" "${PROF_CTRL}"; do
        plist="${HOME}/Library/LaunchAgents/io.farwing.host.${prof}.plist"
        if [[ -f "${plist}" ]]; then
            launchctl bootout "gui/$(id -u)/io.farwing.host.${prof}" 2>/dev/null || true
            rm -f "${plist}"
        fi
        rm -rf "${HOME}/Library/Application Support/Farwing/profiles/${prof}"
    done
    rm -rf "${WORK_DIR}"
}
trap cleanup EXIT

PASS_COUNT=0
FAIL_COUNT=0
SKIP_COUNT=0
RESULTS_FILE="${WORK_DIR}/results.tsv"
FAILURES_FILE="${WORK_DIR}/failures.md"
: > "${RESULTS_FILE}"
: > "${FAILURES_FILE}"

record_result() {
    local id="$1"
    local name="$2"
    local status="$3"
    local secs="$4"
    local detail="$5"
    local log_file="${6:-}"

    printf '%s\t%s\t%s\t%s\t%s\n' "${id}" "${name}" "${status}" "${secs}" "${detail}" >> "${RESULTS_FILE}"
    case "${status}" in
        PASS)
            PASS_COUNT=$((PASS_COUNT + 1))
            printf '  [PASS] %-9s (%3ss) %s — %s\n' "${id}" "${secs}" "${name}" "${detail}"
            ;;
        FAIL)
            FAIL_COUNT=$((FAIL_COUNT + 1))
            printf '  [FAIL] %-9s (%3ss) %s — %s\n' "${id}" "${secs}" "${name}" "${detail}" >&2
            {
                echo "### ${id}: ${name}"
                echo ""
                echo "- **原因**: ${detail}"
                if [[ -n "${log_file}" && -f "${log_file}" ]]; then
                    echo ""
                    echo '```text'
                    tail -n 60 "${log_file}" | sed -E $'s/\x1b\\[[0-9;]*m//g'
                    echo '```'
                fi
                echo ""
            } >> "${FAILURES_FILE}"
            ;;
        SKIP)
            SKIP_COUNT=$((SKIP_COUNT + 1))
            printf '  [SKIP] %-9s (%3ss) %s — %s\n' "${id}" "${secs}" "${name}" "${detail}"
            ;;
    esac
}

now_secs() {
    date +%s
}

sum_cargo_passed() {
    local log_file="$1"
    python3 - "${log_file}" <<'PY'
import re, sys
text = open(sys.argv[1], 'r', errors='replace').read()
passed = sum(int(m.group(1)) for m in re.finditer(r'test result: ok\.\s+(\d+)\s+passed;\s+0\s+failed', text))
failed = sum(int(m.group(1)) for m in re.finditer(r'test result:.*?\d+\s+passed;\s+(\d+)\s+failed', text))
print(f"{passed} {failed}")
PY
}

pick_free_port() {
    python3 - <<'PY'
import socket
s = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
s.bind(('127.0.0.1', 0))
port = s.getsockname()[1]
s.close()
print(port)
PY
}

wait_tcp_port() {
    local host="$1"
    local port="$2"
    local retries="${3:-30}"
    local i
    for ((i = 0; i < retries; i++)); do
        if nc -z -G 1 "${host}" "${port}" >/dev/null 2>&1; then
            return 0
        fi
        sleep 0.25
    done
    return 1
}

echo "=================================================================="
echo "Farwing Automated Regression Suite"
echo "  Version : v${VERSION} (${GIT_BRANCH}@${GIT_SHA})"
echo "  Mode    : ${MODE} (server=${WITH_SERVER}, loopback=${WITH_LOOPBACK}, remote=${REMOTE_DIRECT:-none})"
echo "  Report  : ${REPORT_PATH}"
echo "=================================================================="
SUITE_START="$(now_secs)"

# ------------------------------------------------------------------
# L0: Static invariants, build gates, cross-compile & packaging
# ------------------------------------------------------------------
echo ""
echo "==> [L0] 构建、静态门禁与自定义补丁不变量"

# TC-L0-01: crates/client-core invariants
t0="$(now_secs)"
l0_01_log="${WORK_DIR}/tc-l0-01.log"
{
    ok=1
    grep -q '#!\[forbid(unsafe_code)\]' "${ROOT_DIR}/crates/client-core/src/lib.rs" || { echo "missing #![forbid(unsafe_code)] in crates/client-core/src/lib.rs"; ok=0; }
    grep -q 'VideoToolbox' "${ROOT_DIR}/crates/client-core/src/media/encoding/mod.rs" || { echo "missing Backend::VideoToolbox in crates/client-core/src/media/encoding/mod.rs"; ok=0; }
    grep -q 'VideoToolbox' "${ROOT_DIR}/crates/client-core/src/media/encoding/plan.rs" || { echo "missing VideoToolbox arm in crates/client-core/src/media/encoding/plan.rs"; ok=0; }
    grep -q 'SESSION_LOCKED' "${ROOT_DIR}/crates/client-core/src/protocol/host_event.rs" || { echo "missing SESSION_LOCKED in crates/client-core/src/protocol/host_event.rs"; ok=0; }
    grep -q 'SESSION_UNLOCKED' "${ROOT_DIR}/crates/client-core/src/protocol/host_event.rs" || { echo "missing SESSION_UNLOCKED in crates/client-core/src/protocol/host_event.rs"; ok=0; }
    grep -q 'MEDIA_FAILED' "${ROOT_DIR}/crates/client-core/src/session/signal/failure.rs" || { echo "missing MEDIA_FAILED surfacing in crates/client-core/src/session/signal/failure.rs"; ok=0; }
    [[ "${ok}" -eq 1 ]]
} >"${l0_01_log}" 2>&1
if [[ $? -eq 0 ]]; then
    record_result "TC-L0-01" "client-core 安全与自定义补丁不变量" "PASS" "$(( $(now_secs) - t0 ))" "forbid(unsafe_code) + VideoToolbox + SESSION_LOCKED/UNLOCKED + MEDIA_FAILED"
else
    record_result "TC-L0-01" "client-core 安全与自定义补丁不变量" "FAIL" "$(( $(now_secs) - t0 ))" "自定义补丁或安全属性缺失" "${l0_01_log}"
fi

# TC-L0-02: Windows GPU-less fallback + macOS unlock HID + ad-hoc signing safety
t0="$(now_secs)"
l0_02_log="${WORK_DIR}/tc-l0-02.log"
python3 - "${ROOT_DIR}" >"${l0_02_log}" 2>&1 <<'PY'
import pathlib, re, sys
root = pathlib.Path(sys.argv[1])
errors = []

win_cap = (root / "src/platform/windows/capture.rs").read_text()
if "D3D_DRIVER_TYPE_WARP" not in win_cap:
    errors.append("missing D3D_DRIVER_TYPE_WARP fallback in src/platform/windows/capture.rs")

unlock = (root / "src/platform/macos/unlock.rs").read_text()
if "0x0007_0000" not in unlock:
    errors.append("missing 0x0007_0000 HID usage page in src/platform/macos/unlock.rs")

pkg = (root / "packaging/macos/package.sh").read_text()
m = re.search(r'if \[\[ "\$\{SIGN_IDENTITY\}" == "-" \]\]; then(.*?)else', pkg, re.S)
if not m:
    errors.append("cannot locate ad-hoc codesign branch in packaging/macos/package.sh")
elif "--entitlements" in m.group(1):
    errors.append("ad-hoc codesign branch must NOT pass --entitlements (causes AMFI SIGKILL)")

if errors:
    print("\n".join(errors))
    sys.exit(1)
print("all platform safety invariants verified")
PY
if [[ $? -eq 0 ]]; then
    record_result "TC-L0-02" "跨端高危修复不变量（WARP/HID/AMFI）" "PASS" "$(( $(now_secs) - t0 ))" "WARP 回退 + 0x0007 HID + ad-hoc 无 entitlements"
else
    record_result "TC-L0-02" "跨端高危修复不变量（WARP/HID/AMFI）" "FAIL" "$(( $(now_secs) - t0 ))" "关键防回退不变量被破坏" "${l0_02_log}"
fi

# TC-L0-03: macOS release check & 0 warnings in src/platform/macos/
if [[ "${MODE}" == "full" ]]; then
    t0="$(now_secs)"
    l0_03_log="${WORK_DIR}/tc-l0-03.log"
    if (cd "${ROOT_DIR}" && cargo check --release --locked) >"${l0_03_log}" 2>&1; then
        macos_warns="$(grep -c 'src/platform/macos/' "${l0_03_log}" || true)"
        if [[ "${macos_warns}" -eq 0 ]]; then
            record_result "TC-L0-03" "macOS Release 构建与零警告门禁" "PASS" "$(( $(now_secs) - t0 ))" "0 errors, 0 warnings in src/platform/macos/"
        else
            record_result "TC-L0-03" "macOS Release 构建与零警告门禁" "FAIL" "$(( $(now_secs) - t0 ))" "检测到 ${macos_warns} 条 src/platform/macos/ 编译警告" "${l0_03_log}"
        fi
    else
        record_result "TC-L0-03" "macOS Release 构建与零警告门禁" "FAIL" "$(( $(now_secs) - t0 ))" "cargo check --release 失败" "${l0_03_log}"
    fi
else
    record_result "TC-L0-03" "macOS Release 构建与零警告门禁" "SKIP" "0" "仅 full 模式执行"
fi

# TC-L0-04: Feature matrix check
if [[ "${MODE}" == "full" ]]; then
    t0="$(now_secs)"
    l0_04_log="${WORK_DIR}/tc-l0-04.log"
    : > "${l0_04_log}"
    feat_ok=1
    for feat in host controller desktop; do
        echo "=== cargo check --locked --no-default-features --features ${feat} ===" >> "${l0_04_log}"
        if ! (cd "${ROOT_DIR}" && cargo check --locked --no-default-features --features "${feat}") >>"${l0_04_log}" 2>&1; then
            feat_ok=0
            break
        fi
    done
    if [[ "${feat_ok}" -eq 1 ]]; then
        record_result "TC-L0-04" "Cargo Feature 矩阵编译回归" "PASS" "$(( $(now_secs) - t0 ))" "host / controller / desktop 全部通过"
    else
        record_result "TC-L0-04" "Cargo Feature 矩阵编译回归" "FAIL" "$(( $(now_secs) - t0 ))" "feature=${feat} 编译失败" "${l0_04_log}"
    fi
else
    record_result "TC-L0-04" "Cargo Feature 矩阵编译回归" "SKIP" "0" "仅 full 模式执行"
fi

# TC-L0-05: Windows xwin cross-compile check
if [[ "${MODE}" == "full" && "${SKIP_XWIN}" -eq 0 ]]; then
    t0="$(now_secs)"
    l0_05_log="${WORK_DIR}/tc-l0-05.log"
    if command -v cargo-xwin >/dev/null 2>&1 || cargo xwin --version >/dev/null 2>&1; then
        if (cd "${ROOT_DIR}" && CL="/clang:-msse4.1" cargo xwin check --target x86_64-pc-windows-msvc --locked) >"${l0_05_log}" 2>&1; then
            record_result "TC-L0-05" "Windows x86_64 交叉编译零回归" "PASS" "$(( $(now_secs) - t0 ))" "cargo xwin check 通过"
        else
            record_result "TC-L0-05" "Windows x86_64 交叉编译零回归" "FAIL" "$(( $(now_secs) - t0 ))" "Windows 交叉检查失败" "${l0_05_log}"
        fi
    else
        record_result "TC-L0-05" "Windows x86_64 交叉编译零回归" "FAIL" "$(( $(now_secs) - t0 ))" "未找到 cargo-xwin（可传 --skip-xwin 跳过）" "${l0_05_log}"
    fi
else
    record_result "TC-L0-05" "Windows x86_64 交叉编译零回归" "SKIP" "0" "quick 模式或已传 --skip-xwin"
fi

# ------------------------------------------------------------------
# L1: Full workspace & crate unit/integration tests
# ------------------------------------------------------------------
echo ""
echo "==> [L1] 全仓库单元与集成测试回归"

run_cargo_test_case() {
    local id="$1"
    local name="$2"
    local min_passed="$3"
    shift 3
    local t0 log_file counts passed failed
    t0="$(now_secs)"
    log_file="${WORK_DIR}/${id}.log"
    if (cd "${ROOT_DIR}" && "$@") >"${log_file}" 2>&1; then
        counts="$(sum_cargo_passed "${log_file}")"
        passed="${counts%% *}"
        failed="${counts##* }"
        if [[ "${failed}" -eq 0 && "${passed}" -ge "${min_passed}" ]]; then
            record_result "${id}" "${name}" "PASS" "$(( $(now_secs) - t0 ))" "${passed} passed, 0 failed (阈值 >=${min_passed})"
        else
            record_result "${id}" "${name}" "FAIL" "$(( $(now_secs) - t0 ))" "passed=${passed} (期望 >=${min_passed}), failed=${failed}" "${log_file}"
        fi
    else
        record_result "${id}" "${name}" "FAIL" "$(( $(now_secs) - t0 ))" "cargo test 返回非 0 退出码" "${log_file}"
    fi
}

run_cargo_test_case "TC-L1-01" "Root farwing 单元测试" 140 \
    cargo test --lib --locked -- --test-threads=8

run_cargo_test_case "TC-L1-02" "farwing-protocol 协议单元测试" 17 \
    cargo test -p farwing-protocol --locked

run_cargo_test_case "TC-L1-03" "farwing-client-core 全特性单元测试" 175 \
    cargo test --manifest-path crates/client-core/Cargo.toml -p farwing-client-core --all-features --lib --locked --target-dir target

run_cargo_test_case "TC-L1-04" "farwing-net 传输与 NAT 单元测试" 90 \
    cargo test --manifest-path crates/net/Cargo.toml --target-dir target --locked

run_cargo_test_case "TC-L1-05" "farwing-rtc-wire 线协议单元测试" 1 \
    cargo test -p farwing-rtc-wire --locked

if [[ "${WITH_SERVER}" == "1" ]]; then
    run_cargo_test_case "TC-L1-06" "farwing-server 单元与集成测试" 180 \
        cargo test --manifest-path server/Cargo.toml --target-dir target --locked -- --test-threads=4
else
    record_result "TC-L1-06" "farwing-server 单元与集成测试" "SKIP" "0" "quick 模式跳过（可用 --with-server 启用）"
fi

# ------------------------------------------------------------------
# L0.6/0.7 Packaging (if full mode) & binary selection for L2/L3
# ------------------------------------------------------------------
BIN_PATH=""
if [[ "${MODE}" == "full" && "${SKIP_PACKAGE}" -eq 0 ]]; then
    echo ""
    echo "==> [L0-Pkg] macOS .app / .dmg 打包、签名与版本一致性验收"
    t0="$(now_secs)"
    l0_06_log="${WORK_DIR}/tc-l0-06.log"
    if (cd "${ROOT_DIR}" && ./packaging/macos/package.sh --profile release) >"${l0_06_log}" 2>&1; then
        RAW_ARCH="$(uname -m)"
        case "${RAW_ARCH}" in
            arm64) ARCH="aarch64" ;;
            *) ARCH="${RAW_ARCH}" ;;
        esac
        APP_OUT="${ROOT_DIR}/target/dist/Farwing.app"
        DMG_OUT="${ROOT_DIR}/target/dist/Farwing-v${VERSION}-macos-${ARCH}.dmg"
        SHA_OUT="${DMG_OUT}.sha256"
        if [[ -d "${APP_OUT}" && -f "${DMG_OUT}" && -f "${SHA_OUT}" ]] \
            && (cd "${ROOT_DIR}/target/dist" && shasum -a 256 -c "$(basename "${SHA_OUT}")") >>"${l0_06_log}" 2>&1; then
            BIN_PATH="${APP_OUT}/Contents/MacOS/Farwing"
            record_result "TC-L0-06" "macOS .app/.dmg 打包与签名校验" "PASS" "$(( $(now_secs) - t0 ))" "codesign + hdiutil + sha256 全部通过"
        else
            record_result "TC-L0-06" "macOS .app/.dmg 打包与签名校验" "FAIL" "$(( $(now_secs) - t0 ))" "产物缺失或 SHA-256 校验失败" "${l0_06_log}"
        fi
    else
        record_result "TC-L0-06" "macOS .app/.dmg 打包与签名校验" "FAIL" "$(( $(now_secs) - t0 ))" "packaging/macos/package.sh 执行失败" "${l0_06_log}"
    fi

    # TC-L0-07: Version parity across Cargo.toml, Info.plist, and binary
    t0="$(now_secs)"
    l0_07_log="${WORK_DIR}/tc-l0-07.log"
    APP_OUT="${ROOT_DIR}/target/dist/Farwing.app"
    if [[ -x "${APP_OUT}/Contents/MacOS/Farwing" ]]; then
        plist_short="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "${APP_OUT}/Contents/Info.plist" 2>/dev/null || true)"
        plist_ver="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "${APP_OUT}/Contents/Info.plist" 2>/dev/null || true)"
        bin_ver="$("${APP_OUT}/Contents/MacOS/Farwing" --version 2>/dev/null || true)"
        printf 'Cargo.toml=%s\nCFBundleShortVersionString=%s\nCFBundleVersion=%s\nbin=%s\n' \
            "${VERSION}" "${plist_short}" "${plist_ver}" "${bin_ver}" > "${l0_07_log}"
        if [[ "${plist_short}" == "${VERSION}" && "${plist_ver}" == "${VERSION}" && "${bin_ver}" == *"${VERSION}"* ]]; then
            record_result "TC-L0-07" "全链路版本号一致性核对" "PASS" "$(( $(now_secs) - t0 ))" "Cargo.toml == Info.plist == Farwing --version (${VERSION})"
        else
            record_result "TC-L0-07" "全链路版本号一致性核对" "FAIL" "$(( $(now_secs) - t0 ))" "版本号不一致" "${l0_07_log}"
        fi
    else
        record_result "TC-L0-07" "全链路版本号一致性核对" "FAIL" "$(( $(now_secs) - t0 ))" "Farwing.app 二进制不存在"
    fi
else
    record_result "TC-L0-06" "macOS .app/.dmg 打包与签名校验" "SKIP" "0" "quick 模式或已传 --skip-package"
    record_result "TC-L0-07" "全链路版本号一致性核对" "SKIP" "0" "quick 模式或已传 --skip-package"
fi

if [[ -z "${BIN_PATH}" || ! -x "${BIN_PATH}" ]]; then
    echo ""
    echo "==> [Prep] 构建 Farwing 测试二进制（profile=debug）"
    prep_log="${WORK_DIR}/build-bin.log"
    if (cd "${ROOT_DIR}" && cargo build --locked --bin Farwing) >"${prep_log}" 2>&1; then
        BIN_PATH="${ROOT_DIR}/target/debug/Farwing"
    else
        record_result "TC-L2-00" "构建 Farwing 二进制" "FAIL" "0" "cargo build --bin Farwing 失败" "${prep_log}"
    fi
fi

# ------------------------------------------------------------------
# L2: Native macOS CLI, hardware pipeline & LaunchAgent lifecycle
# ------------------------------------------------------------------
echo ""
echo "==> [L2] 本机真机 CLI、硬件管线与服务生命周期验收"

PROBE_SCREEN_RECORDING="false"

if [[ -n "${BIN_PATH}" && -x "${BIN_PATH}" ]]; then
    # TC-L2-01: --version
    t0="$(now_secs)"
    l2_01_log="${WORK_DIR}/tc-l2-01.log"
    if "${BIN_PATH}" --version >"${l2_01_log}" 2>&1 && grep -q "${VERSION}" "${l2_01_log}"; then
        record_result "TC-L2-01" "二进制 --version 输出校验" "PASS" "$(( $(now_secs) - t0 ))" "$(tr -d '\n' < "${l2_01_log}")"
    else
        record_result "TC-L2-01" "二进制 --version 输出校验" "FAIL" "$(( $(now_secs) - t0 ))" "版本号不匹配 ${VERSION}" "${l2_01_log}"
    fi

    # TC-L2-02: probe strict hardware assertions
    t0="$(now_secs)"
    l2_02_log="${WORK_DIR}/tc-l2-02.log"
    if "${BIN_PATH}" --profile "${PROF_BASE}" probe >"${l2_02_log}" 2>&1; then
        if grep -q 'screen_recording=true' "${l2_02_log}"; then
            PROBE_SCREEN_RECORDING="true"
        fi
        probe_err="$(python3 - "${l2_02_log}" <<'PY'
import re, sys
text = open(sys.argv[1], 'r', errors='replace').read()
checks = [
    ("display entry", r'display\s*:\s*\[\d+\]'),
    ("neteq_ok", r'neteq_ok\s*:\s*output_samples=\d+'),
    ("vt_h264 hw+dec_720p", r'vt_h264\s*:.*hw=true.*keyframe=true.*parsed=true.*dec_720p=true'),
    ("vt_h265 hw+dec_720p", r'vt_h265\s*:.*hw=true.*keyframe=true.*parsed=true.*dec_720p=true'),
]
missing = [name for name, pat in checks if not re.search(pat, text)]
if missing:
    print("missing: " + ", ".join(missing))
    sys.exit(1)
PY
        )"
        if [[ $? -eq 0 ]]; then
            record_result "TC-L2-02" "硬件与多媒体管线自检 (probe)" "PASS" "$(( $(now_secs) - t0 ))" "NetEq + VideoToolbox H.264/H.265 硬编硬解 720p 回环通过"
        else
            record_result "TC-L2-02" "硬件与多媒体管线自检 (probe)" "FAIL" "$(( $(now_secs) - t0 ))" "${probe_err}" "${l2_02_log}"
        fi
    else
        record_result "TC-L2-02" "硬件与多媒体管线自检 (probe)" "FAIL" "$(( $(now_secs) - t0 ))" "Farwing probe 返回非 0" "${l2_02_log}"
    fi

    # TC-L2-03: Isolated identity determinism & 0700/0600 vault permission audit
    t0="$(now_secs)"
    l2_03_log="${WORK_DIR}/tc-l2-03.log"
    id1="$("${BIN_PATH}" --profile "${PROF_CTRL}" id 2>"${l2_03_log}")"
    rc1=$?
    id2="$("${BIN_PATH}" --profile "${PROF_CTRL}" id 2>>"${l2_03_log}")"
    rc2=$?
    CTRL_ID="$(printf '%s\n' "${id1}" | awk -F'：' '/设备 ID/ {print $2; exit}' | tr -d '[:space:]')"
    CTRL_KEY="$(printf '%s\n' "${id1}" | awk -F'：' '/设备公钥/ {print $2; exit}' | tr -d '[:space:]')"
    vault_dir="${HOME}/Library/Application Support/Farwing/profiles/${PROF_CTRL}/vault"
    printf 'id1:\n%s\nid2:\n%s\nvault_dir=%s\n' "${id1}" "${id2}" "${vault_dir}" >> "${l2_03_log}"
    perm_check="$(python3 - "${vault_dir}" <<'PY'
import os, pathlib, stat, sys
vdir = pathlib.Path(sys.argv[1])
if not vdir.is_dir():
    print(f"vault dir missing: {vdir}")
    sys.exit(1)
dmode = stat.S_IMODE(os.stat(vdir).st_mode)
if dmode != 0o700:
    print(f"vault dir mode={oct(dmode)}, expected 0o700")
    sys.exit(1)
bins = list(vdir.glob("*.bin"))
if not bins:
    print("no .bin secret file created in vault")
    sys.exit(1)
for f in bins:
    fmode = stat.S_IMODE(os.stat(f).st_mode)
    if fmode != 0o600:
        print(f"vault file {f.name} mode={oct(fmode)}, expected 0o600")
        sys.exit(1)
print(f"vault dir=0700, {len(bins)} file(s)=0600")
PY
    )"
    perm_rc=$?
    if [[ "${rc1}" -eq 0 && "${rc2}" -eq 0 && "${id1}" == "${id2}" && -n "${CTRL_ID}" && -n "${CTRL_KEY}" && "${perm_rc}" -eq 0 ]]; then
        record_result "TC-L2-03" "隔离身份幂等性与 0700/0600 保险库" "PASS" "$(( $(now_secs) - t0 ))" "id=${CTRL_ID}, ${perm_check}"
    else
        record_result "TC-L2-03" "隔离身份幂等性与 0700/0600 保险库" "FAIL" "$(( $(now_secs) - t0 ))" "rc=${rc1}/${rc2}, ${perm_check}" "${l2_03_log}"
    fi

    # TC-L2-04: Trusted device CRUD + negative key mismatch rejection
    t0="$(now_secs)"
    l2_04_log="${WORK_DIR}/tc-l2-04.log"
    : > "${l2_04_log}"
    if [[ -n "${CTRL_ID}" && -n "${CTRL_KEY}" ]]; then
        neg_rc=0
        "${BIN_PATH}" --profile "${PROF_HOST}" trusted add "wrongdeviceid000" --key "${CTRL_KEY}" --name "bad" >>"${l2_04_log}" 2>&1 || neg_rc=$?
        add_rc=0
        "${BIN_PATH}" --profile "${PROF_HOST}" trusted add "${CTRL_ID}" --key "${CTRL_KEY}" --name "reg-ctrl" --grant view,control >>"${l2_04_log}" 2>&1 || add_rc=$?
        list1="$("${BIN_PATH}" --profile "${PROF_HOST}" trusted list 2>>"${l2_04_log}")"
        rm_rc=0
        "${BIN_PATH}" --profile "${PROF_HOST}" trusted remove "${CTRL_ID}" >>"${l2_04_log}" 2>&1 || rm_rc=$?
        list2="$("${BIN_PATH}" --profile "${PROF_HOST}" trusted list 2>>"${l2_04_log}")"
        printf 'list1:\n%s\nlist2:\n%s\n' "${list1}" "${list2}" >> "${l2_04_log}"
        if [[ "${neg_rc}" -ne 0 && "${add_rc}" -eq 0 && "${rm_rc}" -eq 0 ]] \
            && printf '%s' "${list1}" | grep -q "${CTRL_ID}" \
            && printf '%s' "${list1}" | grep -q "view,control" \
            && ! printf '%s' "${list2}" | grep -q "${CTRL_ID}"; then
            record_result "TC-L2-04" "直连信任列表 CRUD 与负向安全校验" "PASS" "$(( $(now_secs) - t0 ))" "错误公钥已拒绝 + add/list/remove 全闭环"
        else
            record_result "TC-L2-04" "直连信任列表 CRUD 与负向安全校验" "FAIL" "$(( $(now_secs) - t0 ))" "neg_rc=${neg_rc} add_rc=${add_rc} rm_rc=${rm_rc}" "${l2_04_log}"
        fi
    else
        record_result "TC-L2-04" "直连信任列表 CRUD 与负向安全校验" "FAIL" "$(( $(now_secs) - t0 ))" "依赖 TC-L2-03 生成的 CTRL_ID/CTRL_KEY 失败"
    fi

    # TC-L2-05: macOS Host serverless startup, TCP listen & graceful timer exit
    t0="$(now_secs)"
    l2_05_log="${WORK_DIR}/tc-l2-05.log"
    host_port="$(pick_free_port)"
    "${BIN_PATH}" --profile "${PROF_HOST}" host --serverless --allow --port "${host_port}" --seconds 5 >"${l2_05_log}" 2>&1 &
    host_pid=$!
    BG_PIDS+=("${host_pid}")
    port_ok=0
    if wait_tcp_port 127.0.0.1 "${host_port}" 30; then
        port_ok=1
    fi
    wait "${host_pid}"
    host_rc=$?
    if [[ "${port_ok}" -eq 1 && "${host_rc}" -eq 0 ]] \
        && grep -q 'VideoToolbox' "${l2_05_log}" \
        && ! grep -q 'panicked at' "${l2_05_log}"; then
        record_result "TC-L2-05" "macOS Host 无服务器监听与优雅退出" "PASS" "$(( $(now_secs) - t0 ))" "127.0.0.1:${host_port} 监听正常 + VideoToolbox 就绪 + exit 0"
    else
        record_result "TC-L2-05" "macOS Host 无服务器监听与优雅退出" "FAIL" "$(( $(now_secs) - t0 ))" "port_ok=${port_ok} exit=${host_rc}" "${l2_05_log}"
    fi

    # TC-L2-06: launchd LaunchAgent install (--no-start), plutil lint, status & uninstall
    t0="$(now_secs)"
    l2_06_log="${WORK_DIR}/tc-l2-06.log"
    : > "${l2_06_log}"
    plist_path="${HOME}/Library/LaunchAgents/io.farwing.host.${PROF_BASE}.plist"
    inst_rc=0
    "${BIN_PATH}" --profile "${PROF_BASE}" service install --serverless --no-start >>"${l2_06_log}" 2>&1 || inst_rc=$?
    lint_rc=0
    /usr/bin/plutil -lint "${plist_path}" >>"${l2_06_log}" 2>&1 || lint_rc=$?
    st1="$("${BIN_PATH}" --profile "${PROF_BASE}" service status 2>>"${l2_06_log}")"
    uninst_rc=0
    "${BIN_PATH}" --profile "${PROF_BASE}" service uninstall >>"${l2_06_log}" 2>&1 || uninst_rc=$?
    st2="$("${BIN_PATH}" --profile "${PROF_BASE}" service status 2>>"${l2_06_log}")"
    printf 'st1:\n%s\nst2:\n%s\n' "${st1}" "${st2}" >> "${l2_06_log}"
    if [[ "${inst_rc}" -eq 0 && "${lint_rc}" -eq 0 && "${uninst_rc}" -eq 0 && ! -f "${plist_path}" ]] \
        && printf '%s' "${st1}" | grep -q 'installed : true' \
        && printf '%s' "${st2}" | grep -q 'installed : false'; then
        record_result "TC-L2-06" "launchd LaunchAgent 生命周期" "PASS" "$(( $(now_secs) - t0 ))" "install + plutil -lint + status + uninstall 无残留"
    else
        record_result "TC-L2-06" "launchd LaunchAgent 生命周期" "FAIL" "$(( $(now_secs) - t0 ))" "inst=${inst_rc} lint=${lint_rc} uninst=${uninst_rc}" "${l2_06_log}"
    fi

    # TC-L2-07: Optional local loopback streaming test
    if [[ "${WITH_LOOPBACK}" -eq 1 ]]; then
        t0="$(now_secs)"
        if [[ "${PROBE_SCREEN_RECORDING}" != "true" ]]; then
            record_result "TC-L2-07" "本机 macOS 回环 P2P 串流冒烟" "SKIP" "0" "当前终端 TCC screen_recording=false"
        else
            l2_07_host_log="${WORK_DIR}/tc-l2-07-host.log"
            l2_07_ctrl_log="${WORK_DIR}/tc-l2-07-ctrl.log"
            lb_port="$(pick_free_port)"
            "${BIN_PATH}" --profile "${PROF_HOST}" trusted add "${CTRL_ID}" --key "${CTRL_KEY}" --name "reg-loopback" --grant view,control >/dev/null 2>&1
            "${BIN_PATH}" --profile "${PROF_HOST}" host --serverless --allow --port "${lb_port}" --seconds 18 >"${l2_07_host_log}" 2>&1 &
            lb_host_pid=$!
            BG_PIDS+=("${lb_host_pid}")
            if wait_tcp_port 127.0.0.1 "${lb_port}" 30; then
                RUST_LOG="info,farwing::transport::rtc::statistics=debug" \
                    "${BIN_PATH}" --profile "${PROF_CTRL}" connect --direct "127.0.0.1:${lb_port}" >"${l2_07_ctrl_log}" 2>&1 &
                lb_ctrl_pid=$!
                BG_PIDS+=("${lb_ctrl_pid}")
                sleep 10
                kill -TERM "${lb_ctrl_pid}" 2>/dev/null || true
                wait "${lb_ctrl_pid}" 2>/dev/null || true
                kill -TERM "${lb_host_pid}" 2>/dev/null || true
                wait "${lb_host_pid}" 2>/dev/null || true

                lb_eval="$(python3 - "${l2_07_ctrl_log}" "${l2_07_host_log}" <<'PY'
import re, sys
ansi = re.compile(r'\x1b\[[0-9;]*m')
ctrl = ansi.sub('', open(sys.argv[1], 'r', errors='replace').read())
host = ansi.sub('', open(sys.argv[2], 'r', errors='replace').read())
if "panicked at" in ctrl or "panicked at" in host:
    print("panic detected in loopback logs")
    sys.exit(1)
snaps = [line for line in ctrl.splitlines() if "media pipeline snapshot" in line]
if not snaps:
    print("no media pipeline snapshot observed")
    sys.exit(1)
last = snaps[-1]
def grab(key):
    m = re.search(rf'{key}=([0-9.]+)', last)
    return float(m.group(1)) if m else 0.0
af = int(grab("actual_frames"))
rfps = grab("receive_fps")
dfps = grab("decode_fps")
renfps = grab("render_fps")
if af <= 0 or rfps <= 0 or dfps <= 0 or renfps <= 0:
    print(f"weak/zero stream: actual_frames={af} recv={rfps} dec={dfps} render={renfps}")
    sys.exit(1)
print(f"frames={af} recv={rfps} dec={dfps} render={renfps} fps")
PY
                )"
                if [[ $? -eq 0 ]]; then
                    record_result "TC-L2-07" "本机 macOS 回环 P2P 串流冒烟" "PASS" "$(( $(now_secs) - t0 ))" "${lb_eval}"
                else
                    record_result "TC-L2-07" "本机 macOS 回环 P2P 串流冒烟" "FAIL" "$(( $(now_secs) - t0 ))" "${lb_eval}" "${l2_07_ctrl_log}"
                fi
            else
                kill -TERM "${lb_host_pid}" 2>/dev/null || true
                record_result "TC-L2-07" "本机 macOS 回环 P2P 串流冒烟" "FAIL" "$(( $(now_secs) - t0 ))" "回环 Host 端口 ${lb_port} 未就绪" "${l2_07_host_log}"
            fi
        fi
    else
        record_result "TC-L2-07" "本机 macOS 回环 P2P 串流冒烟" "SKIP" "0" "未启用（可传 --with-loopback）"
    fi

    # TC-L2-08: Packaged .app Finder -psn_ tolerance
    if [[ "${MODE}" == "full" && "${SKIP_PACKAGE}" -eq 0 && -x "${ROOT_DIR}/target/dist/Farwing.app/Contents/MacOS/Farwing" ]]; then
        t0="$(now_secs)"
        l2_08_log="${WORK_DIR}/tc-l2-08.log"
        if "${ROOT_DIR}/target/dist/Farwing.app/Contents/MacOS/Farwing" -psn_0_123456 --version >"${l2_08_log}" 2>&1 \
            && grep -q "${VERSION}" "${l2_08_log}"; then
            record_result "TC-L2-08" ".app Finder -psn_ 参数容错" "PASS" "$(( $(now_secs) - t0 ))" "过滤 -psn_ 并正常返回 ${VERSION}"
        else
            record_result "TC-L2-08" ".app Finder -psn_ 参数容错" "FAIL" "$(( $(now_secs) - t0 ))" "-psn_ 参数解析异常" "${l2_08_log}"
        fi
    else
        record_result "TC-L2-08" ".app Finder -psn_ 参数容错" "SKIP" "0" "未执行 .app 打包"
    fi
fi

# ------------------------------------------------------------------
# L3: Parameterized live cross-platform streaming regression
# ------------------------------------------------------------------
echo ""
echo "==> [L3] 跨平台实机联调自动回归"

if [[ -n "${REMOTE_DIRECT}" && -n "${BIN_PATH}" && -x "${BIN_PATH}" ]]; then
    t0="$(now_secs)"
    l3_01_log="${WORK_DIR}/tc-l3-01.log"
    r_host="${REMOTE_DIRECT%:*}"
    r_port="${REMOTE_DIRECT##*:}"
    if [[ "${r_host}" == "${r_port}" ]]; then
        r_port="28890"
    fi
    if ! nc -z -G 3 "${r_host}" "${r_port}" >/dev/null 2>&1; then
        record_result "TC-L3-01" "直连远端实流回归 (${REMOTE_DIRECT})" "FAIL" "$(( $(now_secs) - t0 ))" "TCP ${r_host}:${r_port} 不可达"
    else
        cmd=("${BIN_PATH}" connect --direct "${REMOTE_DIRECT}")
        if [[ -n "${REMOTE_CODE}" ]]; then
            cmd+=(--code "${REMOTE_CODE}")
        fi
        RUST_LOG="info,farwing::transport::rtc::statistics=debug" "${cmd[@]}" >"${l3_01_log}" 2>&1 &
        viewer_pid=$!
        BG_PIDS+=("${viewer_pid}")
        sleep "${REMOTE_SECONDS}"
        if kill -0 "${viewer_pid}" 2>/dev/null; then
            kill -TERM "${viewer_pid}" 2>/dev/null || true
            wait "${viewer_pid}" 2>/dev/null || true
        else
            wait "${viewer_pid}" 2>/dev/null || true
        fi

        l3_eval="$(python3 - "${l3_01_log}" <<'PY'
import re, sys
ansi = re.compile(r'\x1b\[[0-9;]*m')
text = ansi.sub('', open(sys.argv[1], 'r', errors='replace').read())
for bad in ("panicked at", "0x887A0004", "VideoToolbox decode error"):
    if bad in text:
        print(f"fatal pattern found: {bad}")
        sys.exit(1)
snaps = [line for line in text.splitlines() if "media pipeline snapshot" in line]
if not snaps:
    print("no 'media pipeline snapshot' logged during live session")
    sys.exit(1)
last = snaps[-1]
def grab(key):
    m = re.search(rf'{key}=([0-9.]+)', last)
    return float(m.group(1)) if m else -1.0
af = int(grab("actual_frames"))
rfps = grab("receive_fps")
dfps = grab("decode_fps")
renfps = grab("render_fps")
loss = grab("loss_percent")
dec_ms = grab("decode_pipeline_ms")
if af <= 0 or rfps <= 0 or dfps <= 0 or renfps <= 0:
    print(f"invalid stream metrics: actual_frames={af} recv={rfps} dec={dfps} render={renfps}")
    sys.exit(1)
if loss >= 5.0:
    print(f"excessive packet loss: {loss:.2f}%")
    sys.exit(1)
print(f"frames={af}, recv={rfps}/dec={dfps}/render={renfps} fps, dec={dec_ms}ms, loss={loss:.2f}%")
PY
        )"
        if [[ $? -eq 0 ]]; then
            record_result "TC-L3-01" "直连远端实流回归 (${REMOTE_DIRECT})" "PASS" "$(( $(now_secs) - t0 ))" "${l3_eval}"
        else
            record_result "TC-L3-01" "直连远端实流回归 (${REMOTE_DIRECT})" "FAIL" "$(( $(now_secs) - t0 ))" "${l3_eval}" "${l3_01_log}"
        fi
    fi
else
    record_result "TC-L3-01" "直连远端实流回归" "SKIP" "0" "未指定 --remote-direct <HOST:PORT>"
fi

if [[ -n "${SERVER_URL}" && -n "${BIN_PATH}" && -x "${BIN_PATH}" ]]; then
    t0="$(now_secs)"
    l3_03_log="${WORK_DIR}/tc-l3-03.log"
    if "${BIN_PATH}" --profile "${PROF_BASE}" server probe "${SERVER_URL}" >"${l3_03_log}" 2>&1 \
        && grep -q 'SHA-256' "${l3_03_log}" \
        && grep -q '协议' "${l3_03_log}"; then
        record_result "TC-L3-03" "Farwing Server 兼容性探测" "PASS" "$(( $(now_secs) - t0 ))" "$(grep '服务器：' "${l3_03_log}" | head -n 1)"
    else
        record_result "TC-L3-03" "Farwing Server 兼容性探测" "FAIL" "$(( $(now_secs) - t0 ))" "server probe 失败" "${l3_03_log}"
    fi
else
    record_result "TC-L3-03" "Farwing Server 兼容性探测" "SKIP" "0" "未指定 --server-url <URL>"
fi

# ------------------------------------------------------------------
# Write Markdown Regression Report
# ------------------------------------------------------------------
TOTAL_SECS="$(( $(now_secs) - SUITE_START ))"
OVERALL="PASS"
if [[ "${FAIL_COUNT}" -gt 0 ]]; then
    OVERALL="FAIL"
fi

{
    echo "# Farwing 自动回归测试报告"
    echo ""
    echo "- **结论**: **${OVERALL}**（通过 \`${PASS_COUNT}\` / 失败 \`${FAIL_COUNT}\` / 跳过 \`${SKIP_COUNT}\`，总耗时 \`${TOTAL_SECS}s\`）"
    echo "- **版本**: \`v${VERSION}\`（分支 \`${GIT_BRANCH}\`，提交 \`${GIT_SHA}\`）"
    echo "- **模式**: \`${MODE}\`（\`server=${WITH_SERVER}\`, \`loopback=${WITH_LOOPBACK}\`, \`remote=${REMOTE_DIRECT:-none}\`）"
    echo "- **时间**: $(date '+%Y-%m-%d %H:%M:%S %Z')"
    echo "- **主机**: $(sw_vers -productName) $(sw_vers -productVersion) ($(uname -m))"
    echo ""
    echo "## 用例执行明细"
    echo ""
    echo "| 编号 | 用例名称 | 结果 | 耗时 | 摘要 |"
    echo "| --- | --- | --- | ---: | --- |"
    while IFS=$'\t' read -r id name status secs detail; do
        printf '| %s | %s | **%s** | %ss | %s |\n' "${id}" "${name}" "${status}" "${secs}" "${detail}"
    done < "${RESULTS_FILE}"

    if [[ "${FAIL_COUNT}" -gt 0 ]]; then
        echo ""
        echo "## 失败详情"
        echo ""
        cat "${FAILURES_FILE}"
    fi

    echo ""
    echo "## 下一步（发布前人工验收）"
    echo ""
    echo "请按 [docs/acceptance-test-plan.md](../../docs/acceptance-test-plan.md) 第 6 节逐项核验 L4 P0 人工交互与硬件专项用例。"
} > "${REPORT_PATH}"

echo ""
echo "=================================================================="
echo "SUMMARY: ${OVERALL} — PASS=${PASS_COUNT} FAIL=${FAIL_COUNT} SKIP=${SKIP_COUNT} (${TOTAL_SECS}s)"
echo "REPORT : ${REPORT_PATH}"
echo "=================================================================="

if [[ "${FAIL_COUNT}" -gt 0 ]]; then
    exit 1
fi
exit 0
