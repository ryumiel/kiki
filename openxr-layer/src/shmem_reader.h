#pragma once

#include <atomic>
#include <cstdint>
#include <utility>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include "protocol.h"

// C++ static_asserts matching protocol.h size checks
static_assert(sizeof(ShmHeader) == 48, "ShmHeader size mismatch");
static_assert(sizeof(WidgetEntry) == 40, "WidgetEntry size mismatch");
static_assert(sizeof(LayoutDescriptor) == 1288, "LayoutDescriptor size mismatch");
static_assert(sizeof(AtlasHeader) == 16, "AtlasHeader size mismatch");
static_assert(sizeof(AtlasSlot) == 16777232, "AtlasSlot size mismatch");
static_assert(std::atomic_ref<uint8_t>::is_always_lock_free,
              "atomic_ref<uint8_t> must be lock-free for triple-buffer");

/// Reads VR overlay data from named shared memory produced by vr-compositor.
///
/// Uses triple-buffer consumer acquire pattern with std::atomic_ref<uint8_t>
/// over the raw shared-memory indices. Single consumer only (not thread-safe).
class ShmReader {
public:
  ShmReader() = default;
  ~ShmReader();

  ShmReader(const ShmReader&) = delete;
  ShmReader& operator=(const ShmReader&) = delete;

  ShmReader(ShmReader&& other) noexcept;
  ShmReader& operator=(ShmReader&& other) noexcept;

  /// Opens an existing named shared memory section.
  /// @param name  The shared memory name, e.g. "Local\\JarvisVROverlay"
  /// @return true if mapping succeeded
  bool open(const char* name);

  /// Releases the shared memory mapping and handles.
  void close();

  /// Returns true if the shared memory is currently mapped.
  bool is_open() const { return m_shmBlock != nullptr; }

  /// Acquires the latest published layout from the triple-buffer.
  /// Returns nullptr if not open.
  const LayoutDescriptor* read_layout();

  /// Acquires the latest published atlas from the triple-buffer.
  /// Returns {nullptr, nullptr} if not open.
  std::pair<const AtlasHeader*, const uint8_t*> read_atlas();

  /// Checks if the producer heartbeat counter has changed since the last call.
  /// Returns false if the counter has not incremented (producer stalled/gone).
  bool is_alive();

  /// Increments the consumer heartbeat counter so the Rust producer can detect
  /// that the C++ overlay renderer is still alive.
  void write_consumer_heartbeat();

  /// Returns true if the layout ready_index changed since last read_layout().
  bool layout_changed() const { return m_layoutChanged; }

  /// Returns true if the atlas ready_index changed since last read_atlas().
  bool atlas_changed() const { return m_atlasChanged; }

private:
  HANDLE m_hMapFile{nullptr};
  ShmBlock* m_shmBlock{nullptr};

  uint8_t m_lastLayoutReadyIndex{0xFF};
  uint8_t m_lastAtlasReadyIndex{0xFF};
  bool m_layoutChanged{false};
  bool m_atlasChanged{false};
  uint64_t m_lastHeartbeat{0};
};
