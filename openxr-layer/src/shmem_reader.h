#pragma once

#include <atomic>
#include <cstdint>
#include <optional>
#include <span>
#include <utility>
#include <vector>

#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#ifndef NOMINMAX
#define NOMINMAX
#endif
#include <windows.h>

#include "protocol.h"

static_assert(sizeof(ShmHeader) == 48, "ShmHeader size mismatch");
static_assert(sizeof(WidgetEntry) == 40, "WidgetEntry size mismatch");
static_assert(sizeof(LayoutDescriptor) == 1288, "LayoutDescriptor size mismatch");
static_assert(sizeof(AtlasHeader) == 16, "AtlasHeader size mismatch");
static_assert(sizeof(AtlasSlot) == 16777232, "AtlasSlot size mismatch");
static_assert(sizeof(FrameSlot) == 16778552, "FrameSlot size mismatch");
static_assert(std::atomic_ref<uint64_t>::is_always_lock_free,
              "atomic_ref<uint64_t> must be lock-free for SHM atomics");

/// Reads VR overlay data from named shared memory produced by vr-compositor.
///
/// Copies the latest valid coherent v4 frame snapshot into local storage on demand.
class ShmReader {
public:
  ShmReader();
  ~ShmReader();

  ShmReader(const ShmReader&) = delete;
  ShmReader& operator=(const ShmReader&) = delete;

  ShmReader(ShmReader&& other) noexcept;
  ShmReader& operator=(ShmReader&& other) noexcept;

  bool open(const char* name);
  void close();

  bool is_open() const { return m_shmBlock != nullptr; }

  struct FrameView {
    uint64_t sessionId;
    uint64_t frameRef;
    const AtlasHeader& atlas;
    std::span<const uint8_t> pixels;
    const LayoutDescriptor& layout;
  };

  // Borrows the local snapshot until the next read, move or close.
  std::optional<FrameView> read_frame();

  const LayoutDescriptor* read_layout();
  std::pair<const AtlasHeader*, const uint8_t*> read_atlas();

  bool is_alive();
  void write_consumer_heartbeat();

  bool layout_changed();
  bool atlas_changed();

private:
  void ensure_snapshot_storage();
  bool refresh_snapshot();
  bool copy_latest_frame();
  bool validate_slot_snapshot(const FrameSlot& slot,
                              uint64_t frameRef,
                              uint64_t sessionId,
                              uint64_t beginSeq,
                              uint64_t endSeq) const;
  std::atomic_ref<uint64_t> reservation_ref() const;
  static bool decode_frame_ref(uint64_t frameRef, uint64_t* frameSequence, size_t* slotIndex);
  static void spin_wait(size_t attempt);

  HANDLE m_hMapFile{nullptr};
  ShmBlock* m_shmBlock{nullptr};
  LayoutDescriptor m_layoutSnapshot{};
  AtlasHeader m_atlasHeaderSnapshot{};
  std::vector<uint8_t> m_atlasPixelsSnapshot;
  uint64_t m_cachedSessionId{0};
  uint64_t m_cachedFrameRef{INVALID_FRAME_REF};
  uint64_t m_lastObservedFrameRef{INVALID_FRAME_REF};
  bool m_layoutChangedPending{false};
  bool m_atlasChangedPending{false};
};
