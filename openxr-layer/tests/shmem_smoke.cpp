/**
 * Self-contained smoke test for ShmReader.
 *
 * Creates named shared memory directly (no Rust producer needed),
 * writes test data, and verifies ShmReader reads correct values.
 */

#include "../src/shmem_reader.h"

#include <cassert>
#include <chrono>
#include <cstdio>
#include <cstring>

static constexpr const wchar_t* TEST_SHM_NAME = L"Local\\JarvisVROverlayTest";
static constexpr const char* TEST_SHM_NAME_NARROW = "Local\\JarvisVROverlayTest";

static uint64_t now_ms() {
  auto now = std::chrono::system_clock::now();
  return static_cast<uint64_t>(
      std::chrono::duration_cast<std::chrono::milliseconds>(
          now.time_since_epoch())
          .count());
}

/// Helper: create SHM, map it, zero-fill, and write header fields.
static HANDLE createTestShm(ShmBlock** outBlock) {
  HANDLE hMapFile = CreateFileMappingW(
      INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE,
      0, sizeof(ShmBlock), TEST_SHM_NAME);
  assert(hMapFile != nullptr && "CreateFileMappingW failed");

  auto* block = static_cast<ShmBlock*>(
      MapViewOfFile(hMapFile, FILE_MAP_ALL_ACCESS, 0, 0, sizeof(ShmBlock)));
  assert(block != nullptr && "MapViewOfFile failed");

  // Zero the entire block
  std::memset(block, 0, sizeof(ShmBlock));

  // Write header
  block->header.magic = SHM_MAGIC;
  block->header.version = SHM_VERSION;
  block->header.heartbeat = now_ms();

  // Initialize triple-buffer indices to valid defaults (0, 1, 2)
  block->layout_buffer.read_index = 0;
  block->layout_buffer.ready_index = 1;
  block->layout_buffer.write_index = 2;

  block->atlas_buffer.read_index = 0;
  block->atlas_buffer.ready_index = 1;
  block->atlas_buffer.write_index = 2;

  *outBlock = block;
  return hMapFile;
}

static void cleanupTestShm(HANDLE hMapFile, ShmBlock* block) {
  if (block != nullptr) {
    UnmapViewOfFile(block);
  }
  if (hMapFile != nullptr) {
    CloseHandle(hMapFile);
  }
}

//--- Test cases ---

static void test_open_nonexistent() {
  std::printf("  test_open_nonexistent... ");

  ShmReader reader;
  bool opened = reader.open("Local\\JarvisVROverlayNonExistent_12345");
  assert(!opened && "Should fail to open non-existent SHM");
  assert(!reader.is_open());

  std::printf("PASS\n");
}

static void test_open_and_read_layout() {
  std::printf("  test_open_and_read_layout... ");

  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);

  // Write test layout data to slot 1 (the ready slot)
  block->layout_buffer.slots[1].widget_count = 2;
  block->layout_buffer.slots[1].widgets[0].source = 42;
  block->layout_buffer.slots[1].widgets[0].uv_rect[0] = 0.0f;
  block->layout_buffer.slots[1].widgets[0].uv_rect[1] = 0.0f;
  block->layout_buffer.slots[1].widgets[0].uv_rect[2] = 0.5f;
  block->layout_buffer.slots[1].widgets[0].uv_rect[3] = 0.5f;
  block->layout_buffer.slots[1].widgets[0].widget_kind = static_cast<uint8_t>(Subtitle);
  block->layout_buffer.slots[1].widgets[0].visibility = 1;
  block->layout_buffer.slots[1].widgets[1].source = 99;
  block->layout_buffer.slots[1].widgets[1].widget_kind = static_cast<uint8_t>(CommsCard);
  block->layout_buffer.slots[1].widgets[1].visibility = 1;

  // Open reader and read
  ShmReader reader;
  bool opened = reader.open(TEST_SHM_NAME_NARROW);
  assert(opened && "Should open test SHM");
  assert(reader.is_open());

  const LayoutDescriptor* layout = reader.read_layout();
  assert(layout != nullptr);
  assert(layout->widget_count == 2);
  assert(layout->widgets[0].source == 42);
  assert(layout->widgets[0].uv_rect[2] == 0.5f);
  assert(layout->widgets[0].widget_kind == static_cast<uint8_t>(Subtitle));
  assert(layout->widgets[1].source == 99);
  assert(layout->widgets[1].widget_kind == static_cast<uint8_t>(CommsCard));

  // First read should report changed
  assert(reader.layout_changed());

  // Reading again without producer publish -> same slot -> not changed
  const LayoutDescriptor* layout2 = reader.read_layout();
  assert(layout2 != nullptr);
  assert(!reader.layout_changed());

  reader.close();
  assert(!reader.is_open());

  cleanupTestShm(hMapFile, block);
  std::printf("PASS\n");
}

