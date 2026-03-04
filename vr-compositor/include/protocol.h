/* 
 * VR Compositor Shared Memory Protocol
 * 
 * This header is auto-generated from vr-compositor/src/protocol.rs
 * using cbindgen. DO NOT EDIT MANUALLY.
 * 
 * Defines the repr(C) shared memory layout for VR overlay content:
 * - ShmHeader: metadata (magic, version, heartbeat, triple-buffer indices)
 * - TripleBuffer<T>: lock-free producer-consumer buffer with 3 slots
 * - WidgetEntry: per-widget layout descriptor (UV rect, cylinder placement)
 * - LayoutDescriptor: array of widgets with count
 * - AtlasHeader: bitmap metadata (width, height, stride, format)
 * - AtlasSlot: atlas header + inline pixel data
 * - ShmBlock: complete shared memory layout (header + layout buffer + atlas buffer)
 * 
 * Triple-buffer semantics:
 * - Producer: begin_write() -> modify slot -> publish() (atomic swap)
 * - Consumer: acquire() -> read slot (atomic swap)
 * - No locks, no mutexes -- lock-free SPSC (single producer, single consumer)
 * - Producer never blocks; consumer always gets most recent published data
 */


#ifndef VR_COMPOSITOR_PROTOCOL_H
#define VR_COMPOSITOR_PROTOCOL_H

#pragma once

#include <stdarg.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

#define SHM_MAGIC 1330796106

#define SHM_VERSION 3

#define MAX_WIDGETS 32

#define ATLAS_WIDTH 2048

#define ATLAS_HEIGHT 2048

#define ATLAS_BYTES_PER_PIXEL 4

#define ATLAS_PIXEL_BYTES ((ATLAS_WIDTH * ATLAS_HEIGHT) * ATLAS_BYTES_PER_PIXEL)







#define SUBTITLE_FONT_SIZE 34.0

#define TITLE_FONT_SIZE 30.0

#define BODY_FONT_SIZE 24.0

#define LABEL_FONT_SIZE 20.0

#define SUBTITLE_PADDING 18.0

#define CARD_PADDING 20.0

#define CHECKLIST_PADDING 20.0

#define SUBTITLE_MAX_WIDTH 1500

#define CARD_MAX_WIDTH 920

#define CHECKLIST_MAX_WIDTH 920

enum WidgetKind {
  Subtitle = 0,
  CommsCard = 1,
  Checklist = 2,
};

typedef struct TripleBufferMetadata {
  uint8_t read_index;
  uint8_t ready_index;
  uint8_t write_index;
  uint8_t reserved;
} TripleBufferMetadata;

typedef struct ShmHeader {
  uint32_t magic;
  uint32_t version;
  uint32_t flags;
  uint64_t heartbeat;
  struct TripleBufferMetadata layout_indices;
  struct TripleBufferMetadata atlas_indices;
  uint64_t consumer_heartbeat;
  uint64_t _pad;
} ShmHeader;

typedef struct WidgetEntry {
  uint32_t source;
  float uv_rect[4];
  float cylinder_placement[4];
  uint8_t slice_count;
  uint8_t widget_kind;
  uint8_t visibility;
  uint8_t reserved;
} WidgetEntry;

typedef struct LayoutDescriptor {
  uint32_t widget_count;
  float cylinder_radius_m;
  struct WidgetEntry widgets[MAX_WIDGETS];
} LayoutDescriptor;

typedef struct AtlasHeader {
  uint32_t width;
  uint32_t height;
  uint32_t stride;
  uint32_t format;
} AtlasHeader;

typedef struct AtlasSlot {
  struct AtlasHeader header;
  uint8_t pixels[ATLAS_PIXEL_BYTES];
} AtlasSlot;

typedef struct TripleBuffer_LayoutDescriptor {
  struct LayoutDescriptor slots[3];
  /* Atomic indices (use volatile reads/writes for cross-process synchronization) */
  uint8_t read_index;
  uint8_t ready_index;
  uint8_t write_index;
  uint8_t _padding;
} TripleBuffer_LayoutDescriptor;

typedef struct TripleBuffer_AtlasSlot {
  struct AtlasSlot slots[3];
  /* Atomic indices (use volatile reads/writes for cross-process synchronization) */
  uint8_t read_index;
  uint8_t ready_index;
  uint8_t write_index;
  uint8_t _padding;
} TripleBuffer_AtlasSlot;

typedef struct ShmBlock {
  struct ShmHeader header;
  struct TripleBuffer_LayoutDescriptor layout_buffer;
  struct TripleBuffer_AtlasSlot atlas_buffer;
} ShmBlock;


/* Compile-time size verification using typedef trick */
typedef char ShmHeader_size_check[(sizeof(struct ShmHeader) == 48) ? 1 : -1];
typedef char TripleBufferMetadata_size_check[(sizeof(struct TripleBufferMetadata) == 4) ? 1 : -1];
typedef char WidgetEntry_size_check[(sizeof(struct WidgetEntry) == 40) ? 1 : -1];
typedef char LayoutDescriptor_size_check[(sizeof(struct LayoutDescriptor) == 1288) ? 1 : -1];
typedef char AtlasHeader_size_check[(sizeof(struct AtlasHeader) == 16) ? 1 : -1];
typedef char AtlasSlot_size_check[(sizeof(struct AtlasSlot) == 16777232) ? 1 : -1];

#endif  /* VR_COMPOSITOR_PROTOCOL_H */

/* 
 * Usage Notes:
 * 
 * 1. Struct Sizes:
 *    - ShmHeader: 48 bytes
 *    - WidgetEntry: 40 bytes
 *    - LayoutDescriptor: 4 + 4 + (40 * 32) = 1288 bytes
 *    - AtlasHeader: 16 bytes
 *    - AtlasSlot: 16 + (2048 * 2048 * 4) = 16777232 bytes
 *    - ShmBlock: header + 3*layout + 3*atlas (total ~50MB)
 * 
 * 2. Alignment:
 *    - All structs are repr(C) with natural alignment
 *    - Field offsets are guaranteed by Rust compiler
 *    - Use static_assert(sizeof(ShmBlock) == EXPECTED_SIZE) to verify
 * 
 * 3. Memory Access:
 *    - Open shared memory: OpenFileMappingW(FILE_MAP_ALL_ACCESS, ...)
 *    - Map view: MapViewOfFile(..., FILE_MAP_ALL_ACCESS, ...)
 *    - Use volatile reads/writes for heartbeat counter
 * 
 * 4. Triple-Buffer Indices:
 *    - read_index: consumer's current read slot (0-2)
 *    - ready_index: producer's most recent published slot (0-2)
 *    - write_index: producer's current write slot (0-2)
 *    - Invariant: all three are distinct (0, 1, 2 in some order)
 */
