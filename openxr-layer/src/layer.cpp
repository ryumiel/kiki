#include <openxr/openxr.h>
#include <openxr/openxr_loader_negotiation.h>

namespace {
PFN_xrGetInstanceProcAddr g_nextGetInstanceProcAddr = nullptr;
PFN_xrCreateApiLayerInstance g_nextCreateApiLayerInstance = nullptr;

XrResult XRAPI_CALL jarvisGetInstanceProcAddr(
    XrInstance instance,
    const char* name,
    PFN_xrVoidFunction* function) {
  if (g_nextGetInstanceProcAddr == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  return g_nextGetInstanceProcAddr(instance, name, function);
}

XrResult XRAPI_CALL jarvisCreateApiLayerInstance(
    const XrInstanceCreateInfo* instanceCreateInfo,
    const XrApiLayerCreateInfo* apiLayerInfo,
    XrInstance* instance) {
  if (apiLayerInfo == nullptr || apiLayerInfo->nextInfo == nullptr ||
      apiLayerInfo->nextInfo->nextCreateApiLayerInstance == nullptr ||
      apiLayerInfo->nextInfo->nextGetInstanceProcAddr == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  g_nextGetInstanceProcAddr = apiLayerInfo->nextInfo->nextGetInstanceProcAddr;
  g_nextCreateApiLayerInstance = apiLayerInfo->nextInfo->nextCreateApiLayerInstance;

  return g_nextCreateApiLayerInstance(instanceCreateInfo, apiLayerInfo, instance);
}
}

extern "C" __declspec(dllexport) XrResult XRAPI_CALL xrNegotiateLoaderApiLayerInterface(
    const XrNegotiateLoaderInfo* loaderInfo,
    const char* layerName,
    XrNegotiateApiLayerRequest* apiLayerRequest) {
  (void)layerName;
  if (loaderInfo == nullptr || apiLayerRequest == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  if (loaderInfo->structType != XR_LOADER_INTERFACE_STRUCT_LOADER_INFO ||
      loaderInfo->structVersion != XR_LOADER_INFO_STRUCT_VERSION ||
      loaderInfo->structSize < sizeof(XrNegotiateLoaderInfo)) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  if (apiLayerRequest->structType != XR_LOADER_INTERFACE_STRUCT_API_LAYER_REQUEST ||
      apiLayerRequest->structVersion != XR_API_LAYER_INFO_STRUCT_VERSION ||
      apiLayerRequest->structSize < sizeof(XrNegotiateApiLayerRequest)) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  if (loaderInfo->maxInterfaceVersion < XR_CURRENT_LOADER_API_LAYER_VERSION ||
      loaderInfo->minInterfaceVersion > XR_CURRENT_LOADER_API_LAYER_VERSION) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  if (loaderInfo->maxApiVersion < XR_CURRENT_API_VERSION ||
      loaderInfo->minApiVersion > XR_CURRENT_API_VERSION) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  apiLayerRequest->layerInterfaceVersion = XR_CURRENT_LOADER_API_LAYER_VERSION;
  apiLayerRequest->layerApiVersion = XR_CURRENT_API_VERSION;
  apiLayerRequest->getInstanceProcAddr = jarvisGetInstanceProcAddr;
  apiLayerRequest->createApiLayerInstance = jarvisCreateApiLayerInstance;

  return XR_SUCCESS;
}
