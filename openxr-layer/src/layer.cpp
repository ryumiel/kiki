#include "layer.h"
#include "spatial.h"

#include "app_filter.h"
#include "overlay_renderer.h"
#include "atlas_upload.h"
#include "shmem_reader.h"

#include <chrono>
#include <cstdlib>
#include <cstring>
#include <d3d11.h>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <memory>
#include <mutex>
#include <unordered_map>
#include <vector>

namespace {
using InstanceKey = std::uint64_t;
using SessionKey = std::uint64_t;

struct InstanceDispatch {
  PFN_xrGetInstanceProcAddr getInstanceProcAddr{nullptr};
  PFN_xrDestroyInstance destroyInstance{nullptr};
  PFN_xrCreateSession createSession{nullptr};
  PFN_xrDestroySession destroySession{nullptr};
  PFN_xrGetSystemProperties getSystemProperties{nullptr};
  PFN_xrEnumerateSwapchainFormats enumerateSwapchainFormats{nullptr};
  PFN_xrCreateSwapchain createSwapchain{nullptr};
  PFN_xrDestroySwapchain destroySwapchain{nullptr};
  PFN_xrEnumerateSwapchainImages enumerateSwapchainImages{nullptr};
  PFN_xrCreateReferenceSpace createReferenceSpace{nullptr};
  PFN_xrDestroySpace destroySpace{nullptr};
  PFN_xrAcquireSwapchainImage acquireSwapchainImage{nullptr};
  PFN_xrWaitSwapchainImage waitSwapchainImage{nullptr};
  PFN_xrReleaseSwapchainImage releaseSwapchainImage{nullptr};
  PFN_xrEndFrame endFrame{nullptr};
};

struct SessionRuntimeState {
  spatial::Owner spatialOwner;
  ID3D11Device* d3d11Device{nullptr};
  ID3D11DeviceContext* d3d11DeviceContext{nullptr};
  XrSwapchain overlaySwapchain{XR_NULL_HANDLE};
  XrSpace viewSpace{XR_NULL_HANDLE};
  int64_t selectedFormat{DXGI_FORMAT_UNKNOWN};
  uint32_t maxLayerCount{0};
  std::vector<ID3D11Texture2D*> swapchainTextures;
  std::shared_ptr<ShmReader> shmReader;
  std::shared_ptr<OverlayRenderer> overlayRenderer;
};

std::mutex g_stateMutex;
std::unordered_map<InstanceKey, InstanceDispatch> g_instanceDispatch;
std::unordered_map<SessionKey, InstanceKey> g_sessionOwners;
std::unordered_map<SessionKey, SessionRuntimeState> g_sessionState;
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
  // Check KIKI_DATA_DIR env var first
  const char* kikiDataDir = std::getenv("KIKI_DATA_DIR");
  if (kikiDataDir != nullptr && kikiDataDir[0] != '\0') {
    return std::filesystem::path(kikiDataDir) / "logs" / "openxr-layer.log";
  }

  // Fallback to %APPDATA%/Kiki/logs/openxr-layer.log
  const char* appData = std::getenv("APPDATA");
  if (appData == nullptr || appData[0] == '\0') {
    return std::filesystem::path("Kiki") / "logs" / "openxr-layer.log";
  }

