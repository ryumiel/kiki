#include "overlay_renderer.h"

#include <algorithm>
#include <cmath>

namespace {
float clamp01(float value) {
  if (value < 0.0f) {
    return 0.0f;
  }
  if (value > 1.0f) {
    return 1.0f;
  }
  return value;
}

int32_t clampPixelCoord(int32_t value, int32_t limit) {
  if (value < 0) {
    return 0;
  }
  if (value > limit) {
    return limit;
  }
  return value;
}
}

OverlayRenderer::OverlayRenderer(
    ID3D11Device* device,
    ID3D11DeviceContext* deviceContext,
    XrSession session,
    XrSwapchain overlaySwapchain,
    XrSpace viewSpace,
    uint32_t maxLayerCount,
    PFN_xrAcquireSwapchainImage acquireSwapchainImage,
    PFN_xrWaitSwapchainImage waitSwapchainImage,
    PFN_xrReleaseSwapchainImage releaseSwapchainImage,
    const std::vector<ID3D11Texture2D*>& swapchainTextures)
    : m_device(device),
      m_deviceContext(deviceContext),
      m_session(session),
      m_overlaySwapchain(overlaySwapchain),
      m_viewSpace(viewSpace),
      m_maxLayerCount(maxLayerCount),
      m_acquireSwapchainImage(acquireSwapchainImage),
      m_waitSwapchainImage(waitSwapchainImage),
      m_releaseSwapchainImage(releaseSwapchainImage),
      m_swapchainTextures(swapchainTextures) {
  const uint32_t maxQuadCapacity = std::min<uint32_t>(m_maxLayerCount, MAX_WIDGETS * 255u);
  m_quadLayers.resize(maxQuadCapacity);
  m_combinedLayers.resize(m_maxLayerCount);
}

const XrFrameEndInfo* OverlayRenderer::render_frame(
    ShmReader& shmReader,
    const XrFrameEndInfo* frameEndInfo) {
  if (frameEndInfo == nullptr || frameEndInfo->type != XR_TYPE_FRAME_END_INFO) {
    return frameEndInfo;
  }

  upload_atlas_if_needed(shmReader);

  const LayoutDescriptor* layout = shmReader.read_layout();
  const bool layoutChanged = shmReader.layout_changed();
  if (layout != nullptr && (!m_hasLayout || layoutChanged)) {
    rebuild_quad_layers(layout, m_lastAtlasWidth, m_lastAtlasHeight);
    m_hasLayout = true;
  }

  if (m_quadCount == 0 || m_maxLayerCount == 0) {
    return frameEndInfo;
  }

  const uint32_t appLayerCount = frameEndInfo->layerCount;
  if (appLayerCount >= m_maxLayerCount) {
    return frameEndInfo;
  }

  const uint32_t available = m_maxLayerCount - appLayerCount;
  const uint32_t appendedQuadCount = std::min(m_quadCount, available);
  if (appendedQuadCount == 0) {
    return frameEndInfo;
  }

  for (uint32_t i = 0; i < appLayerCount; ++i) {
    m_combinedLayers[i] = frameEndInfo->layers[i];
  }

  for (uint32_t i = 0; i < appendedQuadCount; ++i) {
    m_combinedLayers[appLayerCount + i] =
        reinterpret_cast<const XrCompositionLayerBaseHeader*>(&m_quadLayers[i]);
  }

  m_modifiedFrameEndInfo = *frameEndInfo;
  m_modifiedFrameEndInfo.layerCount = appLayerCount + appendedQuadCount;
  m_modifiedFrameEndInfo.layers = m_combinedLayers.data();
  return &m_modifiedFrameEndInfo;
}

bool OverlayRenderer::upload_atlas_if_needed(ShmReader& shmReader) {
  const auto [atlasHeader, atlasPixels] = shmReader.read_atlas();
  if (atlasHeader == nullptr || atlasPixels == nullptr) {
    return false;
  }

  if (!shmReader.atlas_changed()) {
    return true;
  }

  if (atlasHeader->width != 0 && atlasHeader->height != 0) {
    m_lastAtlasWidth = atlasHeader->width;
    m_lastAtlasHeight = atlasHeader->height;
  }

  if (m_overlaySwapchain == XR_NULL_HANDLE || m_deviceContext == nullptr || m_swapchainTextures.empty() ||
      m_acquireSwapchainImage == nullptr || m_waitSwapchainImage == nullptr ||
      m_releaseSwapchainImage == nullptr) {
    return false;
  }

  XrSwapchainImageAcquireInfo acquireInfo{XR_TYPE_SWAPCHAIN_IMAGE_ACQUIRE_INFO};
  uint32_t imageIndex = 0;
  XrResult xrResult = m_acquireSwapchainImage(m_overlaySwapchain, &acquireInfo, &imageIndex);
  if (xrResult != XR_SUCCESS) {
    return false;
  }

  XrSwapchainImageWaitInfo waitInfo{XR_TYPE_SWAPCHAIN_IMAGE_WAIT_INFO};
  waitInfo.timeout = XR_INFINITE_DURATION;
  xrResult = m_waitSwapchainImage(m_overlaySwapchain, &waitInfo);
  if (xrResult != XR_SUCCESS) {
    XrSwapchainImageReleaseInfo releaseInfo{XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO};
    m_releaseSwapchainImage(m_overlaySwapchain, &releaseInfo);
    return false;
  }

  if (imageIndex >= m_swapchainTextures.size()) {
    XrSwapchainImageReleaseInfo releaseInfo{XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO};
    m_releaseSwapchainImage(m_overlaySwapchain, &releaseInfo);
    return false;
  }

  ID3D11Texture2D* targetTexture = m_swapchainTextures[imageIndex];
  if (targetTexture == nullptr) {
    XrSwapchainImageReleaseInfo releaseInfo{XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO};
    m_releaseSwapchainImage(m_overlaySwapchain, &releaseInfo);
    return false;
  }

  m_deviceContext->UpdateSubresource(
      targetTexture,
      0,
      nullptr,
      atlasPixels,
      atlasHeader->stride,
      0);

  XrSwapchainImageReleaseInfo releaseInfo{XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO};
  xrResult = m_releaseSwapchainImage(m_overlaySwapchain, &releaseInfo);
  return xrResult == XR_SUCCESS;
}