static void test_open_and_read_atlas() {
  std::printf("  test_open_and_read_atlas... ");

  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);

  // Write test atlas data to slot 1 (the ready slot)
  block->atlas_buffer.slots[1].header.width = ATLAS_WIDTH;
  block->atlas_buffer.slots[1].header.height = ATLAS_HEIGHT;
  block->atlas_buffer.slots[1].header.stride = ATLAS_WIDTH * ATLAS_BYTES_PER_PIXEL;
  block->atlas_buffer.slots[1].header.format = 87; // DXGI_FORMAT_B8G8R8A8_UNORM

  // Write a few test pixels at the beginning
  block->atlas_buffer.slots[1].pixels[0] = 0xAA;
  block->atlas_buffer.slots[1].pixels[1] = 0xBB;
  block->atlas_buffer.slots[1].pixels[2] = 0xCC;
  block->atlas_buffer.slots[1].pixels[3] = 0xFF;

  ShmReader reader;
  bool opened = reader.open(TEST_SHM_NAME_NARROW);
  assert(opened);

  auto [header, pixels] = reader.read_atlas();
  assert(header != nullptr);
  assert(pixels != nullptr);
  assert(header->width == ATLAS_WIDTH);
  assert(header->height == ATLAS_HEIGHT);
  assert(header->stride == ATLAS_WIDTH * ATLAS_BYTES_PER_PIXEL);
  assert(header->format == 87);
  assert(pixels[0] == 0xAA);
  assert(pixels[1] == 0xBB);
  assert(pixels[2] == 0xCC);
  assert(pixels[3] == 0xFF);

  assert(reader.atlas_changed());

  // Read again -> same slot -> not changed
  auto [header2, pixels2] = reader.read_atlas();
  assert(header2 != nullptr);
  assert(!reader.atlas_changed());

  reader.close();
  cleanupTestShm(hMapFile, block);
  std::printf("PASS\n");
}

static void test_is_alive_fresh() {
  std::printf("  test_is_alive_fresh... ");

  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);

  // Heartbeat was set to now in createTestShm
  ShmReader reader;
  reader.open(TEST_SHM_NAME_NARROW);
  assert(reader.is_alive() && "Fresh heartbeat should be alive");

  reader.close();
  cleanupTestShm(hMapFile, block);
  std::printf("PASS\n");
}

static void test_is_alive_stale() {
  std::printf("  test_is_alive_stale... ");

  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);

  // Set heartbeat to 10 seconds ago (stale)
  block->header.heartbeat = now_ms() - 10000;

  ShmReader reader;
  reader.open(TEST_SHM_NAME_NARROW);
  assert(!reader.is_alive() && "Stale heartbeat should not be alive");

  reader.close();
  cleanupTestShm(hMapFile, block);
  std::printf("PASS\n");
}

static void test_is_alive_not_open() {
  std::printf("  test_is_alive_not_open... ");

  ShmReader reader;
  assert(!reader.is_alive() && "Not-open reader should not be alive");

  std::printf("PASS\n");
}

static void test_read_returns_null_when_not_open() {
  std::printf("  test_read_returns_null_when_not_open... ");

  ShmReader reader;
  assert(reader.read_layout() == nullptr);

  auto [header, pixels] = reader.read_atlas();
  assert(header == nullptr);
  assert(pixels == nullptr);

  std::printf("PASS\n");
}

static void test_bad_magic_rejected() {
  std::printf("  test_bad_magic_rejected... ");

  // Create SHM with bad magic
  HANDLE hMapFile = CreateFileMappingW(
      INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE,
      0, sizeof(ShmBlock), L"Local\\JarvisVROverlayBadMagic");
  assert(hMapFile != nullptr);

  auto* block = static_cast<ShmBlock*>(
      MapViewOfFile(hMapFile, FILE_MAP_ALL_ACCESS, 0, 0, sizeof(ShmBlock)));
  assert(block != nullptr);
  std::memset(block, 0, sizeof(ShmBlock));
  block->header.magic = 0xDEADBEEF; // Wrong magic
  block->header.version = SHM_VERSION;

  ShmReader reader;
  bool opened = reader.open("Local\\JarvisVROverlayBadMagic");
  assert(!opened && "Bad magic should be rejected");
  assert(!reader.is_open());

  UnmapViewOfFile(block);
  CloseHandle(hMapFile);
  std::printf("PASS\n");
}

static void test_move_semantics() {
  std::printf("  test_move_semantics... ");

  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);

  block->layout_buffer.slots[1].widget_count = 5;

  ShmReader reader;
  reader.open(TEST_SHM_NAME_NARROW);
  assert(reader.is_open());

  // Move construct
  ShmReader reader2(std::move(reader));
  assert(!reader.is_open());
  assert(reader2.is_open());

  const LayoutDescriptor* layout = reader2.read_layout();
  assert(layout != nullptr);
  assert(layout->widget_count == 5);

  // Move assign
  ShmReader reader3;
  reader3 = std::move(reader2);
  assert(!reader2.is_open());
  assert(reader3.is_open());

  reader3.close();
  cleanupTestShm(hMapFile, block);
  std::printf("PASS\n");
}

int main() {
  std::printf("ShmReader smoke tests\n");

  test_open_nonexistent();
  test_open_and_read_layout();
  test_open_and_read_atlas();
  test_is_alive_fresh();
  test_is_alive_stale();
  test_is_alive_not_open();
  test_read_returns_null_when_not_open();
  test_bad_magic_rejected();
  test_move_semantics();

  std::printf("\nAll tests passed!\n");
  return 0;
}