  return std::filesystem::path(appData) / "Kiki" / "logs" / "openxr-layer.log";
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
  dispatch.getSystemProperties =
      resolveWithGipa<PFN_xrGetSystemProperties>(gipa, instance, "xrGetSystemProperties");
  dispatch.enumerateSwapchainFormats =
      resolveWithGipa<PFN_xrEnumerateSwapchainFormats>(gipa, instance, "xrEnumerateSwapchainFormats");
  dispatch.createSwapchain = resolveWithGipa<PFN_xrCreateSwapchain>(gipa, instance, "xrCreateSwapchain");
  dispatch.destroySwapchain = resolveWithGipa<PFN_xrDestroySwapchain>(gipa, instance, "xrDestroySwapchain");
  dispatch.enumerateSwapchainImages =
      resolveWithGipa<PFN_xrEnumerateSwapchainImages>(gipa, instance, "xrEnumerateSwapchainImages");
  dispatch.createReferenceSpace =
      resolveWithGipa<PFN_xrCreateReferenceSpace>(gipa, instance, "xrCreateReferenceSpace");
  dispatch.destroySpace = resolveWithGipa<PFN_xrDestroySpace>(gipa, instance, "xrDestroySpace");
  dispatch.acquireSwapchainImage =
      resolveWithGipa<PFN_xrAcquireSwapchainImage>(gipa, instance, "xrAcquireSwapchainImage");
  dispatch.waitSwapchainImage =
      resolveWithGipa<PFN_xrWaitSwapchainImage>(gipa, instance, "xrWaitSwapchainImage");
  dispatch.releaseSwapchainImage =
      resolveWithGipa<PFN_xrReleaseSwapchainImage>(gipa, instance, "xrReleaseSwapchainImage");
  dispatch.endFrame = resolveWithGipa<PFN_xrEndFrame>(gipa, instance, "xrEndFrame");
  return dispatch;
}

const XrGraphicsBindingD3D11KHR* findD3D11Binding(const XrSessionCreateInfo* createInfo) {
  if (createInfo == nullptr) {
    return nullptr;
  }

  const auto* cursor = reinterpret_cast<const XrBaseInStructure*>(createInfo->next);
  while (cursor != nullptr) {
    if (cursor->type == XR_TYPE_GRAPHICS_BINDING_D3D11_KHR) {
      return reinterpret_cast<const XrGraphicsBindingD3D11KHR*>(cursor);
    }
    cursor = cursor->next;
  }

  return nullptr;
}

const char* formatName(int64_t format) {
  if (format == DXGI_FORMAT_R8G8B8A8_UNORM_SRGB) {
    return "DXGI_FORMAT_R8G8B8A8_UNORM_SRGB";
  }
  if (format == DXGI_FORMAT_B8G8R8A8_UNORM_SRGB) {
    return "DXGI_FORMAT_B8G8R8A8_UNORM_SRGB";
  }
  if (format == DXGI_FORMAT_B8G8R8A8_UNORM) {
    return "DXGI_FORMAT_B8G8R8A8_UNORM";
  }
  if (format == DXGI_FORMAT_R8G8B8A8_UNORM) {
    return "DXGI_FORMAT_R8G8B8A8_UNORM";
  }
  return "UNKNOWN";
}

