#include "app_filter.h"
#include "layer.h"
#include "spatial.h"

#include <cstdio>
#include <cstring>

namespace {
const XrInstanceCreateInfo* expectedCreateInfo = nullptr;
const XrApiLayerCreateInfo* expectedLayerInfo = nullptr;
XrResult forwardResult = XR_SUCCESS;
unsigned forwardCalls = 0;
int instanceToken = 0;

XrResult XRAPI_CALL nextGetInstanceProcAddr(
    XrInstance, const char*, PFN_xrVoidFunction* function) {
  *function = nullptr;
  return XR_ERROR_FUNCTION_UNSUPPORTED;
}

XrResult XRAPI_CALL nextCreateApiLayerInstance(
    const XrInstanceCreateInfo* createInfo,
    const XrApiLayerCreateInfo* layerInfo,
    XrInstance* instance) {
  ++forwardCalls;
  if (createInfo != expectedCreateInfo || layerInfo != expectedLayerInfo) {
    return XR_ERROR_VALIDATION_FAILURE;
  }
  if (forwardResult == XR_SUCCESS) {
    *instance = reinterpret_cast<XrInstance>(&instanceToken);
  }
  return forwardResult;
}
}  // namespace

int main() {
  XrInstanceCreateInfo createInfo{XR_TYPE_INSTANCE_CREATE_INFO};
  std::strcpy(createInfo.applicationInfo.applicationName, "HelloXR");
  createInfo.applicationInfo.apiVersion = XR_MAKE_VERSION(1, 0, 0);

  // The DCS-prefixed test executable matches the unchanged Windows fallback.
  if (!evaluateAppActivation(&createInfo, nullptr, nullptr)) {
    std::fputs("test executable must match the existing DCS predicate\n", stderr);
    return 1;
  }
  g_active.store(false);  // Fresh layer state before loader-facing creation.

  XrApiLayerNextInfo nextInfo{};
  nextInfo.structType = XR_LOADER_INTERFACE_STRUCT_API_LAYER_NEXT_INFO;
  nextInfo.structVersion = XR_API_LAYER_NEXT_INFO_STRUCT_VERSION;
  nextInfo.structSize = sizeof(nextInfo);
  std::strcpy(nextInfo.layerName, "XR_APILAYER_KIKI_overlay");
  nextInfo.nextGetInstanceProcAddr = nextGetInstanceProcAddr;
  nextInfo.nextCreateApiLayerInstance = nextCreateApiLayerInstance;
  XrApiLayerCreateInfo layerInfo{};
  layerInfo.structType = XR_LOADER_INTERFACE_STRUCT_API_LAYER_CREATE_INFO;
  layerInfo.structVersion = XR_API_LAYER_CREATE_INFO_STRUCT_VERSION;
  layerInfo.structSize = sizeof(layerInfo);
  layerInfo.nextInfo = &nextInfo;
  expectedCreateInfo = &createInfo;
  expectedLayerInfo = &layerInfo;
  XrInstance instance = XR_NULL_HANDLE;

  if (xrCreateApiLayerInstance(&createInfo, &layerInfo, &instance) != XR_SUCCESS ||
      forwardCalls != 1 || instance == XR_NULL_HANDLE) {
    std::fputs("loader-facing creation must forward its inputs and result\n", stderr);
    return 1;
  }
  if (!g_active.load()) {
    std::fputs("loader-facing creation did not activate the matching executable\n", stderr);
    return 1;
  }

  forwardResult = XR_ERROR_RUNTIME_FAILURE;
  instance = XR_NULL_HANDLE;
  if (xrCreateApiLayerInstance(&createInfo, &layerInfo, &instance) != XR_ERROR_RUNTIME_FAILURE ||
      forwardCalls != 2) {
    std::fputs("downstream creation failures must remain unchanged\n", stderr);
    return 1;
  }
  if (xrCreateApiLayerInstance(&createInfo, nullptr, &instance) != XR_ERROR_INITIALIZATION_FAILED ||
      forwardCalls != 2) {
    std::fputs("invalid layer input must fail before forwarding\n", stderr);
    return 1;
  }
  spatial::SceneSpaces spaces;
  auto local = reinterpret_cast<XrSpace>(1);
  auto view = reinterpret_cast<XrSpace>(2);
  spaces.remember(local, XR_REFERENCE_SPACE_TYPE_LOCAL);
  spaces.remember(view, XR_REFERENCE_SPACE_TYPE_VIEW);
  if (!spaces.accepts(local) || spaces.accepts(view)) return 1;
  spaces.stable.erase(local);
  if (spaces.accepts(local)) return 1;
  auto right = reinterpret_cast<XrSwapchain>(1);
  auto left = reinterpret_cast<XrSwapchain>(2);
  if (spatial::submittedEye(left, right, left) != 1 ||
      spatial::submittedEye(right, right, left) != 0 ||
      spatial::submittedEye({}, right, left) != -1) return 1;
  spatial::ImageQueue queue;
  for (int i = 0; i < 20; ++i) {
    if (!queue.push(2) || queue.ready() != -1) return 1;
    queue.waited = true;
    if (!queue.push(0) || queue.ready() != 2) return 1;
    queue.pop();
    if (queue.ready() != -1) return 1;
    queue.waited = true;
    if (queue.ready() != 0) return 1;
    queue.pop();
  }
  spatial::OriginBarrier origin;
  XrEventDataReferenceSpaceChangePending change{
      XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING};
  auto owner = reinterpret_cast<XrSession>(1);
  change.changeTime = 100;
  if (origin.schedule(owner, change) || !origin.accepts(90)) return 1;
  change.session = owner;
  if (!origin.schedule(owner, change) || origin.accepts(99) || !origin.accepts(100)) return 1;
  change.changeTime = 80;
  if (!origin.schedule(owner, change) || origin.accepts(90)) return 1;
  XrFrameEndInfo app{XR_TYPE_FRAME_END_INFO}, hud{XR_TYPE_FRAME_END_INFO};
  if (spatial::compose({}, &app, &hud) != &hud) return 1;
  XrSwapchainCreateInfo info{XR_TYPE_SWAPCHAIN_CREATE_INFO};
  info.width = 1280;
  info.height = 768;
  info.sampleCount = info.arraySize = info.mipCount = info.faceCount = 1;
  info.format = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
  if (spatial::supported(info)) return 1;
  info.usageFlags = XR_SWAPCHAIN_USAGE_TRANSFER_SRC_BIT;
  if (!spatial::supported(info)) return 1;
  info.createFlags = XR_SWAPCHAIN_CREATE_PROTECTED_CONTENT_BIT;
  if (spatial::supported(info)) return 1;
  info.createFlags = 0;
  info.sampleCount = 4;
  if (spatial::supported(info)) return 1;
  info.sampleCount = 1;
  info.arraySize = 2;
  if (spatial::supported(info)) return 1;
  std::puts("app_activation_test passed");
  return 0;
}
