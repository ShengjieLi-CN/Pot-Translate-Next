#!/usr/bin/env bash
set -euo pipefail

VERSION="${1:-b4620}"
SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
PROJECT_ROOT="$(dirname "$SCRIPT_DIR")"
TARGET_DIR="$PROJECT_ROOT/src-tauri/resources/local_ai/macos-metal"
ARCHIVE="llama-${VERSION}-bin-macos-arm64.zip"
URL="https://github.com/ggml-org/llama.cpp/releases/download/${VERSION}/${ARCHIVE}"

mkdir -p "$TARGET_DIR"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading $URL ..."
curl -fsSL "$URL" -o "$TMP_DIR/$ARCHIVE"
unzip -q "$TMP_DIR/$ARCHIVE" -d "$TMP_DIR/extracted"

find "$TMP_DIR/extracted" -type f \( -name "llama-server" -o -name "*.dylib" -o -name "*.metal" -o -name "*.metallib" \) -exec cp {} "$TARGET_DIR/" \;
chmod +x "$TARGET_DIR/llama-server"

echo "Staged macOS Metal runtime into $TARGET_DIR"