void clearSessionRuntimeState(SessionRuntimeState& state) {
  for (ID3D11Texture2D* texture : state.swapchainTextures) {
    if (texture != nullptr) {
      texture->Release();
    }
  }
  state.swapchainTextures.clear();

  state.overlayRenderer.reset();
  state.shmReader.reset();

  if (state.d3d11DeviceContext != nullptr) {
    state.d3d11DeviceContext->Release();
    state.d3d11DeviceContext = nullptr;
  }

  if (state.d3d11Device != nullptr) {
    state.d3d11Device->Release();
    state.d3d11Device = nullptr;
  }

  state.overlaySwapchain = XR_NULL_HANDLE;
  state.viewSpace = XR_NULL_HANDLE;
  state.selectedFormat = DXGI_FORMAT_UNKNOWN;
  state.maxLayerCount = 0;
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

  std::string appName;
  std::string processName;
  const bool active = evaluateAppActivation(instanceCreateInfo, &appName, &processName);
  logMessage("xrCreateApiLayerInstance: App: " + appName + ", Process: " + processName +
             ", Active: " + (active ? "yes" : "no"));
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

  auto result = forwardGipa(instance, name, function);
  if (result == XR_SUCCESS) spatial::intercept(instance, name, function);
  return result;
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

  std::string appName;
  std::string processName;
  const bool active = evaluateAppActivation(createInfo, &appName, &processName);
  logMessage("xrCreateInstance: App: " + appName + ", Process: " + processName +
             ", Active: " + (active ? "yes" : "no"));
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
  if (XR_FAILED(result)) return result;
  spatial::retire(instance);

  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    for (auto it = g_sessionOwners.begin(); it != g_sessionOwners.end();) {
      if (it->second == toInstanceKey(instance)) {
        g_sessionState.erase(it->first);
        it = g_sessionOwners.erase(it);
      } else {
        ++it;
      }
    }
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
  if (result != XR_SUCCESS || session == nullptr || *session == XR_NULL_HANDLE) {
    return result;
  }

  const SessionKey sessionKey = toSessionKey(*session);
  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    g_sessionOwners[sessionKey] = toInstanceKey(instance);
  }

  if (!g_active.load(std::memory_order_acquire)) {
    logMessage("xrCreateSession: app filter inactive, skipping overlay session setup");
    return XR_SUCCESS;
  }

  const XrGraphicsBindingD3D11KHR* d3d11Binding = findD3D11Binding(createInfo);
  if (d3d11Binding == nullptr || d3d11Binding->type != XR_TYPE_GRAPHICS_BINDING_D3D11_KHR ||
      d3d11Binding->device == nullptr) {
    g_active.store(false, std::memory_order_release);
    logMessage("xrCreateSession: non-D3D11 graphics binding, disabling layer and forwarding");
    return XR_SUCCESS;
  }

  ID3D11Device* d3d11Device = d3d11Binding->device;
  d3d11Device->AddRef();
  logMessage("xrCreateSession: captured D3D11 device from graphics binding");

  PFN_xrEnumerateSwapchainFormats nextEnumerateSwapchainFormats = dispatch.enumerateSwapchainFormats;
  PFN_xrGetSystemProperties nextGetSystemProperties = dispatch.getSystemProperties;
  PFN_xrCreateSwapchain nextCreateSwapchain = dispatch.createSwapchain;
  PFN_xrDestroySwapchain nextDestroySwapchain = dispatch.destroySwapchain;
  PFN_xrEnumerateSwapchainImages nextEnumerateSwapchainImages = dispatch.enumerateSwapchainImages;
  PFN_xrCreateReferenceSpace nextCreateReferenceSpace = dispatch.createReferenceSpace;
  PFN_xrDestroySpace nextDestroySpace = dispatch.destroySpace;
  PFN_xrAcquireSwapchainImage nextAcquireSwapchainImage = dispatch.acquireSwapchainImage;
  PFN_xrWaitSwapchainImage nextWaitSwapchainImage = dispatch.waitSwapchainImage;
  PFN_xrReleaseSwapchainImage nextReleaseSwapchainImage = dispatch.releaseSwapchainImage;

  if (dispatch.getInstanceProcAddr != nullptr) {
    if (nextEnumerateSwapchainFormats == nullptr) {
      nextEnumerateSwapchainFormats = resolveWithGipa<PFN_xrEnumerateSwapchainFormats>(
          dispatch.getInstanceProcAddr, instance, "xrEnumerateSwapchainFormats");
    }
    if (nextGetSystemProperties == nullptr) {
      nextGetSystemProperties =
          resolveWithGipa<PFN_xrGetSystemProperties>(dispatch.getInstanceProcAddr, instance, "xrGetSystemProperties");
    }
    if (nextCreateSwapchain == nullptr) {
      nextCreateSwapchain =
          resolveWithGipa<PFN_xrCreateSwapchain>(dispatch.getInstanceProcAddr, instance, "xrCreateSwapchain");
    }
    if (nextDestroySwapchain == nullptr) {
      nextDestroySwapchain =
          resolveWithGipa<PFN_xrDestroySwapchain>(dispatch.getInstanceProcAddr, instance, "xrDestroySwapchain");
    }
    if (nextEnumerateSwapchainImages == nullptr) {
      nextEnumerateSwapchainImages = resolveWithGipa<PFN_xrEnumerateSwapchainImages>(
          dispatch.getInstanceProcAddr, instance, "xrEnumerateSwapchainImages");
    }
    if (nextCreateReferenceSpace == nullptr) {
      nextCreateReferenceSpace =
          resolveWithGipa<PFN_xrCreateReferenceSpace>(dispatch.getInstanceProcAddr, instance, "xrCreateReferenceSpace");
    }
    if (nextDestroySpace == nullptr) {
      nextDestroySpace =
          resolveWithGipa<PFN_xrDestroySpace>(dispatch.getInstanceProcAddr, instance, "xrDestroySpace");
    }
    if (nextAcquireSwapchainImage == nullptr) {
      nextAcquireSwapchainImage = resolveWithGipa<PFN_xrAcquireSwapchainImage>(
          dispatch.getInstanceProcAddr, instance, "xrAcquireSwapchainImage");
    }
    if (nextWaitSwapchainImage == nullptr) {
      nextWaitSwapchainImage =
          resolveWithGipa<PFN_xrWaitSwapchainImage>(dispatch.getInstanceProcAddr, instance, "xrWaitSwapchainImage");
    }
    if (nextReleaseSwapchainImage == nullptr) {
      nextReleaseSwapchainImage = resolveWithGipa<PFN_xrReleaseSwapchainImage>(
          dispatch.getInstanceProcAddr, instance, "xrReleaseSwapchainImage");
    }
  }

  if (nextEnumerateSwapchainFormats == nullptr || nextGetSystemProperties == nullptr ||
      nextCreateSwapchain == nullptr || nextDestroySwapchain == nullptr ||
      nextEnumerateSwapchainImages == nullptr || nextCreateReferenceSpace == nullptr ||
      nextDestroySpace == nullptr || nextAcquireSwapchainImage == nullptr ||
      nextWaitSwapchainImage == nullptr || nextReleaseSwapchainImage == nullptr) {
    d3d11Device->Release();
    logMessage("xrCreateSession: missing function pointers for overlay setup, forwarding only");
    return XR_SUCCESS;
  }

  uint32_t formatCount = 0;
  XrResult setupResult = nextEnumerateSwapchainFormats(*session, 0, &formatCount, nullptr);
  if (setupResult != XR_SUCCESS || formatCount == 0) {
    d3d11Device->Release();
    logMessage("xrCreateSession: unable to enumerate swapchain formats");
    return XR_SUCCESS;
  }

  std::vector<int64_t> formats(formatCount);
  setupResult = nextEnumerateSwapchainFormats(*session, formatCount, &formatCount, formats.data());
  if (setupResult != XR_SUCCESS) {
    d3d11Device->Release();
    logMessage("xrCreateSession: unable to fetch swapchain format list");
    return XR_SUCCESS;
  }

  const int64_t selectedFormat = selectOverlayFormat(formats);

  if (selectedFormat == DXGI_FORMAT_UNKNOWN) {
    d3d11Device->Release();
    logMessage("xrCreateSession: missing supported RGBA8/BGRA8 UNORM or sRGB format, forwarding only");
    return XR_SUCCESS;
  }
  logMessage(std::string("xrCreateSession: selected format ") + formatName(selectedFormat));

  XrSystemProperties systemProperties{XR_TYPE_SYSTEM_PROPERTIES};
  setupResult = nextGetSystemProperties(instance, createInfo->systemId, &systemProperties);
  if (setupResult != XR_SUCCESS) {
    d3d11Device->Release();
    logMessage("xrCreateSession: xrGetSystemProperties failed");
    return XR_SUCCESS;
  }
  const uint32_t maxLayerCount = systemProperties.graphicsProperties.maxLayerCount;
  logMessage("xrCreateSession: maxLayerCount=" + std::to_string(maxLayerCount));

  XrSwapchainCreateInfo swapchainInfo{XR_TYPE_SWAPCHAIN_CREATE_INFO};
  swapchainInfo.usageFlags = XR_SWAPCHAIN_USAGE_TRANSFER_DST_BIT | XR_SWAPCHAIN_USAGE_SAMPLED_BIT;
  swapchainInfo.format = selectedFormat;
  swapchainInfo.width = 2048;
  swapchainInfo.height = 2048;
  swapchainInfo.sampleCount = 1;
  swapchainInfo.faceCount = 1;
  swapchainInfo.arraySize = 1;
  swapchainInfo.mipCount = 1;

  XrSwapchain overlaySwapchain = XR_NULL_HANDLE;
  setupResult = nextCreateSwapchain(*session, &swapchainInfo, &overlaySwapchain);
  if (setupResult != XR_SUCCESS) {
    d3d11Device->Release();
    logMessage("xrCreateSession: overlay swapchain creation failed");
    return XR_SUCCESS;
  }
  logMessage("xrCreateSession: overlay swapchain created (2048x2048)");

  uint32_t imageCount = 0;
  setupResult = nextEnumerateSwapchainImages(overlaySwapchain, 0, &imageCount, nullptr);
  if (setupResult != XR_SUCCESS || imageCount == 0) {
    nextDestroySwapchain(overlaySwapchain);
    d3d11Device->Release();
    logMessage("xrCreateSession: failed to get overlay swapchain image count");
    return XR_SUCCESS;
  }

  std::vector<XrSwapchainImageD3D11KHR> xrImages(imageCount);
  for (auto& image : xrImages) {
    image = {XR_TYPE_SWAPCHAIN_IMAGE_D3D11_KHR};
  }

  setupResult = nextEnumerateSwapchainImages(
      overlaySwapchain,
      imageCount,
      &imageCount,
      reinterpret_cast<XrSwapchainImageBaseHeader*>(xrImages.data()));
  if (setupResult != XR_SUCCESS) {
    nextDestroySwapchain(overlaySwapchain);
    d3d11Device->Release();
    logMessage("xrCreateSession: failed to enumerate overlay swapchain images");
    return XR_SUCCESS;
  }

  std::vector<ID3D11Texture2D*> swapchainTextures;
  swapchainTextures.reserve(imageCount);
  for (const auto& image : xrImages) {
    ID3D11Texture2D* texture = image.texture;
    if (texture != nullptr) {
      texture->AddRef();
    }
    swapchainTextures.push_back(texture);
  }
  logMessage("xrCreateSession: overlay swapchain image count=" + std::to_string(imageCount));

  XrReferenceSpaceCreateInfo spaceInfo{XR_TYPE_REFERENCE_SPACE_CREATE_INFO};
  spaceInfo.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_VIEW;
  spaceInfo.poseInReferenceSpace.orientation = {0.0f, 0.0f, 0.0f, 1.0f};
  spaceInfo.poseInReferenceSpace.position = {0.0f, 0.0f, 0.0f};

  XrSpace viewSpace = XR_NULL_HANDLE;
  setupResult = nextCreateReferenceSpace(*session, &spaceInfo, &viewSpace);
  if (setupResult != XR_SUCCESS) {
    for (ID3D11Texture2D* texture : swapchainTextures) {
      if (texture != nullptr) {
        texture->Release();
      }
    }
    nextDestroySwapchain(overlaySwapchain);
    d3d11Device->Release();
    logMessage("xrCreateSession: failed to create view reference space");
    return XR_SUCCESS;
  }
  logMessage("xrCreateSession: created view reference space");

  ID3D11DeviceContext* d3d11DeviceContext = nullptr;
  d3d11Device->GetImmediateContext(&d3d11DeviceContext);
  if (d3d11DeviceContext == nullptr) {
    for (ID3D11Texture2D* texture : swapchainTextures) {
      if (texture != nullptr) {
        texture->Release();
      }
    }
    nextDestroySpace(viewSpace);
    nextDestroySwapchain(overlaySwapchain);
    d3d11Device->Release();
    logMessage("xrCreateSession: failed to get D3D11 immediate context");
    return XR_SUCCESS;
  }

  SessionRuntimeState state;
  state.d3d11Device = d3d11Device;
  state.d3d11DeviceContext = d3d11DeviceContext;
  state.overlaySwapchain = overlaySwapchain;
  state.viewSpace = viewSpace;
  state.selectedFormat = selectedFormat;
  state.maxLayerCount = maxLayerCount;
  state.swapchainTextures = std::move(swapchainTextures);
  state.spatialOwner = spatial::start(instance, *session, d3d11Device, dispatch.getInstanceProcAddr, maxLayerCount);
  state.shmReader = std::make_shared<ShmReader>();
  state.overlayRenderer = std::make_shared<OverlayRenderer>(
      state.d3d11Device,
      state.d3d11DeviceContext,
      *session,
      state.overlaySwapchain,
      state.viewSpace,
      state.maxLayerCount,
      state.selectedFormat,
      nextAcquireSwapchainImage,
      nextWaitSwapchainImage,
      nextReleaseSwapchainImage,
      state.swapchainTextures);

  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    g_sessionState[sessionKey] = std::move(state);
  }

  logMessage("xrCreateSession: D3D11 overlay session setup complete");
  return XR_SUCCESS;
}

