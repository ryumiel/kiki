#include "shmem_reader.h"

#include <cstring>

ShmReader::~ShmReader() {
  close();
}

ShmReader::ShmReader(ShmReader&& other) noexcept
    : m_hMapFile(other.m_hMapFile),
      m_shmBlock(other.m_shmBlock),
      m_lastLayoutReadyIndex(other.m_lastLayoutReadyIndex),
      m_lastAtlasReadyIndex(other.m_lastAtlasReadyIndex),
      m_layoutChanged(other.m_layoutChanged),
      m_atlasChanged(other.m_atlasChanged),
      m_lastHeartbeat(other.m_lastHeartbeat) {
  other.m_hMapFile = nullptr;
  other.m_shmBlock = nullptr;
}

ShmReader& ShmReader::operator=(ShmReader&& other) noexcept {
  if (this != &other) {
    close();
    m_hMapFile = other.m_hMapFile;
    m_shmBlock = other.m_shmBlock;
    m_lastLayoutReadyIndex = other.m_lastLayoutReadyIndex;
    m_lastAtlasReadyIndex = other.m_lastAtlasReadyIndex;
    m_layoutChanged = other.m_layoutChanged;
    m_atlasChanged = other.m_atlasChanged;
    m_lastHeartbeat = other.m_lastHeartbeat;
    other.m_hMapFile = nullptr;
    other.m_shmBlock = nullptr;
  }
  return *this;
}

bool ShmReader::open(const char* name) {
  if (m_shmBlock != nullptr) {
    return true; // already open
  }

  // Convert narrow name to wide string for OpenFileMappingW
  const int wideLen = MultiByteToWideChar(CP_UTF8, 0, name, -1, nullptr, 0);
  if (wideLen <= 0) {
    return false;
  }

  auto* wideName = new wchar_t[static_cast<size_t>(wideLen)];
  MultiByteToWideChar(CP_UTF8, 0, name, -1, wideName, wideLen);

  // Need read-write access: consumer swaps read_index <-> ready_index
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

  // Validate magic and version
  if (m_shmBlock->header.magic != SHM_MAGIC ||
      m_shmBlock->header.version != SHM_VERSION) {
    UnmapViewOfFile(m_shmBlock);
    m_shmBlock = nullptr;
    CloseHandle(m_hMapFile);
    m_hMapFile = nullptr;
    return false;
  }

  m_lastLayoutReadyIndex = 0xFF;
  m_lastAtlasReadyIndex = 0xFF;
  m_layoutChanged = false;
  m_atlasChanged = false;
  m_lastHeartbeat = 0;

  return true;
}

void ShmReader::close() {
  if (m_shmBlock != nullptr) {
    UnmapViewOfFile(m_shmBlock);
    m_shmBlock = nullptr;
  }
  if (m_hMapFile != nullptr) {
    CloseHandle(m_hMapFile);
    m_hMapFile = nullptr;
  }
  m_lastLayoutReadyIndex = 0xFF;
  m_lastAtlasReadyIndex = 0xFF;
  m_layoutChanged = false;
  m_atlasChanged = false;
  m_lastHeartbeat = 0;
}

const LayoutDescriptor* ShmReader::read_layout() {
  if (m_shmBlock == nullptr) {
    return nullptr;
  }

  auto& buffer = m_shmBlock->layout_buffer;
  std::atomic_ref<uint8_t> read_ref(buffer.read_index);
  std::atomic_ref<uint8_t> ready_ref(buffer.ready_index);

  uint8_t read = read_ref.load(std::memory_order_relaxed);
  uint8_t ready = ready_ref.load(std::memory_order_acquire);

  // Swap read <-> ready (consumer acquires the latest published slot)
  read_ref.store(ready, std::memory_order_release);
  ready_ref.store(read, std::memory_order_release);

  // Track dirty flag
  if (ready != m_lastLayoutReadyIndex) {
    m_layoutChanged = true;
    m_lastLayoutReadyIndex = ready;
  } else {
    m_layoutChanged = false;
  }

  return &buffer.slots[read_ref.load(std::memory_order_relaxed)];
}

std::pair<const AtlasHeader*, const uint8_t*> ShmReader::read_atlas() {
  if (m_shmBlock == nullptr) {
    return {nullptr, nullptr};
  }

  auto& buffer = m_shmBlock->atlas_buffer;
  std::atomic_ref<uint8_t> read_ref(buffer.read_index);
  std::atomic_ref<uint8_t> ready_ref(buffer.ready_index);

  uint8_t read = read_ref.load(std::memory_order_relaxed);
  uint8_t ready = ready_ref.load(std::memory_order_acquire);

  // Swap read <-> ready (consumer acquires the latest published slot)
  read_ref.store(ready, std::memory_order_release);
  ready_ref.store(read, std::memory_order_release);

  // Track dirty flag
  if (ready != m_lastAtlasReadyIndex) {
    m_atlasChanged = true;
    m_lastAtlasReadyIndex = ready;
  } else {
    m_atlasChanged = false;
  }

  const uint8_t slot = read_ref.load(std::memory_order_relaxed);
  return {&buffer.slots[slot].header, buffer.slots[slot].pixels};
}

bool ShmReader::is_alive() {
  if (m_shmBlock == nullptr) {
    return false;
  }

  std::atomic_ref<uint64_t> heartbeat_ref(
      const_cast<uint64_t&>(m_shmBlock->header.heartbeat));
  uint64_t current = heartbeat_ref.load(std::memory_order_acquire);

  bool alive = (current != m_lastHeartbeat);
  m_lastHeartbeat = current;
  return alive;
}

void ShmReader::write_consumer_heartbeat() {
  if (m_shmBlock == nullptr) {
    return;
  }

  std::atomic_ref<uint64_t> consumer_hb_ref(
      const_cast<uint64_t&>(m_shmBlock->header.consumer_heartbeat));
  uint64_t current = consumer_hb_ref.load(std::memory_order_relaxed);
  consumer_hb_ref.store(current + 1, std::memory_order_release);
}
