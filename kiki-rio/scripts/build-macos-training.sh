#!/bin/bash
# Build the relocatable Apple Silicon Rio Training distribution.
set -euo pipefail

if [[ $(uname -s) != Darwin || $(uname -m) != arm64 || $# -gt 1 ]]; then
  echo "Usage on Apple Silicon: $0 [output-directory]" >&2
  exit 1
fi
rio=$(cd "$(dirname "$0")/.." && pwd)
package="$rio/native/kokoro"
derived="$rio/../target/kokoro-xcode"
dest=${1:-"$rio/../target/macos-training"}
mkdir -p "$dest"
dest=$(cd "$dest" && pwd)
stage=$(mktemp -d "$dest/.build-XXXXXX")
trap 'rm -rf "$stage"' EXIT

# Reuse verified installed files or a standard local Hugging Face snapshot.
# Publish only after every file has passed its pinned SHA-256 check.
model_repo=mlx-community/Kokoro-82M-bf16
model_rev=a71e4d38b236d968966a2002c4c895dbd12b1c3c
english_repo=beshkenadze/kitten-tts-g2p
english_rev=9c692b92682d959d9013a9cfe6a49541997add18
hub_cache=${HF_HUB_CACHE:-"${HF_HOME:-"$HOME/.cache/huggingface"}/hub"}
english=kokoro/english/mlx-audio/beshkenadze_kitten-tts-g2p

asset() {
  local repo=$1 rev=$2 name=$3 dir=$4 sha=$5
  local relative="$dir/$name" snapshot="$hub_cache/models--${repo/\//--}/snapshots/$rev/$name"
  local result="$stage/$relative" cached
  mkdir -p "$(dirname "$result")"
  for cached in "$dest/$relative" "$snapshot"; do
    if [[ -f "$cached" ]] && [[ $(shasum -a 256 "$cached" | cut -d ' ' -f 1) == "$sha" ]]; then
      cp -L "$cached" "$result"
      return
    fi
  done
  curl --fail --location --retry 3 --output "$result" "https://huggingface.co/$repo/resolve/$rev/$name"
  if [[ $(shasum -a 256 "$result" | cut -d ' ' -f 1) != "$sha" ]]; then
    echo "SHA-256 mismatch for $repo/$name" >&2
    exit 1
  fi
}

asset "$model_repo" "$model_rev" config.json kokoro/model 5abb01e2403b072bf03d04fde160443e209d7a0dad49a423be15196b9b43c17f
asset "$model_repo" "$model_rev" kokoro-v1_0.safetensors kokoro/model 4e9ecdf03b8b6cf906070390237feda473dc13327cb8d56a43deaa374c02acd8
asset "$model_repo" "$model_rev" voices/am_adam.safetensors kokoro/model a4f60a3b9c20353c2604a17485ba53260502a758681a84d41e8af53cc559d929
asset "$model_repo" "$model_rev" voices/af_heart.safetensors kokoro/model 2c1c733b0e6576c810e268d3e440c21dea4e0f0131a3ba4cfc98d7fe6136d094
asset "$english_repo" "$english_rev" us_bart.safetensors "$english" dc4a02e62d4fcb4bb4097ecf00db89b8e1a12a549a52ab6adfbba220b80a55c5
asset "$english_repo" "$english_rev" us_bart_config.json "$english" 8deb3537fb29c63cd9f20d75515ae06e4c92f1b6db0703a2d45bca95b33a53a4
asset "$english_repo" "$english_rev" us_gold.json "$english" 8507f89840f0813b10cf584740942f58e9cc9ad3660e24088b442ab0a6b126be
asset "$english_repo" "$english_rev" us_silver.json "$english" ea0e1abca0c9b18fb0d3402034633a337154a3153e9a9f49f97d668c908e140c
asset "$model_repo" "$model_rev" README.md licenses/mlx-community-Kokoro-82M-bf16 31766be53abd2b182fea067461e935eb6399dbe0e1ce8d165afb1f1c64895b30
asset "$english_repo" "$english_rev" README.md licenses/beshkenadze-kitten-tts-g2p 505d785a07ffd0142ab9127bd658d49500e8d576ac824202b6aac45353d30d9d
cp "$package/english-snapshot.json" "$stage/$english/.mlx-audio-snapshot.json"

(cd "$package" && xcodebuild -scheme KikiKokoro -configuration Release \
  -destination 'platform=macOS,arch=arm64' -derivedDataPath "$derived" \
  -onlyUsePackageVersionsFromResolvedFile -jobs 6 CODE_SIGNING_ALLOWED=NO build)
products="$derived/Build/Products/Release"
cp -L "$products/PackageFrameworks/KikiKokoro.framework/KikiKokoro" "$stage/libKikiKokoro.dylib"
# Use the OS Swift runtime first and ship Xcode's back-deployment libraries
# for older supported macOS installations.
mkdir -p "$stage/swift"
xcrun swift-stdlib-tool --copy --platform macosx --scan-executable "$stage/libKikiKokoro.dylib" \
  --destination "$stage/swift"
install_name_tool -id @rpath/libKikiKokoro.dylib -add_rpath @loader_path/swift "$stage/libKikiKokoro.dylib"
codesign --force --sign - "$stage/libKikiKokoro.dylib"
# MLX first looks for mlx.metallib alongside its own Mach-O image.
cp "$products/mlx-swift_Cmlx.bundle/Contents/Resources/default.metallib" "$stage/mlx.metallib"

# Include notices from transitive packages and bundled C/C++ sources.
(cd "$derived/SourcePackages/checkouts" && find . -type f \
  \( -iname 'LICENSE' -o -iname 'LICENSE.*' -o -iname 'COPYING' -o -iname 'COPYING.*' \
     -o -iname 'NOTICE' -o -iname 'NOTICE.*' \) -print0 | \
  rsync -a --from0 --files-from=- ./ "$stage/licenses/")

(cd "$rio" && CGO_ENABLED=1 GOOS=darwin GOARCH=arm64 go build -tags= -o "$stage/kiki-rio" ./cmd/kiki-rio)
rsync -a --checksum "$stage"/{kiki-rio,libKikiKokoro.dylib,mlx.metallib,kokoro,licenses,swift} "$dest/"
bash "$rio/scripts/package-fallon.sh" "$dest"
echo "Built macOS Training in $dest"
