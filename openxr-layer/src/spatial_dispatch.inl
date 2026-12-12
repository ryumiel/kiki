// The optional capture path accepts one D3D11 session and two color swapchains.
template <class F>
void update(F fn) noexcept {
  std::lock_guard lock(registry);
  if (auto s = active.lock(); s && !s->broken) {
    try {
      fn(*s);
    } catch (...) {
      s->broken = true;
    }
  }
}
XrResult XRAPI_CALL createChain(XrSession session,
                                const XrSwapchainCreateInfo* info,
                                XrSwapchain* out) {
  auto rc = createNext.load()(session, info, out);
  if (rc == XR_SUCCESS && info && out)
    update([&](Session& s) {
      if (s.session != session || !supported(*info)) return;
      for (auto& eye : s.eyes)
        if (!eye.chain) {
          eye.chain = *out;
          eye.images = s.images(*out);
          return;
        }
    });
  return rc;
}
XrResult XRAPI_CALL destroyChain(XrSwapchain c) {
  update([&](Session& s) {
    for (auto& e : s.eyes)
      if (e.chain == c) {
        s.invalidate();
        e = Eye{};
      }
  });
  return destroyNext.load()(c);
}
XrResult XRAPI_CALL acquireImage(XrSwapchain c,
                                 const XrSwapchainImageAcquireInfo* info,
                                 uint32_t* index) {
  auto rc = acquireNext.load()(c, info, index);
  if (rc == XR_SUCCESS && index)
    update([&](Session& s) {
      for (auto& e : s.eyes)
        if (e.chain == c) {
          if (*index >= e.images.size() || !e.acquired.push(*index)) {
            s.invalidate();
            s.broken = true;
            return;
          }
        }
    });
  return rc;
}
XrResult XRAPI_CALL waitImage(XrSwapchain c,
                              const XrSwapchainImageWaitInfo* info) {
  auto rc = waitNext.load()(c, info);
  if (rc == XR_SUCCESS)
    update([&](Session& s) {
      for (auto& e : s.eyes)
        if (e.chain == c) e.acquired.waited = true;
    });
  return rc;
}
XrResult XRAPI_CALL releaseImage(XrSwapchain c,
                                 const XrSwapchainImageReleaseInfo* info) {
  update([&](Session& s) {
    for (int i = 0; i < 2; i++)
      if (s.eyes[i].chain == c) {
        s.capture(i);
      }
  });
  auto rc = releaseNext.load()(c, info);
  update([&](Session& s) {
    for (auto& e : s.eyes)
      if (e.chain == c) {
        if (XR_SUCCEEDED(rc)) e.acquired.pop();
        else s.invalidate();
      }
  });
  return rc;
}
XrResult XRAPI_CALL createSceneSpace(XrSession session,
                                     const XrReferenceSpaceCreateInfo* info,
                                     XrSpace* out) {
  auto rc = createSpaceNext.load()(session, info, out);
  if (XR_SUCCEEDED(rc) && info && out)
    update([&](Session& s) {
      if (s.session == session) s.scene.remember(*out, info->referenceSpaceType);
    });
  return rc;
}
XrResult XRAPI_CALL destroySceneSpace(XrSpace space) {
  auto rc = destroySpaceNext.load()(space);
  if (XR_SUCCEEDED(rc))
    update([&](Session& s) {
      if (!s.scene.stable.erase(space)) return;
      if (s.locatedSpace == space) s.located = 0;
      if (s.space == space) {
        s.space = {};
        s.invalidate();
      }
    });
  return rc;
}
XrResult XRAPI_CALL locateViews(XrSession session, const XrViewLocateInfo* info,
                                XrViewState* state, uint32_t cap, uint32_t* n,
                                XrView* views) {
  auto rc = locateNext.load()(session, info, state, cap, n, views);
  update([&](Session& s) {
    if (s.session != session) return;
    if (rc == XR_SUCCESS && cap == 0) return;
    if (rc == XR_SUCCESS && info && state &&
        (state->viewStateFlags & 15) == 15 && n && *n == 2 && views &&
        cap >= 2) {
      s.located = info->displayTime;
      s.locatedSpace = info->space;
    } else {
      s.located = 0;
      s.invalidate();
    }
  });
  return rc;
}
XrResult XRAPI_CALL pollEvent(XrInstance instance, XrEventDataBuffer* event) {
  auto rc = pollNext.load()(instance, event);
  if (rc == XR_SUCCESS && event &&
      event->type == XR_TYPE_EVENT_DATA_REFERENCE_SPACE_CHANGE_PENDING)
    update([&](Session& s) {
      auto& change = *reinterpret_cast<const XrEventDataReferenceSpaceChangePending*>(event);
      if (!s.origin.schedule(s.session, change)) return;
      s.invalidate();
      s.located = 0;
    });
  return rc;
}
void intercept(XrInstance instance, const char* name,
               PFN_xrVoidFunction* fn) noexcept {
  if (!enabled || !fn || !*fn || !instance) return;
  std::lock_guard lock(registry);
  if (instanceId && instanceId != instance) return;
  instanceId = instance;
  auto hook = [&](const char* method, auto& next, auto replacement) {
    if (!strcmp(name, method)) {
      next.store(reinterpret_cast<decltype(replacement)>(*fn));
      *fn = reinterpret_cast<PFN_xrVoidFunction>(replacement);
    }
  };
  hook("xrCreateSwapchain", createNext, createChain);
  hook("xrDestroySwapchain", destroyNext, destroyChain);
  hook("xrAcquireSwapchainImage", acquireNext, acquireImage);
  hook("xrWaitSwapchainImage", waitNext, waitImage);
  hook("xrReleaseSwapchainImage", releaseNext, releaseImage);
  hook("xrCreateReferenceSpace", createSpaceNext, createSceneSpace);
  hook("xrDestroySpace", destroySpaceNext, destroySceneSpace);
  hook("xrLocateViews", locateNext, locateViews);
  hook("xrPollEvent", pollNext, pollEvent);
}
Owner start(XrInstance instance, XrSession session, ID3D11Device* device,
            PFN_xrGetInstanceProcAddr next, uint32_t capacity) noexcept try {
  if (!enabled || !next || !session || capacity < 2 || capacity > 4096)
    return {};
  auto name = key();
  if (name.empty()) return {};
  auto s = std::make_shared<Session>();
  s->mapping =
      OpenFileMappingW(FILE_MAP_READ | FILE_MAP_WRITE, FALSE, name.c_str());
  if (!s->mapping) {
    return {};
  }
  s->box = static_cast<Mailbox*>(MapViewOfFile(
      s->mapping, FILE_MAP_READ | FILE_MAP_WRITE, 0, 0, sizeof(Mailbox)));
  if (!s->box) return {};
  s->session = session;
  s->dev = device;
  device->GetImmediateContext(&s->ctx);
  auto fetch = [&](auto& ptr, const char* method) {
    xr(next(instance, method, reinterpret_cast<PFN_xrVoidFunction*>(&ptr)));
    if (!ptr) throw std::runtime_error("missing runtime method");
  };
  PFN_xrCreateSwapchain create{};
  fetch(create, "xrCreateSwapchain");
  fetch(s->enumerate, "xrEnumerateSwapchainImages");
  fetch(s->destroy, "xrDestroySwapchain");
  fetch(s->acquire, "xrAcquireSwapchainImage");
  fetch(s->release, "xrReleaseSwapchainImage");
  fetch(s->wait, "xrWaitSwapchainImage");
  s->init();
  s->layers.resize(capacity);
  XrSwapchainCreateInfo info{XR_TYPE_SWAPCHAIN_CREATE_INFO};
  info.usageFlags =
      XR_SWAPCHAIN_USAGE_TRANSFER_DST_BIT | XR_SWAPCHAIN_USAGE_SAMPLED_BIT;
  info.width = info.height = 128;
  info.format = DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
  info.faceCount = info.sampleCount = info.mipCount = info.arraySize = 1;
  xr(create(session, &info, &s->markerChain));
  s->textures = s->images(s->markerChain);
  std::lock_guard lock(registry);
  if (!active.expired() || (instanceId && instance != instanceId)) return {};
  instanceId = instance;
  active = s;
  return s;
} catch (...) {
  return {};
}
void retire(XrInstance instance) noexcept {
  std::lock_guard lock(registry);
  if (instanceId != instance) return;
  if (auto s = active.lock()) {
    s->invalidate();
    s->broken = true;
    // The runtime already destroyed all child handles with the instance.
    s->destroy = nullptr;
    active.reset();
  }
  instanceId = {};
}
void stop(XrSession session) noexcept {
  std::lock_guard lock(registry);
  if (auto s = active.lock(); s && s->session == session) {
    s->broken = true;
    active.reset();
    if (InterlockedCompareExchange(&s->box->lock, 1, 0) == 0) {
      s->box->epoch++;
      s->box->ready = 0;
      s->box->reply = {};
      InterlockedExchange(&s->box->lock, 0);
    }
  }
}
const XrFrameEndInfo* compose(const Owner& s, const XrFrameEndInfo* app,
                              const XrFrameEndInfo* hud) noexcept {
  if (!s) return hud;
  std::lock_guard lock(registry);
  if (!s->broken) {
    try {
      return s->frame(app, hud);
    } catch (...) {
      s->broken = true;
    }
  }
  return hud;
}
