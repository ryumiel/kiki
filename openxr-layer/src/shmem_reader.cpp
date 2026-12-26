#include "shmem_reader.h"

#include <chrono>
#include <cstring>
#include <thread>

namespace {

constexpr size_t kMaxAcquireAttempts = 8;
constexpr size_t kYieldAfterAttempts = 2;
constexpr size_t kSleepAfterAttempts = 5;
constexpr auto kSleepDuration = std::chrono::microseconds(50);

} // namespace

ShmReader::ShmReader() : m_atlasPixelsSnapshot(ATLAS_PIXEL_BYTES, 0) {}

ShmReader::~ShmReader() {
  close();
}

ShmReader::ShmReader(ShmReader&& other) noexcept
    : m_hMapFile(other.m_hMapFile),
      m_shmBlock(other.m_shmBlock),
      m_layoutSnapshot(other.m_layoutSnapshot),
      m_atlasHeaderSnapshot(other.m_atlasHeaderSnapshot),
      m_atlasPixelsSnapshot(std::move(other.m_atlasPixelsSnapshot)),
      m_cachedSessionId(other.m_cachedSessionId),
      m_cachedFrameRef(other.m_cachedFrameRef),
      m_lastObservedFrameRef(other.m_lastObservedFrameRef),
      m_layoutChangedPending(other.m_layoutChangedPending),
      m_atlasChangedPending(other.m_atlasChangedPending) {
  other.m_hMapFile = nullptr;
  other.m_shmBlock = nullptr;
  other.ensure_snapshot_storage();
  other.m_cachedSessionId = 0;
  other.m_cachedFrameRef = INVALID_FRAME_REF;
  other.m_lastObservedFrameRef = INVALID_FRAME_REF;
  other.m_layoutChangedPending = false;
  other.m_atlasChangedPending = false;
}

ShmReader& ShmReader::operator=(ShmReader&& other) noexcept {
  if (this != &other) {
    close();
    m_hMapFile = other.m_hMapFile;
    m_shmBlock = other.m_shmBlock;
    m_layoutSnapshot = other.m_layoutSnapshot;
    m_atlasHeaderSnapshot = other.m_atlasHeaderSnapshot;
    m_atlasPixelsSnapshot = std::move(other.m_atlasPixelsSnapshot);
    m_cachedSessionId = other.m_cachedSessionId;
    m_cachedFrameRef = other.m_cachedFrameRef;
    m_lastObservedFrameRef = other.m_lastObservedFrameRef;
    m_layoutChangedPending = other.m_layoutChangedPending;
    m_atlasChangedPending = other.m_atlasChangedPending;
    other.m_hMapFile = nullptr;
    other.m_shmBlock = nullptr;
    other.ensure_snapshot_storage();
    other.m_cachedSessionId = 0;
    other.m_cachedFrameRef = INVALID_FRAME_REF;
    other.m_lastObservedFrameRef = INVALID_FRAME_REF;
    other.m_layoutChangedPending = false;
    other.m_atlasChangedPending = false;
  }
  return *this;
}

bool ShmReader::open(const char* name) {
  if (m_shmBlock != nullptr) {
    return true;
  }

  ensure_snapshot_storage();

  const int wideLen = MultiByteToWideChar(CP_UTF8, 0, name, -1, nullptr, 0);
  if (wideLen <= 0) {
    return false;
  }

  auto* wideName = new wchar_t[static_cast<size_t>(wideLen)];
  const int convertedLen =
      MultiByteToWideChar(CP_UTF8, 0, name, -1, wideName, wideLen);
  if (convertedLen <= 0) {
    delete[] wideName;
    return false;
  }

  m_hMapFile = OpenFileMappingW(FILE_MAP_ALL_ACCESS, FALSE, wideName);
  delete[] wideName;
  if (m_hMapFile == nullptr) {
    return false;
  }

  void* pBuf = MapViewOfFile(m_hMapFile, FILE_MAP_ALL_ACCESS, 0, 0, sizeof(ShmBlock));
  if (pBuf == nullptr) {
    CloseHandle(m_hMapFile);
    m_hMapFile = nullptr;
    return false;
  }

  m_shmBlock = static_cast<ShmBlock*>(pBuf);
  if (m_shmBlock->header.magic != SHM_MAGIC ||
      m_shmBlock->header.version != SHM_VERSION) {
    UnmapViewOfFile(m_shmBlock);
    m_shmBlock = nullptr;
    CloseHandle(m_hMapFile);
    m_hMapFile = nullptr;
    return false;
  }

  m_cachedFrameRef = INVALID_FRAME_REF;
  m_cachedSessionId = 0;
  m_lastObservedFrameRef = INVALID_FRAME_REF;
  m_layoutChangedPending = false;
  m_atlasChangedPending = false;
  return true;
}

