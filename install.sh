#!/bin/sh
# Install scriber — query, search, and analyze coding agent sessions across 21 harnesses
# https://github.com/utensils/scriber
#
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/utensils/scriber/main/install.sh | sh
#
# Options (via environment):
#   SCRIBER_INSTALL_DIR  — install directory (default: ~/.local/bin; also honors CLAUDEX_INSTALL_DIR)
#   SCRIBER_VERSION      — release tag (default: latest; also honors CLAUDEX_VERSION)

set -e

REPO="utensils/scriber"
VERSION="${SCRIBER_VERSION:-${CLAUDEX_VERSION:-latest}}"
INSTALL_DIR="${SCRIBER_INSTALL_DIR:-${CLAUDEX_INSTALL_DIR:-$HOME/.local/bin}}"

# Detect platform
OS="$(uname -s)"
ARCH="$(uname -m)"

case "${OS}" in
    Linux)
        case "${ARCH}" in
            x86_64)          ASSET="scriber-x86_64-unknown-linux-gnu.tar.gz" ;;
            aarch64|arm64)   ASSET="scriber-aarch64-unknown-linux-gnu.tar.gz" ;;
            *)
                echo "Error: unsupported Linux architecture: ${ARCH}" >&2
                exit 1
                ;;
        esac
        ;;
    Darwin)
        case "${ARCH}" in
            arm64|aarch64)   ASSET="scriber-aarch64-apple-darwin.tar.gz" ;;
            x86_64)          ASSET="scriber-x86_64-apple-darwin.tar.gz" ;;
            *)
                echo "Error: unsupported macOS architecture: ${ARCH}" >&2
                exit 1
                ;;
        esac
        ;;
    *)
        echo "Error: unsupported OS: ${OS}" >&2
        echo "  scriber ships prebuilt binaries for Linux and macOS only." >&2
        echo "  For other platforms, install via cargo:" >&2
        echo "    cargo install scriber-cli" >&2
        exit 1
        ;;
esac

# Use GitHub's canonical redirect path for "latest" so we don't depend on
# api.github.com — the download host is github.com and a single endpoint
# works even when the REST API is blocked or rate-limited.
if [ "${VERSION}" = "latest" ]; then
    URL="https://github.com/${REPO}/releases/latest/download/${ASSET}"
    SUMS_URL="https://github.com/${REPO}/releases/latest/download/SHA256SUMS"
else
    URL="https://github.com/${REPO}/releases/download/${VERSION}/${ASSET}"
    SUMS_URL="https://github.com/${REPO}/releases/download/${VERSION}/SHA256SUMS"
fi

echo "Installing scriber (${VERSION}) for ${OS}/${ARCH}..."
echo "  from: ${URL}"
echo "  to:   ${INSTALL_DIR}/scriber"

# Require curl
if ! command -v curl >/dev/null 2>&1; then
    echo "Error: curl is required but not installed." >&2
    exit 1
fi

# Create install directory
mkdir -p "${INSTALL_DIR}"

# Download, verify, extract, and install
TMPDIR="$(mktemp -d)"
trap 'rm -rf "${TMPDIR}"' EXIT

if ! curl -fsSL "${URL}" -o "${TMPDIR}/${ASSET}"; then
    echo "Error: failed to download ${URL}" >&2
    echo "  Available releases: https://github.com/${REPO}/releases" >&2
    exit 1
fi

# Best-effort checksum verification against SHA256SUMS from the same release
if curl -fsSL "${SUMS_URL}" -o "${TMPDIR}/SHA256SUMS" 2>/dev/null; then
    EXPECTED="$(grep " ${ASSET}\$" "${TMPDIR}/SHA256SUMS" | awk '{print $1}' || true)"
    if [ -n "${EXPECTED}" ]; then
        if command -v sha256sum >/dev/null 2>&1; then
            ACTUAL="$(sha256sum "${TMPDIR}/${ASSET}" | awk '{print $1}')"
        elif command -v shasum >/dev/null 2>&1; then
            ACTUAL="$(shasum -a 256 "${TMPDIR}/${ASSET}" | awk '{print $1}')"
        else
            ACTUAL=""
        fi
        if [ -n "${ACTUAL}" ] && [ "${ACTUAL}" != "${EXPECTED}" ]; then
            echo "Error: checksum mismatch for ${ASSET}" >&2
            echo "  expected: ${EXPECTED}" >&2
            echo "  got:      ${ACTUAL}" >&2
            exit 1
        fi
    fi
fi

tar -xzf "${TMPDIR}/${ASSET}" -C "${TMPDIR}"
install -m 755 "${TMPDIR}/scriber" "${INSTALL_DIR}/scriber"

# macOS: remove quarantine attribute if present
if [ "${OS}" = "Darwin" ]; then
    xattr -d com.apple.quarantine "${INSTALL_DIR}/scriber" 2>/dev/null || true
fi

# Seamless upgrade from legacy claudex: if a standalone claudex binary exists
# in the same install directory, atomically replace it with a claudex -> scriber symlink.
if [ -f "${INSTALL_DIR}/claudex" ] && [ ! -L "${INSTALL_DIR}/claudex" ]; then
    TMP_LINK="${INSTALL_DIR}/.claudex-link.$$"
    rm -f "${TMP_LINK}"
    ln -s scriber "${TMP_LINK}"
    mv -f "${TMP_LINK}" "${INSTALL_DIR}/claudex"
    echo "Migrated legacy ${INSTALL_DIR}/claudex -> scriber (symlink)"
fi

echo ""
echo "scriber installed to ${INSTALL_DIR}/scriber"

# Check if install dir is in PATH
case ":${PATH}:" in
    *":${INSTALL_DIR}:"*) ;;
    *)
        echo ""
        echo "Add ${INSTALL_DIR} to your PATH:"
        echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
        echo ""
        echo "Or add it to your shell profile (~/.bashrc, ~/.zshrc, etc.)"
        ;;
esac

"${INSTALL_DIR}/scriber" --version
