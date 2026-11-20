#pragma once

#include <cstdint>
#include <span>
#include <vector>
#include <dxgiformat.h>
#include "protocol.h"

int64_t selectOverlayFormat(std::span<const int64_t> formats);

// Windows publishes encoded, premultiplied RGBA. OpenXR receives straight alpha:
// encoded RGB for sRGB formats, linear RGB for the legacy UNORM fallback.
bool packAtlasUpload(
    int64_t format, const AtlasHeader& header, std::span<const uint8_t> pixels,
    std::vector<uint8_t>& packed);