void ShmReader::ensure_snapshot_storage() {
  if (m_atlasPixelsSnapshot.size() != ATLAS_PIXEL_BYTES) {
    m_atlasPixelsSnapshot.assign(ATLAS_PIXEL_BYTES, 0);
  }
}

void ShmReader::close() {
  if (m_shmBlock != nullptr) {
    reservation_ref().store(INVALID_FRAME_REF, std::memory_order_seq_cst);
    UnmapViewOfFile(m_shmBlock);
    m_shmBlock = nullptr;
  }
  if (m_hMapFile != nullptr) {
    CloseHandle(m_hMapFile);
    m_hMapFile = nullptr;
  }
  m_cachedFrameRef = INVALID_FRAME_REF;
  m_cachedSessionId = 0;
  m_lastObservedFrameRef = INVALID_FRAME_REF;
  m_layoutChangedPending = false;
  m_atlasChangedPending = false;
}

std::optional<ShmReader::FrameView> ShmReader::read_frame() {
  if (!refresh_snapshot()) {
    return std::nullopt;
  }
  return FrameView{m_cachedSessionId, m_cachedFrameRef, m_atlasHeaderSnapshot,
                   m_atlasPixelsSnapshot, m_layoutSnapshot};
}

const LayoutDescriptor* ShmReader::read_layout() {
  if (!refresh_snapshot()) {
    return nullptr;
  }
  return &m_layoutSnapshot;
}

std::pair<const AtlasHeader*, const uint8_t*> ShmReader::read_atlas() {
  if (!refresh_snapshot()) {
    return {nullptr, nullptr};
  }
  return {&m_atlasHeaderSnapshot, m_atlasPixelsSnapshot.data()};
}

bool ShmReader::is_alive() {
  if (m_shmBlock == nullptr) {
    return false;
  }

  const uint64_t current = std::atomic_ref<uint64_t>(m_shmBlock->header.latest_published_ref)
                               .load(std::memory_order_seq_cst);
  const bool alive = current != INVALID_FRAME_REF && current != m_lastObservedFrameRef;
  m_lastObservedFrameRef = current;
  return alive;
}

void ShmReader::write_consumer_heartbeat() {
  // Protocol v4 no longer exposes a dedicated consumer heartbeat field.
}

bool ShmReader::layout_changed() {
  const bool changed = m_layoutChangedPending;
  m_layoutChangedPending = false;
  return changed;
}

bool ShmReader::atlas_changed() {
  const bool changed = m_atlasChangedPending;
  m_atlasChangedPending = false;
  return changed;
}

bool ShmReader::refresh_snapshot() {
  if (m_shmBlock == nullptr) {
    return false;
  }

  const uint64_t currentSessionId =
      std::atomic_ref<uint64_t>(m_shmBlock->header.producer_session_id)
          .load(std::memory_order_seq_cst);
  const uint64_t latestFrameRef =
      std::atomic_ref<uint64_t>(m_shmBlock->header.latest_published_ref)
          .load(std::memory_order_seq_cst);

  if (currentSessionId == 0 || latestFrameRef == INVALID_FRAME_REF) {
    reservation_ref().store(INVALID_FRAME_REF, std::memory_order_seq_cst);
    m_cachedSessionId = currentSessionId;
    m_cachedFrameRef = INVALID_FRAME_REF;
    return false;
  }

  if (currentSessionId == m_cachedSessionId && latestFrameRef == m_cachedFrameRef) {
    return true;
  }

  return copy_latest_frame();
}

