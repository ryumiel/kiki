#include "atlas_upload.h"

#include <array>
#include <cstdio>
#include <algorithm>

namespace {
bool check(bool condition, const char* message) {
  if (!condition) {
    std::fprintf(stderr, "%s\n", message);
  }
  return condition;
}
}  // namespace

int main() {
  const std::array<int64_t, 9> steamVrFormats{29, 91, 2, 10, 24, 40, 55, 45, 20};
  if (selectOverlayFormat(steamVrFormats) != DXGI_FORMAT_R8G8B8A8_UNORM_SRGB) {
    std::fputs("observed SteamVR formats must select an RGBA sRGB overlay\n", stderr);
    return 1;
  }
  const std::array<int64_t, 3> bgraPreferred{2, 91, 29};
  const std::array<int64_t, 2> legacy{87, 28};
  const std::array<int64_t, 2> rgbaLegacy{28, 87};
  const std::array<int64_t, 3> unsupported{2, 10, 40};
  if (!check(selectOverlayFormat(bgraPreferred) == 91, "runtime preference must be preserved") ||
      !check(selectOverlayFormat(legacy) == 87, "BGRA UNORM remains supported") ||
      !check(selectOverlayFormat(rgbaLegacy) == 28, "RGBA UNORM remains supported") ||
      !check(selectOverlayFormat(unsupported) == DXGI_FORMAT_UNKNOWN, "unsupported formats must not be selected") ||
      !check(selectOverlayFormat({}) == DXGI_FORMAT_UNKNOWN, "empty format list must not select a format")) {
    return 1;
  }

  // Real Windows atlas representation: encoded, premultiplied RGBA with row padding.
  const std::array<uint8_t, 32> source{
      255,0,0,255, 64,32,16,128, 255,16,9,0, 77,77,77,77,
      0,0,255,255, 10,11,12,255, 128,128,128,255, 88,88,88,88};
  const std::array<uint8_t, 24> encoded{
      255,0,0,255, 128,64,32,128, 0,0,0,0,
      0,0,255,255, 10,11,12,255, 128,128,128,255};
  const std::array<uint8_t, 24> linear{
      255,0,0,255, 55,13,4,128, 0,0,0,0,
      0,0,255,255, 1,1,1,255, 55,55,55,255};
  const AtlasHeader header{3, 2, 16, 1};
  std::vector<uint8_t> packed;
  for (int64_t format : {29, 91, 28, 87}) {
    auto expected = (format == 29 || format == 91) ? encoded : linear;
    if (format == 91 || format == 87) {
      for (size_t offset = 0; offset < expected.size(); offset += 4) {
        std::swap(expected[offset], expected[offset + 2]);
      }
    }
    if (!check(packAtlasUpload(format, header, source, packed), "valid atlas must pack") ||
        !check(std::equal(packed.begin(), packed.end(), expected.begin(), expected.end()),
               "channel order, straight alpha, color encoding or stride mismatch")) {
      return 1;
    }
  }
  if (!check(!packAtlasUpload(10, header, source, packed), "unsupported upload format must fail") ||
      !check(!packAtlasUpload(29, AtlasHeader{3,2,11,1}, source, packed), "short stride must fail") ||
      !check(!packAtlasUpload(29, AtlasHeader{0,2,16,1}, source, packed), "empty dimensions must fail") ||
      !check(!packAtlasUpload(29, AtlasHeader{ATLAS_WIDTH+1,2,16,1}, source, packed), "oversized atlas must fail") ||
      !check(!packAtlasUpload(29, AtlasHeader{3,2,16,2}, source, packed), "unknown wire format must fail") ||
      !check(!packAtlasUpload(29, header, std::span(source).first(31), packed), "truncated atlas must fail")) {
    return 1;
  }
  std::puts("atlas_upload_test passed");
  return 0;
}