XrResult XRAPI_CALL xrDestroySession(XrSession session) {
  InstanceKey ownerInstance = 0;
  SessionRuntimeState state;
  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    const auto sessionIt = g_sessionOwners.find(toSessionKey(session));
    if (sessionIt != g_sessionOwners.end()) {
      ownerInstance = sessionIt->second;
    }

    const auto stateIt = g_sessionState.find(toSessionKey(session));
    if (stateIt != g_sessionState.end()) {
      state = std::move(stateIt->second);
      g_sessionState.erase(stateIt);
    }
  }

  PFN_xrDestroySession nextDestroySession = nullptr;
  PFN_xrDestroySwapchain nextDestroySwapchain = nullptr;
  PFN_xrDestroySpace nextDestroySpace = nullptr;
  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    if (ownerInstance != 0) {
      const auto it = g_instanceDispatch.find(ownerInstance);
      if (it != g_instanceDispatch.end()) {
        nextDestroySession = it->second.destroySession;
        nextDestroySwapchain = it->second.destroySwapchain;
        nextDestroySpace = it->second.destroySpace;
      }
    }
  }

  if (nextDestroySession == nullptr) {
    return XR_ERROR_INITIALIZATION_FAILED;
  }

  spatial::stop(session);
  state.spatialOwner.reset();
  if (state.viewSpace != XR_NULL_HANDLE && nextDestroySpace != nullptr) {
    nextDestroySpace(state.viewSpace);
    state.viewSpace = XR_NULL_HANDLE;
    logMessage("xrDestroySession: destroyed view reference space");
  }

  if (state.overlaySwapchain != XR_NULL_HANDLE && nextDestroySwapchain != nullptr) {
    nextDestroySwapchain(state.overlaySwapchain);
    state.overlaySwapchain = XR_NULL_HANDLE;
    logMessage("xrDestroySession: destroyed overlay swapchain");
  }

  clearSessionRuntimeState(state);
  logMessage("xrDestroySession: released D3D11 resources");

  logMessage("xrDestroySession: intercepted and forwarded");
  const XrResult result = nextDestroySession(session);

  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    g_sessionOwners.erase(toSessionKey(session));
  }

  return result;
}

