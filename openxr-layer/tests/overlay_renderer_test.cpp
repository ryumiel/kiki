#include "overlay_renderer.h"

#include <cstdio>
#include <cstdlib>
#include <string>
#include <wrl/client.h>

using Microsoft::WRL::ComPtr;

#define CHECK(condition) do { if (!(condition)) { \
  std::fprintf(stderr, "CHECK failed: %s (%s:%d)\n", #condition, __FILE__, __LINE__); \
  std::exit(EXIT_FAILURE); \
} } while (false)

namespace {
ShmBlock* block;
enum class Failure { None, Acquire, Wait, Release };
Failure failure = Failure::None;
bool publishDuringRelease = true;
unsigned acquisitions = 0;
bool acquired = false;
bool waited = false;

// Encode the frame in the red channel, atlas dimensions and widget height
// independently so that either a stale header or a stale layout is visible.
void publish(uint32_t marker, uint64_t session = 1) {
  const uint32_t index = marker % FRAME_SLOT_COUNT;
  auto& slot = block->slots[index];
  const uint64_t ref = (uint64_t(marker) << FRAME_REF_SLOT_BITS) | index;
  slot.write_seq_begin = slot.write_seq_end = 1;
  slot.frame_ref = ref;
  slot.frame_session_id = session;
  slot.atlas.header.width = marker;
  slot.atlas.header.height = marker + 1;
  slot.atlas.header.stride = marker * 4;
  slot.atlas.header.format = 1;
  slot.atlas.pixels[0] = static_cast<uint8_t>(marker + session);
  slot.atlas.pixels[3] = 255;
  slot.layout.widget_count = 1;
  auto& widget = slot.layout.widgets[0];
  widget.visibility = 1;
  widget.cylinder_placement[1] = static_cast<float>(marker + session);
  widget.cylinder_placement[2] = 1;
  widget.uv_rect[2] = widget.uv_rect[3] = 1;
  slot.write_seq_begin = slot.write_seq_end = 2;
  block->header.producer_session_id = session;
  block->header.latest_published_ref = ref;
}

XrResult XRAPI_CALL acquire(XrSwapchain, const XrSwapchainImageAcquireInfo*, uint32_t* index) {
  CHECK(!acquired);
  ++acquisitions;
  if (failure == Failure::Acquire) return XR_ERROR_RUNTIME_FAILURE;
  acquired = true;
  *index = 0;
  return XR_SUCCESS;
}

XrResult XRAPI_CALL waitImage(XrSwapchain, const XrSwapchainImageWaitInfo*) {
  CHECK(acquired && !waited);
  if (failure == Failure::Wait) return XR_TIMEOUT_EXPIRED;
  waited = true;
  return XR_SUCCESS;
}

XrResult XRAPI_CALL release(XrSwapchain, const XrSwapchainImageReleaseInfo*) {
  CHECK(acquired && waited);
  if (failure == Failure::Release) return XR_ERROR_RUNTIME_FAILURE;
  acquired = waited = false;
  if (publishDuringRelease) {
    CHECK(block->header.openxr_reservation_ref == INVALID_FRAME_REF);
    publish(2);
    publishDuringRelease = false;
  }
  return XR_SUCCESS;
}
} // namespace

int main() {
  const auto name = "Local\\KikiRendererTest_" + std::to_string(GetCurrentProcessId());
  HANDLE mapping = CreateFileMappingA(INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE,
                                      0, sizeof(ShmBlock), name.c_str());
  CHECK(mapping && GetLastError() != ERROR_ALREADY_EXISTS);
  block = static_cast<ShmBlock*>(MapViewOfFile(mapping, FILE_MAP_ALL_ACCESS, 0, 0, sizeof(ShmBlock)));
  CHECK(block);
  block->header.magic = SHM_MAGIC;
  block->header.version = SHM_VERSION;
  publish(1);
  ShmReader reader;
  CHECK(reader.open(name.c_str()));

  ComPtr<ID3D11Device> device;
  ComPtr<ID3D11DeviceContext> context;
  CHECK(SUCCEEDED(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_WARP, nullptr, 0, nullptr, 0,
                                    D3D11_SDK_VERSION, &device, nullptr, &context)));
  D3D11_TEXTURE2D_DESC desc{};
  desc.Width = desc.Height = 8;
  desc.MipLevels = desc.ArraySize = desc.SampleDesc.Count = 1;
  desc.Format = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
  ComPtr<ID3D11Texture2D> image, staging;
  CHECK(SUCCEEDED(device->CreateTexture2D(&desc, nullptr, &image)));
  desc.Usage = D3D11_USAGE_STAGING;
  desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
  CHECK(SUCCEEDED(device->CreateTexture2D(&desc, nullptr, &staging)));

  OverlayRenderer renderer(device.Get(), context.Get(), XR_NULL_HANDLE,
                           reinterpret_cast<XrSwapchain>(1), XR_NULL_HANDLE, 4, desc.Format,
                           acquire, waitImage, release, {image.Get()});
  XrFrameEndInfo app{XR_TYPE_FRAME_END_INFO};
  auto checkFrame = [&](int marker, int session = 1) {
    const auto* result = renderer.render_frame(reader, &app);
    CHECK(!acquired && result->layerCount == 1);
    CHECK(result->layers[0]->type == XR_TYPE_COMPOSITION_LAYER_QUAD);
    const auto* quad = reinterpret_cast<const XrCompositionLayerQuad*>(result->layers[0]);
    CHECK(quad->subImage.imageRect.extent.width == marker);
    CHECK(quad->subImage.imageRect.extent.height == marker + 1);
    CHECK(quad->pose.position.y == marker + session);
    context->CopyResource(staging.Get(), image.Get());
    D3D11_MAPPED_SUBRESOURCE mapped{};
    CHECK(SUCCEEDED(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &mapped)));
    CHECK(static_cast<const uint8_t*>(mapped.pData)[0] == marker + session);
    context->Unmap(staging.Get(), 0);
  };

  checkFrame(1); // Frame 2 was published inside release, after UpdateSubresource.
  checkFrame(2);
  checkFrame(2);
  CHECK(acquisitions == 2);
  int marker = 2;
  for (auto stage : {Failure::Acquire, Failure::Wait, Failure::Release}) {
    publish(++marker);
    failure = stage;
    CHECK(renderer.render_frame(reader, &app) == &app);
    failure = Failure::None;
    checkFrame(marker); // Retry without publishing.
  }
  publish(marker, 2); // Reused frame reference in a new producer epoch.
  checkFrame(marker, 2);
  reader.close();
  UnmapViewOfFile(block);
  CloseHandle(mapping);
}
