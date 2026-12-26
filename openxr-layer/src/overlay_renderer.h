#pragma once

#include "pch.h"
#include "shmem_reader.h"

#include <vector>

class OverlayRenderer {
public:
  OverlayRenderer(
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
      const std::vector<ID3D11Texture2D*>& swapchainTextures);

  const XrFrameEndInfo* render_frame(ShmReader& shmReader, const XrFrameEndInfo* frameEndInfo);

private:
  bool upload_atlas(const ShmReader::FrameView& frame);
  void rebuild_quad_layers(const LayoutDescriptor* layout, uint32_t atlasWidth, uint32_t atlasHeight);

  ID3D11Device* m_device{nullptr};
  ID3D11DeviceContext* m_deviceContext{nullptr};
  XrSession m_session{XR_NULL_HANDLE};
  XrSwapchain m_overlaySwapchain{XR_NULL_HANDLE};
  XrSpace m_viewSpace{XR_NULL_HANDLE};
  uint32_t m_maxLayerCount{0};
  int64_t m_swapchainFormat{0};
  std::vector<uint8_t> m_uploadPixels;
  PFN_xrAcquireSwapchainImage m_acquireSwapchainImage{nullptr};
  PFN_xrWaitSwapchainImage m_waitSwapchainImage{nullptr};
  PFN_xrReleaseSwapchainImage m_releaseSwapchainImage{nullptr};
  std::vector<ID3D11Texture2D*> m_swapchainTextures;

  uint32_t m_quadCount{0};
  uint64_t m_appliedSessionId{0};
  uint64_t m_appliedFrameRef{INVALID_FRAME_REF};
  enum class ImageState { Idle, Acquired, Waited };
  ImageState m_imageState{ImageState::Idle};
  uint32_t m_imageIndex{0};

  std::vector<XrCompositionLayerQuad> m_quadLayers;
  std::vector<const XrCompositionLayerBaseHeader*> m_combinedLayers;
  XrFrameEndInfo m_modifiedFrameEndInfo{XR_TYPE_FRAME_END_INFO};
};
