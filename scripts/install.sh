#!/bin/sh
set -eu

# Lotype single-binary installer (macOS first, Linux-ready).
# Usage:
#   curl -fsSL https://lotype.dev/install.sh | sh
#   sh scripts/install.sh [--prefix DIR] [--no-app-bundle] [--from-file PATH] [--skip-checksum]

PREFIX="${HOME}/.local"
CREATE_APP_BUNDLE=1
FROM_FILE=""
SKIP_CHECKSUM=0
TMP_DIR=""
SCRIPT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)"
REPO="${LOTYPE_REPO:-lotype/lotype}"
VERSION="${LOTYPE_VERSION:-latest}"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --prefix)
      if [ "$#" -lt 2 ] || [ -z "$2" ]; then
        echo "Missing argument for --prefix" >&2
        exit 1
      fi
      PREFIX="$2"
      shift 2
      ;;
    --no-app-bundle)
      CREATE_APP_BUNDLE=0
      shift
      ;;
    --from-file)
      if [ "$#" -lt 2 ] || [ -z "$2" ]; then
        echo "Missing argument for --from-file" >&2
        exit 1
      fi
      FROM_FILE="$2"
      shift 2
      ;;
    --skip-checksum)
      SKIP_CHECKSUM=1
      shift
      ;;
    -h|--help)
      echo "Usage: install.sh [--prefix DIR] [--no-app-bundle] [--from-file PATH] [--skip-checksum]"
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 1
      ;;
  esac
done

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Darwin) TARGET_OS="apple-darwin" ;;
  Linux)  TARGET_OS="unknown-linux-gnu" ;;
  *)
    echo "Unsupported OS: $OS" >&2
    exit 1
    ;;
esac

case "$ARCH" in
  arm64|aarch64) TARGET_ARCH="aarch64" ;;
  x86_64|amd64)  TARGET_ARCH="x86_64" ;;
  *)
    echo "Unsupported architecture: $ARCH" >&2
    exit 1
    ;;
esac

BIN_DIR="${PREFIX}/bin"
BIN_PATH="${BIN_DIR}/lotype"
mkdir -p "$BIN_DIR"

if [ -n "$FROM_FILE" ]; then
  if [ ! -f "$FROM_FILE" ]; then
    echo "Binary file not found: $FROM_FILE" >&2
    exit 1
  fi
  cp "$FROM_FILE" "$BIN_PATH"
  chmod +x "$BIN_PATH"
else
  TARGET="${TARGET_ARCH}-${TARGET_OS}"
  ARCHIVE="lotype-${TARGET}.tar.gz"
  TMP_DIR="$(mktemp -d)"
  trap 'rm -rf "$TMP_DIR"' EXIT

  if [ "$VERSION" = "latest" ]; then
    BASE_URL="https://github.com/${REPO}/releases/latest/download"
    echo "Downloading ${BASE_URL}/${ARCHIVE}..."
    if ! curl -fsSL "${BASE_URL}/${ARCHIVE}" -o "${TMP_DIR}/${ARCHIVE}" 2>/dev/null; then
      # GitHub's /releases/latest skips pre-releases; fall back to the Atom feed to avoid REST API rate limits.
      RESOLVED_TAG="$(curl -fsSL "https://github.com/${REPO}/releases.atom" \
        | sed -n 's|.*/releases/tag/\([^"<>]*\)".*|\1|p' \
        | head -n 1)"
      case "$RESOLVED_TAG" in
        ''|*[!A-Za-z0-9._+-]*)
          echo "No valid GitHub Release found for ${REPO}." >&2
          exit 1
          ;;
      esac
      BASE_URL="https://github.com/${REPO}/releases/download/${RESOLVED_TAG}"
      echo "No stable release yet; downloading pre-release ${BASE_URL}/${ARCHIVE}..."
      curl -fsSL "${BASE_URL}/${ARCHIVE}" -o "${TMP_DIR}/${ARCHIVE}"
    fi
  else
    BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
    echo "Downloading ${BASE_URL}/${ARCHIVE}..."
    curl -fsSL "${BASE_URL}/${ARCHIVE}" -o "${TMP_DIR}/${ARCHIVE}"
  fi

  if [ "$SKIP_CHECKSUM" -eq 1 ]; then
    echo "Warning: skipping SHA-256 checksum verification (--skip-checksum)." >&2
  else
    if ! curl -fsSL "${BASE_URL}/${ARCHIVE}.sha256" -o "${TMP_DIR}/${ARCHIVE}.sha256"; then
      echo "Failed to download checksum file ${BASE_URL}/${ARCHIVE}.sha256 (pass --skip-checksum to bypass)." >&2
      exit 1
    fi
    echo "Verifying checksum..."
    if command -v sha256sum >/dev/null 2>&1; then
      (cd "$TMP_DIR" && sha256sum -c "${ARCHIVE}.sha256")
    elif command -v shasum >/dev/null 2>&1; then
      EXPECTED="$(awk '{print $1}' "${TMP_DIR}/${ARCHIVE}.sha256")"
      if [ -z "$EXPECTED" ]; then
        echo "Checksum file is empty or malformed!" >&2
        exit 1
      fi
      ACTUAL="$(shasum -a 256 "${TMP_DIR}/${ARCHIVE}" | awk '{print $1}')"
      if [ "$EXPECTED" != "$ACTUAL" ]; then
        echo "Checksum mismatch!" >&2
        exit 1
      fi
    else
      echo "Neither sha256sum nor shasum is installed; cannot verify checksum (pass --skip-checksum to bypass)." >&2
      exit 1
    fi
  fi

  tar -xzf "${TMP_DIR}/${ARCHIVE}" -C "$TMP_DIR"
  cp "${TMP_DIR}/lotype" "$BIN_PATH"
  chmod +x "$BIN_PATH"
