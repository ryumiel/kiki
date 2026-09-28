#!/usr/bin/env bash
# Restore the pinned official universal macOS library without installing Python bindings.
set -euo pipefail
repo_root="$(cd "$(dirname "$0")/.." && pwd)"
asset_dir="$repo_root/third_party/vosk-osx-universal2-0.3.44"
tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT
curl --fail --location --retry 3 \
  https://files.pythonhosted.org/packages/44/19/5e8299237bc2005c3d155d3b48adba6fd6484465ad5c970302fc1d37947d/vosk-0.3.44-py3-none-macosx_10_6_universal2.whl \
  --output "$tmp_dir/vosk.whl"
(cd "$tmp_dir" && echo '029d0b3d6a5cff874c575b8a5814a4cccfb37608cff52e846c02a8c67a882801  vosk.whl' | shasum -a 256 -c -)
unzip -p "$tmp_dir/vosk.whl" vosk/libvosk.dyld > "$tmp_dir/libvosk.dylib"
(cd "$tmp_dir" && echo '82fdfba0dde392a7dbba70f9c1a17f6e3da27a50444a9f53939508525a1e6fdf  libvosk.dylib' | shasum -a 256 -c -)
mkdir -p "$asset_dir"
cp "$tmp_dir/libvosk.dylib" "$asset_dir/libvosk.dylib"
echo "Restored $asset_dir/libvosk.dylib"
