#!/usr/bin/env bash
set -euo pipefail

# Reproducible macOS .app + .dmg build, ad-hoc codesign, checksum, and optional --install script for PingTodo.
# Usage:
#   ./scripts/package-macos.sh              # Build frontend + Rust release binaries, assemble .app & .dmg
#   ./scripts/package-macos.sh --install    # Also install /Applications/PingTodo.app and ~/.local/bin/pingtodo
#   ./scripts/package-macos.sh --skip-build # Re-package existing target/release binaries without rebuilding

APP_NAME="PingTodo"
BUNDLE_ID="cc.ping4u.pingtodo"
GUI_BIN_NAME="pingtodo-app"
CLI_BIN_NAME="pingtodo"
VERSION="0.1.0"
MIN_MACOS="13.0"

DO_INSTALL=0
SKIP_BUILD=0

usage() {
  cat <<'EOF'
Usage: ./scripts/package-macos.sh [OPTIONS]

Options:
  --install      Install dist-release/PingTodo.app to /Applications/PingTodo.app
                 and symlink the embedded CLI to ~/.local/bin/pingtodo
  --skip-build   Skip npm and cargo release builds (reuse existing target/release binaries)
  -h, --help     Show this help message
EOF
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --install)
      DO_INSTALL=1
      shift
      ;;
    --skip-build)
      SKIP_BUILD=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Error: unknown option '$1'" >&2
      usage >&2
      exit 2
      ;;
  esac
done

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
cd "${REPO_ROOT}"

ARCH="$(uname -m)"
if [[ "${ARCH}" == "aarch64" ]]; then
  ARCH="arm64"
fi

DIST_DIR="${REPO_ROOT}/dist-release"
APP_BUNDLE="${DIST_DIR}/${APP_NAME}.app"
DMG_NAME="${APP_NAME}-v${VERSION}-${ARCH}.dmg"
DMG_PATH="${DIST_DIR}/${DMG_NAME}"
CHECKSUMS_PATH="${DIST_DIR}/SHA256SUMS.txt"

GUI_BIN_SRC="${REPO_ROOT}/target/release/${GUI_BIN_NAME}"
CLI_BIN_SRC="${REPO_ROOT}/target/release/${CLI_BIN_NAME}"
ICON_SRC="${REPO_ROOT}/src-tauri/icons/icon.icns"

require_cmd() {
  if ! command -v "$1" >/dev/null 2>&1; then
    echo "Error: required tool '$1' not found in PATH." >&2
    exit 1
  fi
}

require_cmd /usr/bin/codesign
require_cmd /usr/bin/hdiutil
require_cmd ditto
require_cmd shasum

if [[ "${SKIP_BUILD}" -eq 0 ]]; then
  require_cmd npm
  require_cmd cargo

  echo "==> [1/6] Building frontend (npm run build)..."
  if [[ ! -d "${REPO_ROOT}/node_modules" ]]; then
    npm ci
  fi
  npm run build

  echo "==> [2/6] Building release binaries (${GUI_BIN_NAME} + ${CLI_BIN_NAME})..."
  cargo build --release --bin "${GUI_BIN_NAME}" --features custom-protocol
  cargo build --release --bin "${CLI_BIN_NAME}"
else
  echo "==> [1-2/6] Skipping build (--skip-build); reusing target/release binaries..."
fi

for required_file in "${GUI_BIN_SRC}" "${CLI_BIN_SRC}" "${ICON_SRC}"; do
  if [[ ! -f "${required_file}" ]]; then
    echo "Error: required file not found: ${required_file}" >&2
    exit 1
  fi
done

echo "==> [3/6] Assembling ${APP_BUNDLE}..."
mkdir -p "${DIST_DIR}"
rm -rf "${APP_BUNDLE}"
mkdir -p "${APP_BUNDLE}/Contents/MacOS" "${APP_BUNDLE}/Contents/Resources"

