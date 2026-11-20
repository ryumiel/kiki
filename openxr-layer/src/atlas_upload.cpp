#include "atlas_upload.h"
#include <algorithm>
#include <cmath>

namespace {
bool supportedFormat(int64_t format) {
  return format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB ||
         format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB ||
         format == DXGI_FORMAT_R8G8B8A8_UNORM || format == DXGI_FORMAT_B8G8R8A8_UNORM;
}

double srgbToLinear(double encoded) {
  if (encoded <= 0.04045) {
    return encoded / 12.92;
  }
  return std::pow((encoded + 0.055) / 1.055, 2.4);
}
}  // namespace

int64_t selectOverlayFormat(std::span<const int64_t> formats) {
  for (int64_t format : formats) {
    if (supportedFormat(format)) {
      return format;
    }
  }
  return DXGI_FORMAT_UNKNOWN;
}

bool packAtlasUpload(
    int64_t format, const AtlasHeader& header, std::span<const uint8_t> pixels,
    std::vector<uint8_t>& packed) {
  const uint64_t rowBytes = static_cast<uint64_t>(header.width) * 4;
  const uint64_t sourceBytes = static_cast<uint64_t>(header.stride) * header.height;
  if (!supportedFormat(format) || header.format != 1 || header.width == 0 || header.height == 0 ||
      header.width > ATLAS_WIDTH || header.height > ATLAS_HEIGHT || header.stride < rowBytes ||
      sourceBytes > pixels.size() || sourceBytes > ATLAS_PIXEL_BYTES) {
    return false;
  }

  const bool srgb = format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB ||
                    format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB;
  const bool bgra = format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB ||
                    format == DXGI_FORMAT_B8G8R8A8_UNORM;
  packed.resize(static_cast<size_t>(rowBytes) * header.height);
  for (uint32_t y = 0; y < header.height; ++y) {
    const uint8_t* source = pixels.data() + static_cast<size_t>(y) * header.stride;
    uint8_t* target = packed.data() + static_cast<size_t>(y) * rowBytes;
    for (uint32_t x = 0; x < header.width; ++x) {
      const uint8_t alpha = source[x * 4 + 3];
      if (alpha == 0) {
        std::fill_n(target + x * 4, 4, uint8_t{0});
        continue;
      }
      for (uint32_t channel = 0; channel < 3; ++channel) {
        // Unpremultiply before color decoding. Alpha itself is never gamma encoded.
        double straight = std::min(1.0, source[x * 4 + channel] / double(alpha));
        if (!srgb) {
          straight = srgbToLinear(straight);
        }
        uint32_t targetChannel = channel;
        if (bgra && channel != 1) {
          targetChannel = 2 - channel;
        }
        target[x * 4 + targetChannel] = static_cast<uint8_t>(std::lround(straight * 255.0));
      }
      target[x * 4 + 3] = alpha;
    }
  }
  return true;
}