XrResult XRAPI_CALL xrEndFrame(XrSession session, const XrFrameEndInfo* frameEndInfo) {
  if (frameEndInfo == nullptr) {
    return XR_ERROR_VALIDATION_FAILURE;
  }

  InstanceKey ownerInstance = 0;
  spatial::Owner spatialOwner;
  std::shared_ptr<ShmReader> shmReader;
  std::shared_ptr<OverlayRenderer> overlayRenderer;
  {
    std::lock_guard<std::mutex> lock(g_stateMutex);
    const auto sessionIt = g_sessionOwners.find(toSessionKey(session));
    if (sessionIt != g_sessionOwners.end()) {
      ownerInstance = sessionIt->second;
    }

    const auto stateIt = g_sessionState.find(toSessionKey(session));
    if (stateIt != g_sessionState.end()) {
      spatialOwner = stateIt->second.spatialOwner;
      shmReader = stateIt->second.shmReader;
      overlayRenderer = stateIt->second.overlayRenderer;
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

  if (!g_active.load(std::memory_order_acquire) || shmReader == nullptr || overlayRenderer == nullptr) {
    return nextEndFrame(session, frameEndInfo);
  }

  if (!shmReader->is_open() && !shmReader->open("Local\\KikiVROverlay")) {
    return nextEndFrame(session, spatial::compose(spatialOwner, frameEndInfo, frameEndInfo));
  }

  const XrFrameEndInfo* forwardedFrameEndInfo = overlayRenderer->render_frame(*shmReader, frameEndInfo);
  if (forwardedFrameEndInfo == nullptr) {
    forwardedFrameEndInfo = frameEndInfo;
  }

  return nextEndFrame(session, spatial::compose(spatialOwner, frameEndInfo, forwardedFrameEndInfo));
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
