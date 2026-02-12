#include "layer.h"

#include <chrono>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <mutex>
#include <unordered_map>

namespace {
using InstanceKey = std::uint64_t;
using SessionKey = std::uint64_t;

struct InstanceDispatch {
  PFN_xrGetInstanceProcAddr getInstanceProcAddr{nullptr};
  PFN_xrDestroyInstance destroyInstance{nullptr};
  PFN_xrCreateSession createSession{nullptr};
  PFN_xrDestroySession destroySession{nullptr};
  PFN_xrEndFrame endFrame{nullptr};
};

std::mutex g_stateMutex;
std::unordered_map<InstanceKey, InstanceDispatch> g_instanceDispatch;
std::unordered_map<SessionKey, InstanceKey> g_sessionOwners;
PFN_xrGetInstanceProcAddr g_bootstrapGetInstanceProcAddr = nullptr;
PFN_xrCreateInstance g_bootstrapCreateInstance = nullptr;

InstanceKey toInstanceKey(XrInstance instance) {
  static_assert(sizeof(XrInstance) <= sizeof(InstanceKey));
  InstanceKey key = 0;
  std::memcpy(&key, &instance, sizeof(XrInstance));
  return key;
}

SessionKey toSessionKey(XrSession session) {
  static_assert(sizeof(XrSession) <= sizeof(SessionKey));
  SessionKey key = 0;
  std::memcpy(&key, &session, sizeof(XrSession));
  return key;
}

std::filesystem::path getLogPath() {
  const char* localAppData = std::getenv("LOCALAPPDATA");
  if (localAppData == nullptr || localAppData[0] == '\0') {
    return std::filesystem::path("JarvisVROverlay") / "layer.log";
  }

  return std::filesystem::path(localAppData) / "JarvisVROverlay" / "layer.log";
}

void logMessage(const std::string& message) {
  std::lock_guard<std::mutex> lock(g_stateMutex);

  const std::filesystem::path logPath = getLogPath();
  std::error_code directoryError;
  std::filesystem::create_directories(logPath.parent_path(), directoryError);

  std::ofstream out(logPath, std::ios::app);
  if (!out.is_open()) {
    return;
  }

  const auto now = std::chrono::system_clock::now();
  const auto nowTime = std::chrono::system_clock::to_time_t(now);

  std::tm localTime{};
  localtime_s(&localTime, &nowTime);

  out << std::put_time(&localTime, "%Y-%m-%dT%H:%M:%S") << " " << message << "\n";
}

template <typename T>
T resolveWithGipa(PFN_xrGetInstanceProcAddr gipa, XrInstance instance, const char* functionName) {
  if (gipa == nullptr) {
    return nullptr;
  }

  PFN_xrVoidFunction function = nullptr;
  const XrResult result = gipa(instance, functionName, &function);
  if (result != XR_SUCCESS || function == nullptr) {
    return nullptr;
  }

  return reinterpret_cast<T>(function);
}

InstanceDispatch buildInstanceDispatch(XrInstance instance, PFN_xrGetInstanceProcAddr gipa) {
  InstanceDispatch dispatch;
  dispatch.getInstanceProcAddr = gipa;
  dispatch.destroyInstance = resolveWithGipa<PFN_xrDestroyInstance>(gipa, instance, "xrDestroyInstance");
  dispatch.createSession = resolveWithGipa<PFN_xrCreateSession>(gipa, instance, "xrCreateSession");
  dispatch.destroySession = resolveWithGipa<PFN_xrDestroySession>(gipa, instance, "xrDestroySession");
  dispatch.endFrame = resolveWithGipa<PFN_xrEndFrame>(gipa, instance, "xrEndFrame");
  return dispatch;
}

bool cacheInstanceDispatch(XrInstance instance, PFN_xrGetInstanceProcAddr gipa) {
  if (instance == XR_NULL_HANDLE || gipa == nullptr) {
    return false;
  }

  const InstanceDispatch dispatch = buildInstanceDispatch(instance, gipa);
  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    g_instanceDispatch[toInstanceKey(instance)] = dispatch;
  }

  return true;
}

InstanceDispatch getInstanceDispatch(XrInstance instance) {
  std::lock_guard<std::mutex> lock(g_stateMutex);
  const auto it = g_instanceDispatch.find(toInstanceKey(instance));
  if (it == g_instanceDispatch.end()) {
    return {};
  }

  return it->second;
}

