#include "overlay_renderer.h"
#include "quad_math.h"
#include "atlas_upload.h"

#include <algorithm>
#include <cmath>

OverlayRenderer::OverlayRenderer(
    ID3D11Device* device,
    ID3D11DeviceContext* deviceContext,
    XrSession session,
    XrSwapchain overlaySwapchain,
    XrSpace viewSpace,
    uint32_t maxLayerCount,
    int64_t swapchainFormat,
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
      m_swapchainFormat(swapchainFormat),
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

  if (!packAtlasUpload(m_swapchainFormat, *atlasHeader,
                       std::span<const uint8_t>(atlasPixels, ATLAS_PIXEL_BYTES), m_uploadPixels)) {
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

  const D3D11_BOX uploadBox{0, 0, 0, atlasHeader->width, atlasHeader->height, 1};
  m_deviceContext->UpdateSubresource(
      targetTexture,
      0,
      &uploadBox,
      m_uploadPixels.data(),
      atlasHeader->width * 4,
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

  const uint32_t maxQuads = static_cast<uint32_t>(m_quadLayers.size());
  const std::vector<QuadGeometry> geoms =
      compute_quad_layers(layout, atlasWidth, atlasHeight, maxQuads);

  for (uint32_t i = 0; i < static_cast<uint32_t>(geoms.size()); ++i) {
    const QuadGeometry& g = geoms[i];
    XrCompositionLayerQuad& quad = m_quadLayers[i];
    quad = {XR_TYPE_COMPOSITION_LAYER_QUAD};
    quad.layerFlags = XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT |
                      XR_COMPOSITION_LAYER_UNPREMULTIPLIED_ALPHA_BIT;
    quad.space = m_viewSpace;
    quad.eyeVisibility = XR_EYE_VISIBILITY_BOTH;
    quad.subImage.swapchain = m_overlaySwapchain;
    quad.subImage.imageArrayIndex = 0;
    quad.subImage.imageRect.offset.x = g.imageRect[0];
    quad.subImage.imageRect.offset.y = g.imageRect[1];
    quad.subImage.imageRect.extent.width = g.imageRect[2];
    quad.subImage.imageRect.extent.height = g.imageRect[3];
    quad.pose.orientation.x = g.orientation[0];
    quad.pose.orientation.y = g.orientation[1];
    quad.pose.orientation.z = g.orientation[2];
    quad.pose.orientation.w = g.orientation[3];
    quad.pose.position.x = g.position[0];
    quad.pose.position.y = g.position[1];
    quad.pose.position.z = g.position[2];
    quad.size.width = g.size[0];
    quad.size.height = g.size[1];
  }

  m_quadCount = static_cast<uint32_t>(geoms.size());
}
