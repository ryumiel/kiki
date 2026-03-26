/*
 * VR Compositor Shared Memory Protocol
 *
 * This header is auto-generated from crates/kiki-vr-compositor/src/protocol.rs
 * using cbindgen. DO NOT EDIT MANUALLY.
 *
 * Protocol v4 layout:
 * - ShmHeader carries producer_session_id, latest_published_ref, and two
 *   fixed-role reservation fields.
 * - Four FrameSlot entries hold coherent atlas + layout snapshots.
 * - Slot-local seqlock markers guard snapshot validation.
 * - latest_published_ref packs frame_sequence and slot_index into one u64.
 */

#ifndef VR_COMPOSITOR_PROTOCOL_H
#define VR_COMPOSITOR_PROTOCOL_H

#pragma once

#include <stdbool.h>
#include <stdint.h>
#include <stdlib.h>

#define SHM_MAGIC 1330796106
#define SHM_VERSION 4
#define MAX_WIDGETS 32
#define ATLAS_WIDTH 2048
#define ATLAS_HEIGHT 2048
#define ATLAS_BYTES_PER_PIXEL 4
#define ATLAS_PIXEL_BYTES ((ATLAS_WIDTH * ATLAS_HEIGHT) * ATLAS_BYTES_PER_PIXEL)
#define FRAME_SLOT_COUNT 4
#define INVALID_FRAME_REF 0ULL
#define FRAME_REF_SLOT_BITS 8
#define FRAME_REF_SLOT_MASK ((1ULL << FRAME_REF_SLOT_BITS) - 1ULL)

typedef struct ShmHeader {
  uint32_t magic;
  uint32_t version;
  uint32_t flags;
  uint32_t _reserved0;
  uint64_t producer_session_id;
  uint64_t latest_published_ref;
  uint64_t openxr_reservation_ref;
  uint64_t preview_reservation_ref;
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

typedef struct FrameSlot {
  uint64_t write_seq_begin;
  uint64_t write_seq_end;
  uint64_t frame_ref;
  uint64_t frame_session_id;
  struct AtlasSlot atlas;
  struct LayoutDescriptor layout;
} FrameSlot;

typedef struct ShmBlock {
  struct ShmHeader header;
  struct FrameSlot slots[FRAME_SLOT_COUNT];
} ShmBlock;

typedef char ShmHeader_size_check[(sizeof(struct ShmHeader) == 48) ? 1 : -1];
typedef char WidgetEntry_size_check[(sizeof(struct WidgetEntry) == 40) ? 1 : -1];
typedef char LayoutDescriptor_size_check[(sizeof(struct LayoutDescriptor) == 1288) ? 1 : -1];
typedef char AtlasHeader_size_check[(sizeof(struct AtlasHeader) == 16) ? 1 : -1];
typedef char AtlasSlot_size_check[(sizeof(struct AtlasSlot) == 16777232) ? 1 : -1];
typedef char FrameSlot_size_check[(sizeof(struct FrameSlot) == 16778552) ? 1 : -1];
typedef char ShmBlock_size_check[(sizeof(struct ShmBlock) == 67114256) ? 1 : -1];

#endif /* VR_COMPOSITOR_PROTOCOL_H */

/*
 * Usage Notes:
 *
 * 1. Atomic fields:
 *    - producer_session_id, latest_published_ref, both reservation fields,
 *      and both slot seqlock markers must use sequentially consistent loads
 *      and stores in both Rust and C++.
 *
 * 2. Frame references:
 *    - frame_ref = (frame_sequence << FRAME_REF_SLOT_BITS) | slot_index
 *    - 0 is invalid; valid frame sequences start at 1 for each producer epoch.
 *
 * 3. Slot reuse:
 *    - The producer must not reuse the latest published slot or any slot named
 *      by a nonzero reservation field.
 *
 * 4. Epoch changes:
 *    - producer_session_id scopes frame sequence reuse and remap recovery.
 */