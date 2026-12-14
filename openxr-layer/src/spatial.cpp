#include "spatial.h"

#include <d3dcompiler.h>
#include <wrl/client.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstring>
#include <mutex>
#include <stdexcept>
#include <string>
#include <vector>
#pragma comment(lib, "d3dcompiler.lib")
namespace spatial {
using Microsoft::WRL::ComPtr;
using Texture = ComPtr<ID3D11Texture2D>;
constexpr int W = 640, H = 384;
constexpr size_t pixels = W * H;
struct Header {
  char magic[4];
  uint32_t epoch;
  uint64_t seq;
  int64_t display;
  uint64_t tick;
  float eyes[2][11];
};
struct Anchor {
  uint32_t id, category;
  float x, y, z, confidence, distance, support;
};
struct Reply {
  char magic[4];
  uint32_t epoch;
  uint64_t seq, tick;
  uint32_t count, reserved;
  Anchor entries[8];
};
struct Mailbox {
  LONG lock;
  uint32_t ready, epoch, reserved;
  Header header;
  unsigned char pair[2][pixels];
  Reply reply;
};
static_assert(sizeof(Header) == 120 && sizeof(Reply) == 288 &&
              offsetof(Mailbox, reply) == 491656 && sizeof(Mailbox) == 491944);
struct Slot {
  Texture host[2];
  Header header{};
  int mask = 0;
  bool queued = false;
};
struct Eye {
  XrSwapchain chain{};
  std::vector<XrSwapchainImageD3D11KHR> images;
  ImageQueue acquired;
  bool released = false;
};
static void checked(HRESULT hr) {
  if (FAILED(hr)) throw std::runtime_error("spatial D3D11");
}
static void xr(XrResult result) {
  if (result != XR_SUCCESS) throw std::runtime_error("spatial OpenXR");
}
static std::wstring key() {
  wchar_t id[34]{};
  if (GetEnvironmentVariableW(L"KIKI_SPATIAL_SESSION", id, 34) != 32) return {};
  for (int i = 0; i < 32; i++)
    if (!iswxdigit(id[i])) return {};
  return std::wstring(L"Local\\KikiSpatial-") + id;
}
static const bool enabled = []() {
  wchar_t b[34]{};
  return GetEnvironmentVariableW(L"KIKI_SPATIAL_SESSION", b, 34) == 32;
}();
static std::mutex registry;
static std::weak_ptr<Session> active;
static XrInstance instanceId{};
static std::atomic<PFN_xrCreateSwapchain> createNext;
static std::atomic<PFN_xrDestroySwapchain> destroyNext;
static std::atomic<PFN_xrAcquireSwapchainImage> acquireNext;
static std::atomic<PFN_xrWaitSwapchainImage> waitNext;
static std::atomic<PFN_xrReleaseSwapchainImage> releaseNext;
static std::atomic<PFN_xrCreateReferenceSpace> createSpaceNext;
static std::atomic<PFN_xrDestroySpace> destroySpaceNext;
static std::atomic<PFN_xrLocateViews> locateNext;
static std::atomic<PFN_xrPollEvent> pollNext;

struct Session {
  XrSession session{};
  PFN_xrEnumerateSwapchainImages enumerate{};
  PFN_xrDestroySwapchain destroy{};
  PFN_xrAcquireSwapchainImage acquire{};
  PFN_xrWaitSwapchainImage wait{};
  PFN_xrReleaseSwapchainImage release{};
  HANDLE mapping = nullptr;
  Mailbox* box = nullptr;
  ComPtr<ID3D11Device> dev;
  ComPtr<ID3D11DeviceContext> ctx, commands;
  Texture raw, reduced;
  ComPtr<ID3D11ShaderResourceView> src;
  ComPtr<ID3D11UnorderedAccessView> dst;
  ComPtr<ID3D11ComputeShader> shader;
  std::array<Slot, 3> slots;
  Eye eyes[2];
  SceneSpaces scene;
  OriginBarrier origin;
  XrTime located = 0;
  XrSpace space{}, locatedSpace{};
  uint64_t sequence = 0, lastCapture = 0;
  uint32_t epoch = 0;
  bool broken = false, reset = true, pendingReset = false;
  Slot* writing = nullptr;
  PFN_xrCreateSwapchain create{};
  bool markerAttempted = false;
  XrSwapchain markerChain{};
  std::vector<XrSwapchainImageD3D11KHR> textures;
  std::vector<const XrCompositionLayerBaseHeader*> layers;
  XrCompositionLayerQuad quad{XR_TYPE_COMPOSITION_LAYER_QUAD};
  XrFrameEndInfo output{};
  bool pending = false;
  uint32_t markerIndex = 0;
  Reply reply{};
  int px[2]{}, py[2]{}, patches = 0;
  bool guarding = false;
  int leftSlot = 0;
  uint32_t guardId = 0;
  ~Session() {
    if (markerChain && destroy) destroy(markerChain);
    if (box) UnmapViewOfFile(box);
    if (mapping) CloseHandle(mapping);
  }
  void invalidate() {
    pendingReset = pendingReset || !reset;
    if (pendingReset && box && InterlockedCompareExchange(&box->lock, 1, 0) == 0) {
      pendingReset = false;
      ++box->epoch;
      box->ready = 0;
      box->reply = {};
      InterlockedExchange(&box->lock, 0);
    }
    reset = true;
    reply = {};
    guarding = false;
    writing = nullptr;
    patches = 0;
    for (auto& s : slots) {
      s.queued = false;
      s.mask = 0;
    }
    for (auto& e : eyes) e.released = false;
  }
  std::vector<XrSwapchainImageD3D11KHR> images(XrSwapchain c) {
    uint32_t n = 0;
    xr(enumerate(c, 0, &n, nullptr));
    if (n == 0 || n > 16) throw std::runtime_error("swapchain size");
    std::vector<XrSwapchainImageD3D11KHR> a(
        n, {XR_TYPE_SWAPCHAIN_IMAGE_D3D11_KHR});
    xr(enumerate(c, n, &n,
                 reinterpret_cast<XrSwapchainImageBaseHeader*>(a.data())));
    return a;
  }
  void init() {
    checked(dev->CreateDeferredContext(0, &commands));
    D3D11_TEXTURE2D_DESC d{1280,
                           768,
                           1,
                           1,
                           DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
                           {1, 0},
                           D3D11_USAGE_DEFAULT,
                           D3D11_BIND_SHADER_RESOURCE,
                           0,
                           0};
    checked(dev->CreateTexture2D(&d, nullptr, &raw));
    checked(dev->CreateShaderResourceView(raw.Get(), nullptr, &src));
    d.Width = W;
    d.Height = H;
    d.Format = DXGI_FORMAT_R8_UNORM;
    d.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
    checked(dev->CreateTexture2D(&d, nullptr, &reduced));
    checked(dev->CreateUnorderedAccessView(reduced.Get(), nullptr, &dst));
    d.Usage = D3D11_USAGE_STAGING;
    d.BindFlags = 0;
    d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    for (auto& s : slots)
      for (auto& t : s.host) checked(dev->CreateTexture2D(&d, nullptr, &t));
    const char* code = R"(
Texture2D<float4> src:register(t0);
RWTexture2D<unorm float> dst:register(u0);
[numthreads(8,8,1)]
void main(uint3 p:SV_DispatchThreadID){
 float3 v=0;
 [unroll] for(int i=0;i<2;i++)[unroll] for(int j=0;j<2;j++)v+=src.Load(int3(p.xy*2+int2(i,j),0)).rgb*.25;
 v=v<=.0031308?v*12.92:1.055*pow(max(v,0),1./2.4)-.055;
 dst[p.xy]=dot(v,float3(.299,.587,.114));
})";
    ComPtr<ID3DBlob> blob;
    checked(D3DCompile(code, strlen(code), nullptr, nullptr, nullptr, "main",
                       "cs_5_0", 0, 0, &blob, nullptr));
    checked(dev->CreateComputeShader(blob->GetBufferPointer(),
                                     blob->GetBufferSize(), nullptr, &shader));
  }
  void execute() {
    ComPtr<ID3D11CommandList> list;
    checked(commands->FinishCommandList(FALSE, &list));
    ctx->ExecuteCommandList(list.Get(), TRUE);
  }
  void capture(int i) {
    Eye& eye = eyes[i];
    const int index = eye.acquired.ready();
    if (index < 0 || eye.released) {
      invalidate();
      return;
    }
    eye.released = true;
    auto* tex = eye.images[index].texture;
    if (guarding) {
      const int eyeIndex = i ^ leftSlot;
      D3D11_BOX b{UINT(px[eyeIndex] - 12), UINT(py[eyeIndex] - 12), 0,
                  UINT(px[eyeIndex] + 13), UINT(py[eyeIndex] + 13), 1};
      ctx->CopySubresourceRegion(samples.Get(), 0, eyeIndex * 25, 0, 0, tex, 0, &b);
      patches |= 1 << i;
    }
    auto tick = GetTickCount64();
    if (!writing && tick - lastCapture >= 95) {
      for (auto& s : slots)
        if (!s.queued) {
          writing = &s;
          s.mask = 0;
          s.header.tick = tick;
          break;
        }
    }
    if (!writing) return;
    commands->CopyResource(raw.Get(), tex);
    commands->CSSetShader(shader.Get(), nullptr, 0);
    commands->CSSetShaderResources(0, 1, src.GetAddressOf());
    commands->CSSetUnorderedAccessViews(0, 1, dst.GetAddressOf(), nullptr);
    commands->Dispatch(W / 8, H / 8, 1);
    commands->CopyResource(writing->host[i].Get(), reduced.Get());
    execute();
    writing->mask |= 1 << i;
  }
  void harvest() {
    for (auto& s : slots)
      if (s.queued) {
        if (s.header.epoch != epoch || GetTickCount64() - s.header.tick > 200) {
          s.queued = false;
          continue;
        }
        D3D11_MAPPED_SUBRESOURCE m[2]{};
        HRESULT hr = ctx->Map(s.host[0].Get(), 0, D3D11_MAP_READ,
                              D3D11_MAP_FLAG_DO_NOT_WAIT, &m[0]);
        if (hr == DXGI_ERROR_WAS_STILL_DRAWING) continue;
        checked(hr);
        hr = ctx->Map(s.host[1].Get(), 0, D3D11_MAP_READ,
                      D3D11_MAP_FLAG_DO_NOT_WAIT, &m[1]);
        if (hr != S_OK) {
          ctx->Unmap(s.host[0].Get(), 0);
          if (hr == DXGI_ERROR_WAS_STILL_DRAWING) continue;
          checked(hr);
        }
        if (InterlockedCompareExchange(&box->lock, 1, 0) == 0) {
          if (box->epoch == epoch &&
              (box->header.epoch != epoch || s.header.seq > box->header.seq)) {
            for (int e = 0; e < 2; e++)
              for (int y = 0; y < H; y++)
                memcpy(box->pair[e] + y * W,
                       static_cast<char*>(m[e].pData) + y * m[e].RowPitch, W);
            box->header = s.header;
            box->ready = 1;
          }
          InterlockedExchange(&box->lock, 0);
        }
        for (auto& h : s.host) ctx->Unmap(h.Get(), 0);
        s.queued = false;
      }
  }
#include "spatial_marker.inl"
  const XrFrameEndInfo* frame(const XrFrameEndInfo* app,
                              const XrFrameEndInfo* hud) {
    const XrCompositionLayerProjection* layer = nullptr;
    if (app->layers && app->layerCount <= layers.size())
      for (unsigned j = 0; j < app->layerCount; j++) {
        auto h = app->layers[j];
        if (!h || h->type != XR_TYPE_COMPOSITION_LAYER_PROJECTION) continue;
        if (layer) {
          invalidate();
          return hud;
        }
        layer = reinterpret_cast<const XrCompositionLayerProjection*>(h);
      }
    if (!origin.accepts(app->displayTime) || !layer || !layer->space || layer->viewCount != 2 || !layer->views ||
        !scene.accepts(layer->space) || layer->space != locatedSpace || app->displayTime != located ||
        !located) {
      invalidate();
      return hud;
    }
    located = 0;
    if (space != layer->space) {
      space = layer->space;
      reset = true;
      guarding = false;
    }
    Header h{{'K', 'S', 'F', '1'}, 0, ++sequence, app->displayTime, 0};
    for (int i = 0; i < 2; i++) {
      const auto& view = layer->views[i];
      auto& part = view.subImage;
      auto rect = part.imageRect;
      const int slot = submittedEye(part.swapchain, eyes[0].chain, eyes[1].chain);
      if (slot < 0 || !eyes[slot].released ||
          part.imageArrayIndex || rect.offset.x || rect.offset.y ||
          rect.extent.width != 1280 || rect.extent.height != 768) {
        invalidate();
        return hud;
      }
      auto p = view.pose.position;
      auto q = view.pose.orientation;
      auto f = view.fov;
      float fx = W / (tanf(f.angleRight) - tanf(f.angleLeft)),
            fy = H / (tanf(f.angleUp) - tanf(f.angleDown));
      if (!(fx > 10 && fy > 10 &&
            fabsf(q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w - 1) < .001f)) {
        invalidate();
        return hud;
      }
      float vals[] = {p.x,
                      p.y,
                      p.z,
                      q.x,
                      q.y,
                      q.z,
                      q.w,
                      fx,
                      fy,
                      -fx * tanf(f.angleLeft),
                      fy * tanf(f.angleUp)};
      for (float a : vals)
        if (!std::isfinite(a)) {
          invalidate();
          return hud;
        }
      memcpy(h.eyes[i], vals, sizeof vals);
      eyes[slot].released = false;
    }
    if (InterlockedCompareExchange(&box->lock, 1, 0) == 0) {
      if (reset) {
        epoch = ++box->epoch;
        box->ready = 0;
        box->reply = {};
        reset = pendingReset = false;
      }
      reply = box->reply;
      InterlockedExchange(&box->lock, 0);
    } else if (reset) {
      invalidate();
      return hud;
    }
    h.epoch = epoch;
    harvest();
    if (writing && writing->mask == 3) {
      // Readback textures were filled by creation slot, poses by projection eye.
      if (layer->views[0].subImage.swapchain == eyes[1].chain)
        std::swap(writing->host[0], writing->host[1]);
      h.tick = lastCapture = writing->header.tick;
      writing->header = h;
      writing->queued = true;
    }
    writing = nullptr;
    // Samples were taken using the previous submission's eye mapping.
    const int submittedLeft = layer->views[0].subImage.swapchain == eyes[1].chain ? 1 : 0;
    auto mask = submittedLeft == leftSlot ? patches : 0;
    leftSlot = submittedLeft;
    patches = 0;
    if (hud->layerCount >= layers.size()) return hud;
    if (!markerAttempted) {
      markerAttempted = true;
      try {
        initGate();
        XrSwapchainCreateInfo info{XR_TYPE_SWAPCHAIN_CREATE_INFO};
        info.usageFlags =
            XR_SWAPCHAIN_USAGE_TRANSFER_DST_BIT | XR_SWAPCHAIN_USAGE_SAMPLED_BIT;
        info.width = info.height = 128;
        info.format = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
        info.faceCount = info.sampleCount = info.mipCount = info.arraySize = 1;
        xr(create(session, &info, &markerChain));
        textures = images(markerChain);
      } catch (...) {
        if (markerChain) destroy(markerChain);
        markerChain = {};
        return hud;
      }
    }
    return project(h, hud, mask, app->layerCount);
  }
};
#include "spatial_dispatch.inl"
}  // namespace spatial