PFN_xrGetInstanceProcAddr getForwardGipaForInstance(XrInstance instance) {
  if (instance == XR_NULL_HANDLE) {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    return g_bootstrapGetInstanceProcAddr;
  }

  const InstanceDispatch dispatch = getInstanceDispatch(instance);
  if (dispatch.getInstanceProcAddr != nullptr) {
    return dispatch.getInstanceProcAddr;
  }

  std::lock_guard<std::mutex> lock(g_stateMutex);
  return g_bootstrapGetInstanceProcAddr;
}
}

extern "C" XrResult XRAPI_CALL xrCreateApiLayerInstance(
    const XrInstanceCreateInfo* instanceCreateInfo,
    const XrApiLayerCreateInfo* apiLayerInfo,
    XrInstance* instance) {
  if (apiLayerInfo == nullptr || apiLayerInfo->nextInfo == nullptr ||
      apiLayerInfo->nextInfo->nextCreateApiLayerInstance == nullptr ||
      apiLayerInfo->nextInfo->nextGetInstanceProcAddr == nullptr ||
      instance == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  const PFN_xrCreateApiLayerInstance nextCreateApiLayerInstance =
      apiLayerInfo->nextInfo->nextCreateApiLayerInstance;
  const PFN_xrGetInstanceProcAddr nextGetInstanceProcAddr =
      apiLayerInfo->nextInfo->nextGetInstanceProcAddr;

  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    g_bootstrapGetInstanceProcAddr = nextGetInstanceProcAddr;
    g_bootstrapCreateInstance =
        resolveWithGipa<PFN_xrCreateInstance>(nextGetInstanceProcAddr, XR_NULL_HANDLE, "xrCreateInstance");
  }

  logMessage("xrCreateApiLayerInstance: forwarding instance creation");
  const XrResult result = nextCreateApiLayerInstance(instanceCreateInfo, apiLayerInfo, instance);
  if (result != XR_SUCCESS) {
    logMessage("xrCreateApiLayerInstance: next layer returned failure");
    return result;
  }

  cacheInstanceDispatch(*instance, nextGetInstanceProcAddr);
  logMessage("xrCreateApiLayerInstance: instance created and dispatch cached");
  return XR_SUCCESS;
}