void OverlayRenderer::rebuild_quad_layers(
    const LayoutDescriptor* layout,
    uint32_t atlasWidth,
    uint32_t atlasHeight) {
  if (layout == nullptr || m_quadLayers.empty()) {
    m_quadCount = 0;
    return;
  }

  const uint32_t widgetCount = std::min<uint32_t>(layout->widget_count, MAX_WIDGETS);
  const float cylinderRadius = (layout->cylinder_radius_m > 0.001f) ? layout->cylinder_radius_m : 1.5f;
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
    const float depth_m = widget.cylinder_placement[3];

    const float u0 = clamp01(widget.uv_rect[0]);
    const float v0 = clamp01(widget.uv_rect[1]);
    const float u1 = clamp01(widget.uv_rect[2]);
    const float v1 = clamp01(widget.uv_rect[3]);
    const float uSpan = std::max(0.0f, u1 - u0);
    const float vSpan = std::max(0.0f, v1 - v0);

    const float arcRadians = (cylinderRadius > 0.001f) ? (width_m / cylinderRadius) : 0.0f;
    const float sliceArcRadians = (sliceCount > 0) ? (arcRadians / static_cast<float>(sliceCount)) : 0.0f;
    const float startOffset = -0.5f * arcRadians;

    for (uint32_t slice = 0; slice < sliceCount; ++slice) {
      if (quadWriteIndex >= m_quadLayers.size()) {
        m_quadCount = quadWriteIndex;
        return;
      }

      const float sliceStart = static_cast<float>(slice) / static_cast<float>(sliceCount);
      const float sliceEnd = static_cast<float>(slice + 1) / static_cast<float>(sliceCount);
      const float sliceU0 = u0 + uSpan * sliceStart;
      const float sliceU1 = u0 + uSpan * sliceEnd;

      const float centerOffset = startOffset + (static_cast<float>(slice) + 0.5f) * sliceArcRadians;
      const float yaw = yaw_rad + centerOffset;
      const float halfYaw = yaw * 0.5f;

      const int32_t atlasW = static_cast<int32_t>(atlasWidth);
      const int32_t atlasH = static_cast<int32_t>(atlasHeight);
      const int32_t pixelX0 =
          clampPixelCoord(static_cast<int32_t>(std::floor(sliceU0 * static_cast<float>(atlasW))), atlasW);
      const int32_t pixelX1 =
          clampPixelCoord(static_cast<int32_t>(std::ceil(sliceU1 * static_cast<float>(atlasW))), atlasW);
      const int32_t pixelY0 =
          clampPixelCoord(static_cast<int32_t>(std::floor(v0 * static_cast<float>(atlasH))), atlasH);
      const int32_t pixelY1 =
          clampPixelCoord(static_cast<int32_t>(std::ceil(v1 * static_cast<float>(atlasH))), atlasH);

      XrCompositionLayerQuad& quad = m_quadLayers[quadWriteIndex];
      quad = {XR_TYPE_COMPOSITION_LAYER_QUAD};
      quad.layerFlags = XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT;
      quad.space = m_viewSpace;
      quad.eyeVisibility = XR_EYE_VISIBILITY_BOTH;
      quad.subImage.swapchain = m_overlaySwapchain;
      quad.subImage.imageArrayIndex = 0;
      quad.subImage.imageRect.offset.x = pixelX0;
      quad.subImage.imageRect.offset.y = pixelY0;
      quad.subImage.imageRect.extent.width = std::max(1, pixelX1 - pixelX0);
      quad.subImage.imageRect.extent.height = std::max(1, pixelY1 - pixelY0);

      quad.pose.orientation.x = 0.0f;
      quad.pose.orientation.y = std::sin(halfYaw);
      quad.pose.orientation.z = 0.0f;
      quad.pose.orientation.w = std::cos(halfYaw);

      quad.pose.position.x = std::sin(yaw) * cylinderRadius;
      quad.pose.position.y = height_m;
      quad.pose.position.z = -std::cos(yaw) * cylinderRadius;

      const float sliceWidthMeters = width_m / static_cast<float>(sliceCount);
      quad.size.width = sliceWidthMeters;

      const float sliceUSpan = std::max(0.00001f, sliceU1 - sliceU0);
      quad.size.height = sliceWidthMeters * (vSpan / sliceUSpan);

      ++quadWriteIndex;
    }
  }

  m_quadCount = quadWriteIndex;
}
