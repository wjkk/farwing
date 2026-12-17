#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "$0")/../.." && pwd)"
PROFILE="release"
BINARY_PATH=""
OUT_DIR="${ROOT_DIR}/target/dist"
SIGN_IDENTITY="${FARWING_CODESIGN_IDENTITY:--}"
SKIP_DMG=0
SKIP_SMOKE=0

usage() {
    cat <<'EOF'
Usage: packaging/macos/package.sh [OPTIONS]

Build, sign, verify, and package Farwing.app (and a compressed .dmg) on macOS.

Options:
  --profile <release|fast|debug>  Cargo profile to build (default: release)
  --binary <PATH>                 Package an existing Farwing binary (skip cargo build)
  --out-dir <DIR>                 Output directory (default: target/dist)
  --sign <IDENTITY>               codesign identity (default: $FARWING_CODESIGN_IDENTITY or '-')
  --skip-dmg                      Build Farwing.app only without creating a .dmg
  --skip-smoke                    Skip post-sign `Farwing probe` verification
  -h, --help                      Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --profile)
            PROFILE="${2:?--profile requires a value}"
            shift 2
            ;;
        --binary)
            BINARY_PATH="${2:?--binary requires a path}"
            shift 2
            ;;
        --out-dir)
            OUT_DIR="${2:?--out-dir requires a directory}"
            shift 2
            ;;
        --sign)
            SIGN_IDENTITY="${2:?--sign requires a signing identity}"
            shift 2
            ;;
        --skip-dmg)
            SKIP_DMG=1
            shift
            ;;
        --skip-smoke)
            SKIP_SMOKE=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "Unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "error: packaging/macos/package.sh must be run on macOS" >&2
    exit 1
fi

VERSION="$(awk -F'"' '/^version[[:space:]]*=/ { print $2; exit }' "${ROOT_DIR}/Cargo.toml")"
if [[ -z "${VERSION}" ]]; then
    echo "error: failed to parse version from Cargo.toml" >&2
    exit 1
fi

RAW_ARCH="$(uname -m)"
case "${RAW_ARCH}" in
    arm64) ARCH="aarch64" ;;
    x86_64) ARCH="x86_64" ;;
    *) ARCH="${RAW_ARCH}" ;;
esac

if [[ -z "${BINARY_PATH}" ]]; then
    if [[ -d "${ROOT_DIR}/ui/macos-control-center" ]] && command -v npm >/dev/null 2>&1; then
        echo "==> Building macOS WebView Control Center frontend..."
        (cd "${ROOT_DIR}/ui/macos-control-center" && [[ -d node_modules ]] || npm install --no-audit --no-fund)
        (cd "${ROOT_DIR}/ui/macos-control-center" && npm run build)
    fi
    echo "==> Building Farwing (profile=${PROFILE})..."
    case "${PROFILE}" in
        release)
            cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" --release --bin Farwing
            BINARY_PATH="${ROOT_DIR}/target/release/Farwing"
            ;;
        fast)
            cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" --profile fast --bin Farwing
            BINARY_PATH="${ROOT_DIR}/target/fast/Farwing"
            ;;
        debug)
            cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" --bin Farwing
            BINARY_PATH="${ROOT_DIR}/target/debug/Farwing"
            ;;
        *)
            echo "error: unsupported profile '${PROFILE}' (expected release, fast, or debug)" >&2
            exit 2
            ;;
    esac
fi

if [[ ! -f "${BINARY_PATH}" ]]; then
    echo "error: Farwing binary not found at ${BINARY_PATH}" >&2
    exit 1
fi

mkdir -p "${OUT_DIR}"
STAGE_DIR="$(mktemp -d "${OUT_DIR}/.macos-stage.XXXXXX")"
cleanup() {
    rm -rf "${STAGE_DIR}"
}
trap cleanup EXIT

APP_STAGE="${STAGE_DIR}/Farwing.app"
mkdir -p "${APP_STAGE}/Contents/MacOS" "${APP_STAGE}/Contents/Resources"

echo "==> Assembling Farwing.app (v${VERSION}, ${ARCH})..."
cp "${BINARY_PATH}" "${APP_STAGE}/Contents/MacOS/Farwing"
chmod 755 "${APP_STAGE}/Contents/MacOS/Farwing"
printf 'APPL????' > "${APP_STAGE}/Contents/PkgInfo"

