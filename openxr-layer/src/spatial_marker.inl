ComPtr<ID3D11Texture2D> samples, marker;
ComPtr<ID3D11ShaderResourceView> sampleView;
ComPtr<ID3D11UnorderedAccessView> markerView;
ComPtr<ID3D11ComputeShader> visibility;
void initGate() {
  D3D11_TEXTURE2D_DESC d{50,
                         25,
                         1,
                         1,
                         DXGI_FORMAT_R8G8B8A8_UNORM,
                         {1, 0},
                         D3D11_USAGE_DEFAULT,
                         D3D11_BIND_SHADER_RESOURCE,
                         0,
                         0};
  checked(dev->CreateTexture2D(&d, nullptr, &samples));
  checked(dev->CreateShaderResourceView(samples.Get(), nullptr, &sampleView));
  d.Width = d.Height = 128;
  d.BindFlags = D3D11_BIND_UNORDERED_ACCESS;
  checked(dev->CreateTexture2D(&d, nullptr, &marker));
  checked(dev->CreateUnorderedAccessView(marker.Get(), nullptr, &markerView));
  const char* shader = R"(
Texture2D<float4> region:register(t0);
RWTexture2D<unorm float4> marker:register(u0);
groupshared uint lo[2],hi[2];
[numthreads(16,16,1)]
void main(uint i:SV_GroupIndex){
    if(i<2){lo[i]=255;hi[i]=0;}
    GroupMemoryBarrierWithGroupSync();
    for(uint j=i;j<1250;j+=256){
        uint e=j/625;
        uint g=(uint)round(region.Load(int3(e*25+j%25,(j%625)/25,0)).g*255);
        InterlockedMin(lo[e],g);
        InterlockedMax(hi[e],g);
    }
    GroupMemoryBarrierWithGroupSync();
    bool visible=min(hi[0]-lo[0],hi[1]-lo[1])>=28;
    for(uint k=i;k<16384;k+=256){
        int2 p=int2(k%128,k/128);
        int2 a=p-64;
        int r=a.x*a.x+a.y*a.y;
        marker[p]=visible && ((r>=2401 && r<=3364)||r<7)?float4(1,0,1,1):float4(0,0,0,0);
    }
})";
  ComPtr<ID3DBlob> blob, err;
  auto hr = D3DCompile(shader, strlen(shader), nullptr, nullptr, nullptr,
                       "main", "cs_5_0", 0, 0, &blob, &err);
  if (FAILED(hr) && err) fprintf(stderr, "%s", (char*)err->GetBufferPointer());
  checked(hr);
  checked(dev->CreateComputeShader(
      blob->GetBufferPointer(), blob->GetBufferSize(), nullptr, &visibility));
}

void drawMarker(ID3D11Texture2D* target) {
  commands->CSSetShader(visibility.Get(), nullptr, 0);
  commands->CSSetShaderResources(0, 1, sampleView.GetAddressOf());
  commands->CSSetUnorderedAccessViews(0, 1, markerView.GetAddressOf(), nullptr);
  commands->Dispatch(1, 1, 1);
  commands->CopyResource(target, marker.Get());
  execute();
}
const XrFrameEndInfo* project(const Header& h, const XrFrameEndInfo* hud,
                              int mask, uint32_t appCount) {
  if (!guarding) mask = 0;
  guarding = false;
  if (!markerChain || hud->layerCount >= layers.size() || reply.count > 8 ||
      reply.reserved || memcmp(reply.magic, "KSA1", 4) ||
      reply.epoch != epoch || reply.seq >= sequence || !reply.seq ||
      GetTickCount64() - reply.tick > 450)
    return hud;
  const Anchor* best = nullptr;
  float second = 1000;
  for (uint32_t j = 0; j < reply.count; j++) {
    auto& a = reply.entries[j];
    if (!a.id || a.category >= 80 ||
        !(a.confidence >= .6f && a.confidence <= 1 && a.support >= 5 &&
          a.distance >= 0 && a.distance <= .35f))
      continue;
    if (!best || a.distance < best->distance) {
      if (best) second = best->distance;
      best = &a;
    } else
      second = std::min(second, a.distance);
  }
  if (!best || second - best->distance < .03f) return hud;
  for (int e = 0; e < 2; e++) {
    auto p = h.eyes[e];
    float x = p[3], y = p[4], z = p[5], w = p[6];
    float a = best->x - p[0], b = best->y - p[1], c = best->z - p[2];
    float tx = 2 * (z * b - y * c), ty = 2 * (x * c - z * a),
          tz = 2 * (y * a - x * b);
    float depth = -(c + w * tz + y * tx - x * ty);
    float u = 2 * (p[9] + p[7] * (a + w * tx + z * ty - y * tz) / depth);
    float v = 2 * (p[10] - p[8] * (b + w * ty + x * tz - z * tx) / depth);
    if (!(depth > .25 && depth < 6 && u > 24 && u < 1256 && v > 24 && v < 744))
      return hud;
    if (fabsf(px[e] - u) > 12 || fabsf(py[e] - v) > 12) mask = 0;
    px[e] = int(u);
    py[e] = int(v);
  }
  guarding = true;
  if (guardId != best->id) {
    guardId = best->id;
    return hud;
  }
  if (mask != 3) return hud;
  if (!pending) {
    XrSwapchainImageAcquireInfo info{XR_TYPE_SWAPCHAIN_IMAGE_ACQUIRE_INFO};
    if (acquire(markerChain, &info, &markerIndex) != XR_SUCCESS) return hud;
    pending = true;
  }
  XrSwapchainImageWaitInfo wi{XR_TYPE_SWAPCHAIN_IMAGE_WAIT_INFO};
  if (wait(markerChain, &wi) != XR_SUCCESS) return hud;
  pending = false;
  XrSwapchainImageReleaseInfo ri{XR_TYPE_SWAPCHAIN_IMAGE_RELEASE_INFO};
  try {
    drawMarker(textures.at(markerIndex).texture);
  } catch (...) {
    release(markerChain, &ri);
    throw;
  }
  if (release(markerChain, &ri) != XR_SUCCESS) return hud;
  quad.space = space;
  quad.layerFlags = XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT;
  quad.eyeVisibility = XR_EYE_VISIBILITY_BOTH;
  quad.subImage = {markerChain, {{0, 0}, {128, 128}}, 0};
  quad.pose = {{h.eyes[0][3], h.eyes[0][4], h.eyes[0][5], h.eyes[0][6]},
               {best->x, best->y, best->z}};
  quad.size = {.21f, .21f};
  // Keep normal HUD widgets on top.
  const auto n = hud->layerCount;
  std::copy_n(hud->layers, appCount, layers.begin());
  layers[appCount] =
      reinterpret_cast<const XrCompositionLayerBaseHeader*>(&quad);
  for (uint32_t i = appCount; i < n; i++) layers[i + 1] = hud->layers[i];
  output = *hud;
  output.layers = layers.data();
  output.layerCount = n + 1;
  return &output;
}
