#!/usr/bin/env sh
# Universal installer for slopgate (Linux x86_64 musl, macOS arm64/x86_64)
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/F0Rextasy/slopgate/main/install.sh | sh
#   SLOPGATE_VERSION=v0.3.0 SLOPGATE_INSTALL_DIR=$HOME/.local/bin sh install.sh

set -eu

REPO="F0Rextasy/slopgate"
VERSION="${SLOPGATE_VERSION:-v0.3.0}"
INSTALL_DIR="${SLOPGATE_INSTALL_DIR:-$HOME/.local/bin}"

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
  Linux)
    case "$ARCH" in
      x86_64|amd64) TARGET="x86_64-unknown-linux-musl" ;;
      *)
        echo "Unsupported Linux architecture: $ARCH (build from source with: cargo install slopgate)" >&2
        exit 1
        ;;
    esac
    ;;
  Darwin)
    case "$ARCH" in
      arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
      x86_64)        TARGET="x86_64-apple-darwin" ;;
      *)
        echo "Unsupported macOS architecture: $ARCH" >&2
        exit 1
        ;;
    esac
    ;;
  *)
    echo "Unsupported OS: $OS (on Windows, use Scoop, cargo install slopgate, or GitHub Releases zip)" >&2
    exit 1
    ;;
esac

ASSET="slopgate-${TARGET}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading slopgate ${VERSION} (${TARGET})..."
curl -fsSL "${BASE_URL}/${ASSET}" -o "${TMP_DIR}/${ASSET}"

if curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${TMP_DIR}/SHA256SUMS.txt" 2>/dev/null; then
  EXPECTED="$(grep "  ${ASSET}\$" "${TMP_DIR}/SHA256SUMS.txt" | awk '{print $1}' || true)"
  if [ -n "$EXPECTED" ]; then
    if command -v sha256sum >/dev/null 2>&1; then
      ACTUAL="$(sha256sum "${TMP_DIR}/${ASSET}" | awk '{print $1}')"
    elif command -v shasum >/dev/null 2>&1; then
      ACTUAL="$(shasum -a 256 "${TMP_DIR}/${ASSET}" | awk '{print $1}')"
    else
      ACTUAL=""
    fi
    if [ -n "$ACTUAL" ] && [ "$EXPECTED" != "$ACTUAL" ]; then
      echo "Checksum verification failed for ${ASSET}: expected ${EXPECTED}, got ${ACTUAL}" >&2
      exit 1
    fi
    echo "Verified SHA-256 checksum."
  fi
fi

mkdir -p "$INSTALL_DIR"
tar -xzf "${TMP_DIR}/${ASSET}" -C "${TMP_DIR}"
install -m 755 "${TMP_DIR}/slopgate" "${INSTALL_DIR}/slopgate"

echo "Installed slopgate ${VERSION} to ${INSTALL_DIR}/slopgate"
case ":${PATH}:" in
  *":${INSTALL_DIR}:"*) ;;
  *)
    echo "Add ${INSTALL_DIR} to your PATH:"
    echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    ;;
esac