cp "${GUI_BIN_SRC}" "${APP_BUNDLE}/Contents/MacOS/${GUI_BIN_NAME}"
cp "${CLI_BIN_SRC}" "${APP_BUNDLE}/Contents/MacOS/${CLI_BIN_NAME}"
chmod 755 "${APP_BUNDLE}/Contents/MacOS/${GUI_BIN_NAME}" "${APP_BUNDLE}/Contents/MacOS/${CLI_BIN_NAME}"

cp "${ICON_SRC}" "${APP_BUNDLE}/Contents/Resources/AppIcon.icns"
printf 'APPL????' > "${APP_BUNDLE}/Contents/PkgInfo"

cat > "${APP_BUNDLE}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleDisplayName</key>
  <string>${APP_NAME}</string>
  <key>CFBundleIdentifier</key>
  <string>${BUNDLE_ID}</string>
  <key>CFBundleExecutable</key>
  <string>${GUI_BIN_NAME}</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>${VERSION}</string>
  <key>CFBundleVersion</key>
  <string>${VERSION}</string>
  <key>LSMinimumSystemVersion</key>
  <string>${MIN_MACOS}</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSAppleEventsUsageDescription</key>
  <string>PingTodo uses Apple Events to focus your AI coding agent and return directly to the originating conversation.</string>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
</dict>
</plist>
EOF

echo "==> [4/6] Ad-hoc signing and verifying ${APP_BUNDLE}..."
/usr/bin/codesign --deep --force --sign - "${APP_BUNDLE}"
/usr/bin/codesign --verify --deep --strict "${APP_BUNDLE}"

echo "==> [5/6] Building drag-to-Applications DMG (${DMG_NAME})..."
STAGING_DIR="$(mktemp -d "${TMPDIR:-/tmp}/pingtodo-dmg-staging.XXXXXX")"
cleanup() {
  rm -rf "${STAGING_DIR}"
}
trap cleanup EXIT

ditto "${APP_BUNDLE}" "${STAGING_DIR}/${APP_NAME}.app"
ln -s /Applications "${STAGING_DIR}/Applications"

rm -f "${DMG_PATH}"
/usr/bin/hdiutil create \
  -volname "${APP_NAME}" \
  -srcfolder "${STAGING_DIR}" \
  -ov \
  -format UDZO \
  "${DMG_PATH}"

echo "==> [6/6] Generating ${CHECKSUMS_PATH}..."
(
  cd "${DIST_DIR}"
  shasum -a 256 "${DMG_NAME}" > SHA256SUMS.txt
)

APP_SIZE="$(du -sh "${APP_BUNDLE}" | awk '{print $1}')"
DMG_SIZE="$(du -sh "${DMG_PATH}" | awk '{print $1}')"

echo ""
echo "Build complete:"
echo "  App bundle : ${APP_BUNDLE} (${APP_SIZE})"
echo "  DMG image  : ${DMG_PATH} (${DMG_SIZE})"
echo "  Checksums  : ${CHECKSUMS_PATH}"
cat "${CHECKSUMS_PATH}"

if [[ "${DO_INSTALL}" -eq 1 ]]; then
  echo ""
  echo "==> Installing ${APP_NAME}.app to /Applications/${APP_NAME}.app..."
  rm -rf "/Applications/${APP_NAME}.app"
  ditto "${APP_BUNDLE}" "/Applications/${APP_NAME}.app"
  /usr/bin/codesign --verify --deep --strict "/Applications/${APP_NAME}.app"

  mkdir -p "${HOME}/.local/bin"
  ln -sfn "/Applications/${APP_NAME}.app/Contents/MacOS/${CLI_BIN_NAME}" "${HOME}/.local/bin/${CLI_BIN_NAME}"

  echo "Installed:"
  echo "  App : /Applications/${APP_NAME}.app"
  echo "  CLI : ${HOME}/.local/bin/${CLI_BIN_NAME} -> /Applications/${APP_NAME}.app/Contents/MacOS/${CLI_BIN_NAME}"

  case ":${PATH}:" in
    *":${HOME}/.local/bin:"*) ;;
    *)
      echo ""
      echo "Note: ~/.local/bin is not currently in your PATH. Add it to ~/.zshrc:"
      echo '  export PATH="$HOME/.local/bin:$PATH"'
      ;;
  esac
fi
