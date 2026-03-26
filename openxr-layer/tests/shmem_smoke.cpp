/**
 * Smoke tests for the protocol v4 OpenXR shared-memory reader.
 */

#include "../src/shmem_reader.h"

#include <cassert>
#include <cstdio>
#include <cstring>

static constexpr const wchar_t* TEST_SHM_NAME = L"Local\\KikiVROverlayTest";
static constexpr const char* TEST_SHM_NAME_NARROW = "Local\\KikiVROverlayTest";

static uint64_t pack_frame_ref(uint64_t frameSequence, size_t slotIndex) {
  return (frameSequence << FRAME_REF_SLOT_BITS) | static_cast<uint64_t>(slotIndex);
}

static HANDLE createTestShm(ShmBlock** outBlock) {
  HANDLE hMapFile = CreateFileMappingW(
      INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE,
      0, sizeof(ShmBlock), TEST_SHM_NAME);
  assert(hMapFile != nullptr && "CreateFileMappingW failed");

  auto* block = static_cast<ShmBlock*>(
      MapViewOfFile(hMapFile, FILE_MAP_ALL_ACCESS, 0, 0, sizeof(ShmBlock)));
  assert(block != nullptr && "MapViewOfFile failed");

  std::memset(block, 0, sizeof(ShmBlock));
  block->header.magic = SHM_MAGIC;
  block->header.version = SHM_VERSION;
  block->header.producer_session_id = 1;
  block->header.latest_published_ref = INVALID_FRAME_REF;
  block->header.openxr_reservation_ref = INVALID_FRAME_REF;
  block->header.preview_reservation_ref = INVALID_FRAME_REF;

  *outBlock = block;
  return hMapFile;
}

static void publish_slot(ShmBlock* block,
                         size_t slotIndex,
                         uint64_t frameSequence,
                         uint64_t sessionId,
                         const LayoutDescriptor& layout,
                         uint8_t pixelSeed) {
  assert(slotIndex < FRAME_SLOT_COUNT);
  FrameSlot& slot = block->slots[slotIndex];
  const uint64_t frameRef = pack_frame_ref(frameSequence, slotIndex);
  const uint64_t committedSeq = slot.write_seq_end + 2;
  const uint64_t writeSeq = committedSeq - 1;

  slot.write_seq_begin = writeSeq;
  slot.write_seq_end = writeSeq;
  slot.frame_ref = frameRef;
  slot.frame_session_id = sessionId;
  slot.atlas.header.width = ATLAS_WIDTH;
  slot.atlas.header.height = ATLAS_HEIGHT;
  slot.atlas.header.stride = ATLAS_WIDTH * ATLAS_BYTES_PER_PIXEL;
  slot.atlas.header.format = 87;
  std::memset(slot.atlas.pixels, pixelSeed, ATLAS_PIXEL_BYTES);
  slot.layout = layout;
  slot.write_seq_begin = committedSeq;
  slot.write_seq_end = committedSeq;
  block->header.latest_published_ref = frameRef;
}

static void cleanupTestShm(HANDLE hMapFile, ShmBlock* block) {
  if (block != nullptr) {
    UnmapViewOfFile(block);
  }
  if (hMapFile != nullptr) {
    CloseHandle(hMapFile);
  }
}

static LayoutDescriptor makeLayout(uint32_t widgetCount, uint32_t sourceBase) {
  LayoutDescriptor layout{};
  layout.widget_count = widgetCount;
  layout.cylinder_radius_m = 1.5f;
  layout.widgets[0].source = sourceBase;
  layout.widgets[0].widget_kind = 0;
  layout.widgets[0].visibility = 1;
  return layout;
}

static void test_open_nonexistent() {
  std::printf("  test_open_nonexistent... ");
  ShmReader reader;
  assert(!reader.open("Local\\KikiVROverlayNonExistent_12345"));
  assert(!reader.is_open());
  std::printf("PASS\n");
}

static void test_open_and_read_layout() {
  std::printf("  test_open_and_read_layout... ");
  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);

  publish_slot(block, 1, 1, 1, makeLayout(2, 42), 0x11);

  ShmReader reader;
  assert(reader.open(TEST_SHM_NAME_NARROW));
  const LayoutDescriptor* layout = reader.read_layout();
  assert(layout != nullptr);
  assert(layout->widget_count == 2);
  assert(layout->widgets[0].source == 42);
  assert(reader.layout_changed());

  const LayoutDescriptor* layout2 = reader.read_layout();
  assert(layout2 != nullptr);
  assert(!reader.layout_changed());

  reader.close();
  cleanupTestShm(hMapFile, block);
  std::printf("PASS\n");
}

