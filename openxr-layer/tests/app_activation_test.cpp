#include "app_filter.h"
#include "layer.h"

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
  std::puts("app_activation_test passed");
  return 0;
}