fi

if [ "$OS" = "Darwin" ] && command -v codesign >/dev/null 2>&1; then
  if ! codesign --verify --strict "$BIN_PATH" >/dev/null 2>&1; then
    codesign --force --sign - --identifier dev.lotype.desktop "$BIN_PATH"
  fi
fi

echo "Installed lotype binary to ${BIN_PATH}"

if [ "$OS" = "Darwin" ] && [ "$CREATE_APP_BUNDLE" -eq 1 ]; then
  if [ -w "/Applications" ]; then
    APP_DIR="/Applications/Lotype.app"
  else
    APP_DIR="${HOME}/Applications/Lotype.app"
  fi
  mkdir -p "${APP_DIR}/Contents/MacOS" "${APP_DIR}/Contents/Resources"
  ICON_SRC=""
  if [ -n "$TMP_DIR" ] && [ -f "${TMP_DIR}/Lotype.icns" ]; then
    ICON_SRC="${TMP_DIR}/Lotype.icns"
  elif [ -f "${SCRIPT_DIR}/../crates/app/assets/Lotype.icns" ]; then
    ICON_SRC="${SCRIPT_DIR}/../crates/app/assets/Lotype.icns"
  fi
  ICON_PLIST=""
  if [ -n "$ICON_SRC" ]; then
    cp "$ICON_SRC" "${APP_DIR}/Contents/Resources/Lotype.icns"
    ICON_PLIST="  <key>CFBundleIconFile</key>
  <string>Lotype</string>"
  fi
  cat > "${APP_DIR}/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key>
  <string>lotype-launcher</string>
  <key>CFBundleIdentifier</key>
  <string>dev.lotype.desktop</string>
  <key>CFBundleName</key>
  <string>Lotype</string>
  <key>CFBundleDisplayName</key>
  <string>Lotype</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>0.1.0</string>
${ICON_PLIST}
  <key>LSMinimumSystemVersion</key>
  <string>13.0</string>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
EOF
  ESCAPED_BIN_PATH="$(printf '%s' "$BIN_PATH" | sed "s/'/'\\\\''/g")"
  printf '#!/bin/sh\nexec '\''%s'\'' "$@"\n' "$ESCAPED_BIN_PATH" > "${APP_DIR}/Contents/MacOS/lotype-launcher"
  chmod +x "${APP_DIR}/Contents/MacOS/lotype-launcher"
  if command -v codesign >/dev/null 2>&1; then
    codesign --force --sign - --identifier dev.lotype.desktop "$APP_DIR"
  fi
  touch "$APP_DIR"
  echo "Created optional macOS app wrapper at ${APP_DIR}"
fi

case ":${PATH}:" in
  *":${BIN_DIR}:"*) ;;
  *)
    echo "Note: add ${BIN_DIR} to your PATH to run 'lotype' from the terminal."
    ;;
esac