sed "s|@VERSION@|${VERSION}|g" \
    "${ROOT_DIR}/packaging/macos/Info.plist.in" \
    > "${APP_STAGE}/Contents/Info.plist"
/usr/bin/plutil -lint -s "${APP_STAGE}/Contents/Info.plist"

ICON_SRC="${ROOT_DIR}/packaging/macos/icon-1024.png"
if [[ ! -f "${ICON_SRC}" ]]; then
    ICON_SRC="${ROOT_DIR}/assets/icon-256.png"
fi
if [[ -f "${ICON_SRC}" ]]; then
    ICONSET_DIR="${STAGE_DIR}/Farwing.iconset"
    mkdir -p "${ICONSET_DIR}"
    ICON_MAX_PX="$(sips -g pixelWidth "${ICON_SRC}" | awk '/pixelWidth:/{print $2}')"
    for size in 16 32 128 256 512; do
        if [[ "${size}" -le "${ICON_MAX_PX}" ]]; then
            sips -z "${size}" "${size}" "${ICON_SRC}" --out "${ICONSET_DIR}/icon_${size}x${size}.png" >/dev/null
        fi
        size2x=$((size * 2))
        if [[ "${size2x}" -le "${ICON_MAX_PX}" ]]; then
            sips -z "${size2x}" "${size2x}" "${ICON_SRC}" --out "${ICONSET_DIR}/icon_${size}x${size}@2x.png" >/dev/null
        fi
    done
    iconutil -c icns "${ICONSET_DIR}" -o "${APP_STAGE}/Contents/Resources/Farwing.icns"
else
    echo "warning: ${ICON_SRC} not found; bundle will use generic macOS icon" >&2
fi

echo "==> Signing Farwing.app (identity=${SIGN_IDENTITY})..."
if [[ "${SIGN_IDENTITY}" == "-" ]]; then
    codesign --force --deep --sign - "${APP_STAGE}"
    echo "note: ad-hoc signed ('-'). For stable Keychain ACL & TCC grants across rebuilds,"
    echo "      set FARWING_CODESIGN_IDENTITY to a Developer ID or local code-signing cert."
else
    codesign --force --deep --options runtime --timestamp --sign "${SIGN_IDENTITY}" \
        --entitlements "${ROOT_DIR}/packaging/macos/Farwing.entitlements" "${APP_STAGE}"
fi
codesign --verify --deep --strict --verbose=2 "${APP_STAGE}"

APP_OUT="${OUT_DIR}/Farwing.app"
rm -rf "${APP_OUT}"
mv "${APP_STAGE}" "${APP_OUT}"

if [[ "${SKIP_SMOKE}" -eq 0 ]]; then
    echo "==> Verifying packaged Farwing.app..."
    "${APP_OUT}/Contents/MacOS/Farwing" --version
    "${APP_OUT}/Contents/MacOS/Farwing" probe
fi

if [[ "${SKIP_DMG}" -eq 0 ]]; then
    DMG_NAME="Farwing-v${VERSION}-macos-${ARCH}.dmg"
    DMG_OUT="${OUT_DIR}/${DMG_NAME}"
    DMG_STAGE="${STAGE_DIR}/dmg-root"
    mkdir -p "${DMG_STAGE}"
    cp -R "${APP_OUT}" "${DMG_STAGE}/Farwing.app"
    ln -s /Applications "${DMG_STAGE}/Applications"

    echo "==> Creating ${DMG_NAME}..."
    rm -f "${DMG_OUT}" "${DMG_OUT}.sha256"
    hdiutil create \
        -volname "Farwing v${VERSION}" \
        -srcfolder "${DMG_STAGE}" \
        -ov \
        -format UDZO \
        "${DMG_OUT}" >/dev/null
    hdiutil verify "${DMG_OUT}" >/dev/null
    (cd "${OUT_DIR}" && shasum -a 256 "${DMG_NAME}" > "${DMG_NAME}.sha256")

    echo "==> Done:"
    echo "  App : ${APP_OUT}"
    echo "  DMG : ${DMG_OUT}"
    echo "  SHA : $(cat "${DMG_OUT}.sha256")"
else
    echo "==> Done:"
    echo "  App : ${APP_OUT}"
fi
