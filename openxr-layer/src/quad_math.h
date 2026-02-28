#pragma once
#include "protocol.h"
#include <cstdint>
#include <vector>

struct QuadGeometry {
    float orientation[4];  // quaternion (x, y, z, w)
    float position[3];     // (x, y, z)
    float size[2];         // (width, height)
    int32_t imageRect[4];  // (x, y, width, height) in atlas pixels
};

std::vector<QuadGeometry> compute_quad_layers(
    const LayoutDescriptor* layout,
    uint32_t atlasWidth,
    uint32_t atlasHeight,
    uint32_t maxQuads
);