bool ShmReader::copy_latest_frame() {
  for (size_t attempt = 0; attempt < kMaxAcquireAttempts; ++attempt) {
    const uint64_t sessionId =
        std::atomic_ref<uint64_t>(m_shmBlock->header.producer_session_id)
            .load(std::memory_order_seq_cst);
    const uint64_t frameRef =
        std::atomic_ref<uint64_t>(m_shmBlock->header.latest_published_ref)
            .load(std::memory_order_seq_cst);

    uint64_t frameSequence = 0;
    size_t slotIndex = 0;
    if (sessionId == 0 || !decode_frame_ref(frameRef, &frameSequence, &slotIndex)) {
      reservation_ref().store(INVALID_FRAME_REF, std::memory_order_seq_cst);
      return false;
    }

    reservation_ref().store(frameRef, std::memory_order_seq_cst);

    const uint64_t confirmedSessionId =
        std::atomic_ref<uint64_t>(m_shmBlock->header.producer_session_id)
            .load(std::memory_order_seq_cst);
    const uint64_t confirmedFrameRef =
        std::atomic_ref<uint64_t>(m_shmBlock->header.latest_published_ref)
            .load(std::memory_order_seq_cst);
    if (confirmedSessionId != sessionId || confirmedFrameRef != frameRef) {
      reservation_ref().store(INVALID_FRAME_REF, std::memory_order_seq_cst);
      spin_wait(attempt);
      continue;
    }

    const FrameSlot& slot = m_shmBlock->slots[slotIndex];
    const auto beginRef = std::atomic_ref<uint64_t>(const_cast<uint64_t&>(slot.write_seq_begin));
    const auto endRef = std::atomic_ref<uint64_t>(const_cast<uint64_t&>(slot.write_seq_end));
    const uint64_t beginSeq = beginRef.load(std::memory_order_seq_cst);
    const uint64_t endSeq = endRef.load(std::memory_order_seq_cst);

    AtlasHeader atlasHeader = slot.atlas.header;
    std::memcpy(m_atlasPixelsSnapshot.data(), slot.atlas.pixels, ATLAS_PIXEL_BYTES);
    LayoutDescriptor layout = slot.layout;
    const uint64_t slotFrameRef = slot.frame_ref;
    const uint64_t slotSessionId = slot.frame_session_id;

    const uint64_t confirmedBeginSeq = beginRef.load(std::memory_order_seq_cst);
    const uint64_t confirmedEndSeq = endRef.load(std::memory_order_seq_cst);
    const uint64_t liveSessionId =
        std::atomic_ref<uint64_t>(m_shmBlock->header.producer_session_id)
            .load(std::memory_order_seq_cst);
    const uint64_t liveReservation = reservation_ref().load(std::memory_order_seq_cst);

    if (beginSeq == confirmedBeginSeq && endSeq == confirmedEndSeq &&
        validate_slot_snapshot(slot, frameRef, sessionId, beginSeq, endSeq) &&
        slotFrameRef == frameRef && slotSessionId == sessionId &&
        liveSessionId == sessionId && liveReservation == frameRef) {
      const bool changed = sessionId != m_cachedSessionId || frameRef != m_cachedFrameRef;
      m_cachedSessionId = sessionId;
      m_cachedFrameRef = frameRef;
      m_lastObservedFrameRef = frameRef;
      m_atlasHeaderSnapshot = atlasHeader;
      m_layoutSnapshot = layout;
      m_layoutChangedPending = changed;
      m_atlasChangedPending = changed;
      reservation_ref().store(INVALID_FRAME_REF, std::memory_order_seq_cst);
      return true;
    }

    // The attempted copy overwrote the pixels, even if validation failed.
    m_cachedFrameRef = INVALID_FRAME_REF;
    reservation_ref().store(INVALID_FRAME_REF, std::memory_order_seq_cst);
    spin_wait(attempt);
  }

  return false;
}

bool ShmReader::validate_slot_snapshot(const FrameSlot& slot,
                                       uint64_t frameRef,
                                       uint64_t sessionId,
                                       uint64_t beginSeq,
                                       uint64_t endSeq) const {
  return beginSeq == endSeq && beginSeq % 2 == 0 && slot.frame_ref == frameRef &&
         slot.frame_session_id == sessionId;
}

std::atomic_ref<uint64_t> ShmReader::reservation_ref() const {
  // This reader is the OpenXR consumer, so it always owns the OpenXR
  // reservation field. A second reader role would need explicit role-aware
  // routing here rather than silently reusing this method.
  return std::atomic_ref<uint64_t>(m_shmBlock->header.openxr_reservation_ref);
}

bool ShmReader::decode_frame_ref(uint64_t frameRef,
                                 uint64_t* frameSequence,
                                 size_t* slotIndex) {
  if (frameRef == INVALID_FRAME_REF) {
    return false;
  }

  const size_t decodedSlot = static_cast<size_t>(frameRef & FRAME_REF_SLOT_MASK);
  const uint64_t decodedSequence = frameRef >> FRAME_REF_SLOT_BITS;
  if (decodedSlot >= FRAME_SLOT_COUNT || decodedSequence == 0) {
    return false;
  }

  *frameSequence = decodedSequence;
  *slotIndex = decodedSlot;
  return true;
}

void ShmReader::spin_wait(size_t attempt) {
  std::atomic_signal_fence(std::memory_order_seq_cst);
  if (attempt >= kYieldAfterAttempts) {
    std::this_thread::yield();
  }
  if (attempt >= kSleepAfterAttempts) {
    std::this_thread::sleep_for(kSleepDuration);
  }
}
