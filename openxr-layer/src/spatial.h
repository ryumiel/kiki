#pragma once
#include <memory>

#include "pch.h"

namespace spatial {
// v1 has one calibrated full-frame layout. Never request different usage
// flags on the application's behalf or read protected images.
inline bool supported(const XrSwapchainCreateInfo& info) noexcept {
  return info.width == 1280 && info.height == 768 && info.arraySize == 1 &&
         info.sampleCount == 1 && info.mipCount == 1 && info.faceCount == 1 &&
         !info.createFlags && (info.usageFlags & XR_SWAPCHAIN_USAGE_TRANSFER_SRC_BIT) &&
         info.format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
}
struct Session;
using Owner = std::shared_ptr<Session>;
void intercept(XrInstance instance, const char* name,
               PFN_xrVoidFunction* fn) noexcept;
Owner start(XrInstance instance, XrSession session, ID3D11Device* device,
            PFN_xrGetInstanceProcAddr next, uint32_t capacity) noexcept;
void stop(XrSession session) noexcept;
const XrFrameEndInfo* compose(const Owner& owner, const XrFrameEndInfo* app,
                              const XrFrameEndInfo* hud) noexcept;
}  // namespace spatial