extern "C" XrResult XRAPI_CALL xrGetInstanceProcAddr(
    XrInstance instance,
    const char* name,
    PFN_xrVoidFunction* function) {
  if (name == nullptr || function == nullptr) {
    return XR_ERROR_VALIDATION_FAILURE;
  }

  if (std::strcmp(name, "xrCreateInstance") == 0) {
    *function = reinterpret_cast<PFN_xrVoidFunction>(xrCreateInstance);
    logMessage("xrGetInstanceProcAddr: intercepted xrCreateInstance");
    return XR_SUCCESS;
  }

  if (std::strcmp(name, "xrDestroyInstance") == 0) {
    *function = reinterpret_cast<PFN_xrVoidFunction>(xrDestroyInstance);
    logMessage("xrGetInstanceProcAddr: intercepted xrDestroyInstance");
    return XR_SUCCESS;
  }

  if (std::strcmp(name, "xrCreateSession") == 0) {
    *function = reinterpret_cast<PFN_xrVoidFunction>(xrCreateSession);
    logMessage("xrGetInstanceProcAddr: intercepted xrCreateSession");
    return XR_SUCCESS;
  }

  if (std::strcmp(name, "xrDestroySession") == 0) {
    *function = reinterpret_cast<PFN_xrVoidFunction>(xrDestroySession);
    logMessage("xrGetInstanceProcAddr: intercepted xrDestroySession");
    return XR_SUCCESS;
  }

  if (std::strcmp(name, "xrEndFrame") == 0) {
    *function = reinterpret_cast<PFN_xrVoidFunction>(xrEndFrame);
    logMessage("xrGetInstanceProcAddr: intercepted xrEndFrame");
    return XR_SUCCESS;
  }

  const PFN_xrGetInstanceProcAddr forwardGipa = getForwardGipaForInstance(instance);
  if (forwardGipa == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  return forwardGipa(instance, name, function);
}

XrResult XRAPI_CALL xrCreateInstance(const XrInstanceCreateInfo* createInfo, XrInstance* instance) {
  PFN_xrCreateInstance nextCreateInstance = nullptr;
  PFN_xrGetInstanceProcAddr nextGetInstanceProcAddr = nullptr;
  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    nextCreateInstance = g_bootstrapCreateInstance;
    nextGetInstanceProcAddr = g_bootstrapGetInstanceProcAddr;
  }

  if (nextCreateInstance == nullptr && nextGetInstanceProcAddr != nullptr) {
    nextCreateInstance =
        resolveWithGipa<PFN_xrCreateInstance>(nextGetInstanceProcAddr, XR_NULL_HANDLE, "xrCreateInstance");
    if (nextCreateInstance != nullptr) {
      std::lock_guard<std::mutex> lock(g_stateMutex);
      g_bootstrapCreateInstance = nextCreateInstance;
    }
  }

  if (nextCreateInstance == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  logMessage("xrCreateInstance: forwarding");
  const XrResult result = nextCreateInstance(createInfo, instance);
  if (result == XR_SUCCESS && instance != nullptr && *instance != XR_NULL_HANDLE &&
      nextGetInstanceProcAddr != nullptr) {
    cacheInstanceDispatch(*instance, nextGetInstanceProcAddr);
    logMessage("xrCreateInstance: dispatch cached for new instance");
  }

  return result;
}

XrResult XRAPI_CALL xrDestroyInstance(XrInstance instance) {
  const InstanceDispatch dispatch = getInstanceDispatch(instance);
  PFN_xrDestroyInstance nextDestroyInstance = dispatch.destroyInstance;

  if (nextDestroyInstance == nullptr) {
    PFN_xrGetInstanceProcAddr forwardGipa = dispatch.getInstanceProcAddr;
    if (forwardGipa == nullptr) {
      std::lock_guard<std::mutex> lock(g_stateMutex);
      forwardGipa = g_bootstrapGetInstanceProcAddr;
    }

    nextDestroyInstance = resolveWithGipa<PFN_xrDestroyInstance>(forwardGipa, instance, "xrDestroyInstance");
  }

  if (nextDestroyInstance == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  logMessage("xrDestroyInstance: forwarding and cleaning up state");
  const XrResult result = nextDestroyInstance(instance);

  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    g_instanceDispatch.erase(toInstanceKey(instance));
  }

  return result;
}

XrResult XRAPI_CALL xrCreateSession(
    XrInstance instance,
    const XrSessionCreateInfo* createInfo,
    XrSession* session) {
  const InstanceDispatch dispatch = getInstanceDispatch(instance);
  PFN_xrCreateSession nextCreateSession = dispatch.createSession;
  if (nextCreateSession == nullptr && dispatch.getInstanceProcAddr != nullptr) {
    nextCreateSession =
        resolveWithGipa<PFN_xrCreateSession>(dispatch.getInstanceProcAddr, instance, "xrCreateSession");
  }

  if (nextCreateSession == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  logMessage("xrCreateSession: intercepted and forwarded");
  const XrResult result = nextCreateSession(instance, createInfo, session);
  if (result == XR_SUCCESS && session != nullptr && *session != XR_NULL_HANDLE) {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    g_sessionOwners[toSessionKey(*session)] = toInstanceKey(instance);
  }

  return result;
}

XrResult XRAPI_CALL xrDestroySession(XrSession session) {
  InstanceKey ownerInstance = 0;
  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    const auto sessionIt = g_sessionOwners.find(toSessionKey(session));
    if (sessionIt != g_sessionOwners.end()) {
      ownerInstance = sessionIt->second;
    }
  }

  PFN_xrDestroySession nextDestroySession = nullptr;
  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    if (ownerInstance != 0) {
      const auto it = g_instanceDispatch.find(ownerInstance);
      if (it != g_instanceDispatch.end()) {
        nextDestroySession = it->second.destroySession;
      }
    }
  }

  if (nextDestroySession == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  logMessage("xrDestroySession: intercepted and forwarded");
  const XrResult result = nextDestroySession(session);

  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    g_sessionOwners.erase(toSessionKey(session));
  }

  return result;
}

XrResult XRAPI_CALL xrEndFrame(XrSession session, const XrFrameEndInfo* frameEndInfo) {
  InstanceKey ownerInstance = 0;
  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    const auto sessionIt = g_sessionOwners.find(toSessionKey(session));
    if (sessionIt != g_sessionOwners.end()) {
      ownerInstance = sessionIt->second;
    }
  }

  PFN_xrEndFrame nextEndFrame = nullptr;
  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    if (ownerInstance != 0) {
      const auto it = g_instanceDispatch.find(ownerInstance);
      if (it != g_instanceDispatch.end()) {
        nextEndFrame = it->second.endFrame;
      }
    }
  }

  if (nextEndFrame == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  logMessage("xrEndFrame: intercepted and forwarded");
  return nextEndFrame(session, frameEndInfo);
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
  apiLayerRequest->getInstanceProcAddr = xrGetInstanceProcAddr;
  apiLayerRequest->createApiLayerInstance = xrCreateApiLayerInstance;

  logMessage("xrNegotiateLoaderApiLayerInterface: negotiation successful");
  return XR_SUCCESS;
}
