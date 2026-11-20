#include "quad_math.h"

#include <algorithm>
#include <cmath>

namespace {
float clamp01(float value) {
    if (value < 0.0f) return 0.0f;
    if (value > 1.0f) return 1.0f;
    return value;
}

int32_t clampPixelCoord(int32_t value, int32_t limit) {
    if (value < 0) return 0;
    if (value > limit) return limit;
    return value;
}
}  // namespace

std::vector<QuadGeometry> compute_quad_layers(
    const LayoutDescriptor* layout,
    uint32_t atlasWidth,
    uint32_t atlasHeight,
    uint32_t maxQuads) {
    std::vector<QuadGeometry> result;

    if (layout == nullptr || maxQuads == 0) {
        return result;
    }

    const uint32_t widgetCount = std::min<uint32_t>(layout->widget_count, MAX_WIDGETS);
    const float cylinderRadius =
        (layout->cylinder_radius_m > 0.001f) ? layout->cylinder_radius_m : 1.5f;
    uint32_t quadWriteIndex = 0;

    for (uint32_t widgetIndex = 0; widgetIndex < widgetCount; ++widgetIndex) {
        const WidgetEntry& widget = layout->widgets[widgetIndex];
        if (widget.visibility == 0) {
            continue;
        }

        const uint32_t sliceCount = std::max<uint32_t>(widget.slice_count, 1u);
        const float yaw_rad = widget.cylinder_placement[0];
        const float height_m = widget.cylinder_placement[1];
        const float width_m = widget.cylinder_placement[2];
        // depth_m (cylinder_placement[3]) reserved for future use

        const float u0 = clamp01(widget.uv_rect[0]);
        const float v0 = clamp01(widget.uv_rect[1]);
        const float u1 = clamp01(widget.uv_rect[2]);
        const float v1 = clamp01(widget.uv_rect[3]);
        const float uSpan = std::max(0.0f, u1 - u0);
        const float vSpan = std::max(0.0f, v1 - v0);

        const float arcRadians =
            (cylinderRadius > 0.001f) ? (width_m / cylinderRadius) : 0.0f;
        const float sliceArcRadians =
            (sliceCount > 0) ? (arcRadians / static_cast<float>(sliceCount)) : 0.0f;
        const float startOffset = -0.5f * arcRadians;

        for (uint32_t slice = 0; slice < sliceCount; ++slice) {
            if (quadWriteIndex >= maxQuads) {
                return result;
            }

            const float sliceStart =
                static_cast<float>(slice) / static_cast<float>(sliceCount);
            const float sliceEnd =
                static_cast<float>(slice + 1) / static_cast<float>(sliceCount);
            const float sliceU0 = u0 + uSpan * sliceStart;
            const float sliceU1 = u0 + uSpan * sliceEnd;

            const float centerOffset =
                startOffset + (static_cast<float>(slice) + 0.5f) * sliceArcRadians;
            const float yaw = yaw_rad + centerOffset;
            const float halfYaw = yaw * 0.5f;

            const int32_t atlasW = static_cast<int32_t>(atlasWidth);
            const int32_t atlasH = static_cast<int32_t>(atlasHeight);
            const int32_t pixelX0 = clampPixelCoord(
                static_cast<int32_t>(std::floor(sliceU0 * static_cast<float>(atlasW))),
                atlasW);
            const int32_t pixelX1 = clampPixelCoord(
                static_cast<int32_t>(std::ceil(sliceU1 * static_cast<float>(atlasW))),
                atlasW);
            const int32_t pixelY0 = clampPixelCoord(
                static_cast<int32_t>(std::floor(v0 * static_cast<float>(atlasH))),
                atlasH);
            const int32_t pixelY1 = clampPixelCoord(
                static_cast<int32_t>(std::ceil(v1 * static_cast<float>(atlasH))),
                atlasH);

            QuadGeometry geom{};

            // OpenXR front faces point along local +Z, toward the cylinder axis.
            geom.orientation[0] = 0.0f;
            geom.orientation[1] = -std::sin(halfYaw);
            geom.orientation[2] = 0.0f;
            geom.orientation[3] = std::cos(halfYaw);

            // Position on cylinder surface
            geom.position[0] = std::sin(yaw) * cylinderRadius;
            geom.position[1] = height_m;
            geom.position[2] = -std::cos(yaw) * cylinderRadius;

            // Size
            const float sliceWidthMeters = width_m / static_cast<float>(sliceCount);
            const float sliceUSpan = std::max(0.00001f, sliceU1 - sliceU0);
            geom.size[0] = sliceWidthMeters;
            geom.size[1] = sliceWidthMeters * (vSpan / sliceUSpan);

            // Atlas image rect: (x, y, width, height)
            geom.imageRect[0] = pixelX0;
            geom.imageRect[1] = pixelY0;
            geom.imageRect[2] = std::max(1, pixelX1 - pixelX0);
            geom.imageRect[3] = std::max(1, pixelY1 - pixelY0);

            result.push_back(geom);
            ++quadWriteIndex;
        }
    }

    return result;
}
