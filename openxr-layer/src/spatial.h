#pragma once
#include <memory>
#include <array>
#include <unordered_set>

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
// Only spaces created for this session with a fixed origin are eligible.
struct SceneSpaces {
  std::unordered_set<XrSpace> stable;
  void remember(XrSpace space, XrReferenceSpaceType type) {
    if (type == XR_REFERENCE_SPACE_TYPE_LOCAL || type == XR_REFERENCE_SPACE_TYPE_STAGE)
      stable.insert(space);
  }
  bool accepts(XrSpace space) const { return stable.count(space) != 0; }
};

// Acquisition order is independent of image index. A successful wait
// applies to the oldest unreleased acquisition, even after another acquire.
struct ImageQueue {
  std::array<uint32_t, 16> indices{};
  size_t first = 0, count = 0;
  bool waited = false;
  bool push(uint32_t index) {
    if (count == indices.size()) return false;
    indices[(first + count++) % indices.size()] = index;
    return true;
  }
  int ready() const { return waited && count ? int(indices[first]) : -1; }
  void pop() {
    if (!count) return;
    first = (first + 1) % indices.size();
    --count;
    waited = false;
  }
};

inline int submittedEye(XrSwapchain chain, XrSwapchain first, XrSwapchain second) {
  if (!chain) return -1;
  return chain == first ? 0 : chain == second ? 1 : -1;
}

// Drop projections from the old origin until all announced changes apply.
struct OriginBarrier {
  XrTime until = 0;
  bool schedule(XrSession owner, const XrEventDataReferenceSpaceChangePending& e) {
    if (owner != e.session) return false;
    if (e.changeTime > until) until = e.changeTime;
    return true;
  }
  bool accepts(XrTime display) const { return display >= until; }
};
void retire(XrInstance instance) noexcept;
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