static void test_open_and_read_atlas() {
  std::printf("  test_open_and_read_atlas... ");
  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);

  publish_slot(block, 2, 1, 1, makeLayout(1, 7), 0xAB);

  ShmReader reader;
  assert(reader.open(TEST_SHM_NAME_NARROW));
  const auto [header, pixels] = reader.read_atlas();
  assert(header != nullptr);
  assert(pixels != nullptr);
  assert(header->width == ATLAS_WIDTH);
  assert(header->format == 87);
  assert(pixels[0] == 0xAB);
  assert(reader.atlas_changed());

  const auto [header2, pixels2] = reader.read_atlas();
  assert(header2 != nullptr);
  assert(pixels2 != nullptr);
  assert(!reader.atlas_changed());

  reader.close();
  cleanupTestShm(hMapFile, block);
  std::printf("PASS\n");
}

static void test_epoch_change_invalidates_snapshot() {
  std::printf("  test_epoch_change_invalidates_snapshot... ");
  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);

  publish_slot(block, 0, 1, 1, makeLayout(1, 5), 0x22);

  ShmReader reader;
  assert(reader.open(TEST_SHM_NAME_NARROW));
  assert(reader.read_layout() != nullptr);
  assert(reader.layout_changed());

  block->header.producer_session_id = 2;
  block->header.latest_published_ref = INVALID_FRAME_REF;

  assert(reader.read_layout() == nullptr);

  reader.close();
  cleanupTestShm(hMapFile, block);
  std::printf("PASS\n");
}

static void test_epoch_republish_same_frame_ref_refreshes_snapshot() {
  std::printf("  test_epoch_republish_same_frame_ref_refreshes_snapshot... ");
  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);

  publish_slot(block, 0, 1, 1, makeLayout(1, 101), 0x10);

  ShmReader reader;
  assert(reader.open(TEST_SHM_NAME_NARROW));
  const LayoutDescriptor* first = reader.read_layout();
  assert(first != nullptr);
  assert(first->widgets[0].source == 101);
  assert(reader.layout_changed());

  block->header.producer_session_id = 2;
  block->header.latest_published_ref = INVALID_FRAME_REF;
  assert(reader.read_layout() == nullptr);

  publish_slot(block, 0, 1, 2, makeLayout(1, 202), 0x20);

  const LayoutDescriptor* second = reader.read_layout();
  assert(second != nullptr);
  assert(second->widgets[0].source == 202);
  assert(reader.layout_changed());

  const auto [atlasHeader, pixels] = reader.read_atlas();
  assert(atlasHeader != nullptr);
  assert(pixels != nullptr);
  assert(pixels[0] == 0x20);

  reader.close();
  cleanupTestShm(hMapFile, block);
  std::printf("PASS\n");
}

static void test_is_alive_tracks_new_publications() {
  std::printf("  test_is_alive_tracks_new_publications... ");
  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);

  publish_slot(block, 0, 1, 1, makeLayout(1, 9), 0x33);

  ShmReader reader;
  assert(reader.open(TEST_SHM_NAME_NARROW));
  assert(reader.is_alive());
  assert(!reader.is_alive());

  publish_slot(block, 1, 2, 1, makeLayout(1, 10), 0x44);
  assert(reader.is_alive());

  reader.close();
  cleanupTestShm(hMapFile, block);
  std::printf("PASS\n");
}

static void test_bad_magic_rejected() {
  std::printf("  test_bad_magic_rejected... ");

  HANDLE hMapFile = CreateFileMappingW(
      INVALID_HANDLE_VALUE, nullptr, PAGE_READWRITE,
      0, sizeof(ShmBlock), L"Local\\KikiVROverlayBadMagic");
  assert(hMapFile != nullptr);

  auto* block = static_cast<ShmBlock*>(
      MapViewOfFile(hMapFile, FILE_MAP_ALL_ACCESS, 0, 0, sizeof(ShmBlock)));
  assert(block != nullptr);
  std::memset(block, 0, sizeof(ShmBlock));
  block->header.magic = 0xDEADBEEF;
  block->header.version = SHM_VERSION;

  ShmReader reader;
  assert(!reader.open("Local\\KikiVROverlayBadMagic"));
  assert(!reader.is_open());

  UnmapViewOfFile(block);
  CloseHandle(hMapFile);
  std::printf("PASS\n");
}

static void test_move_semantics() {
  std::printf("  test_move_semantics... ");
  ShmBlock* block = nullptr;
  HANDLE hMapFile = createTestShm(&block);
  publish_slot(block, 3, 1, 1, makeLayout(5, 77), 0x55);

  ShmReader reader;
  assert(reader.open(TEST_SHM_NAME_NARROW));

  ShmReader reader2(std::move(reader));
  assert(!reader.is_open());
  assert(reader2.is_open());
  const LayoutDescriptor* layout = reader2.read_layout();
  assert(layout != nullptr);
  assert(layout->widget_count == 5);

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
  test_epoch_change_invalidates_snapshot();
  test_epoch_republish_same_frame_ref_refreshes_snapshot();
  test_is_alive_tracks_new_publications();
  test_bad_magic_rejected();
  test_move_semantics();

  std::printf("\nAll tests passed!\n");
  return 0;
}