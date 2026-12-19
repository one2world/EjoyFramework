#pragma once
// =============================================================================
// UProfGcFormat.h
// Binary `.gca` (GC Alloc/Free Stream) wire format & shared C ABI contract
// shared by Plan A (unmodified Unity IL2CPP plugin), Plan B (BDWGC source hook),
// and the Rust `unity-bdwgc-tracker` replay/analysis engine.
//
// Zero dependency on Unity / IL2CPP / BDWGC headers.
// Cross-platform: iOS (arm64), Android (arm64-v8a / armeabi-v7a / x86_64),
// Windows (x64 MSVC / Clang-CL), macOS / Linux (for offline self-test).
// =============================================================================

#include <stdint.h>
#include <stddef.h>

#if defined(_WIN32) || defined(_WIN64)
  #define UPROF_GC_PLATFORM_WINDOWS 1
  #if defined(UPROF_GC_BUILD_SHARED)
    #define UPROF_GC_API extern "C" __declspec(dllexport)
  #else
    #define UPROF_GC_API extern "C" __declspec(dllexport)
  #endif
  #define UPROF_GC_CALL __cdecl
#else
  #define UPROF_GC_PLATFORM_POSIX 1
  #define UPROF_GC_API extern "C" __attribute__((visibility("default")))
  #define UPROF_GC_CALL
#endif

// -----------------------------------------------------------------------------
// `.gca` Binary Container Format (Little-Endian)
// -----------------------------------------------------------------------------
// File Header: 32 bytes
//   [0..4]   magic        = "UGCA" (0x41434755 LE)
//   [4..6]   version      = 1 (uint16_t)
//   [6]      mode         = 1 (Plan A: IL2CPP Profiler + MarkBit)
//                         | 2 (Plan B: BDWGC Reclaim/Disclaim/Free Hook)
//                         | 3 (Hybrid Plan A + Plan B)
//   [7]      platform     = 1 (iOS), 2 (Android), 3 (Windows), 4 (macOS), 5 (Linux)
//   [8]      ptr_size     = sizeof(void*) (4 or 8)
//   [9..12]  reserved0    = 0
//   [12..16] flags        = bit 0: sampling enabled, bit 1: callstacks enabled,
//                           bit 2: baseline enumerated, bit 3: fixed/uncollectable tracked
//   [16..24] sample_bytes = mean Poisson sampling interval in bytes (0 = 100% exact)
//   [24..32] start_unix_ms= capture start wall-clock timestamp (ms since epoch)
//
// Stream Records: sequence of `[uint8_t tag][uint8_t flags][uint16_t payload_len][payload...]`
//   (For variable-length records whose payload can exceed 64 KiB, `STACK_DEF` and `MODULE`
//    fit easily within uint16_t: max 64 frames * 8 bytes + 4 = 516 bytes).
// -----------------------------------------------------------------------------

enum UProfGcaConstants : uint32_t {
    UPROF_GCA_MAGIC   = 0x41434755u, // "UGCA" in little-endian
    UPROF_GCA_VERSION = 1u,
};

enum UProfGcaMode : uint8_t {
    UPROF_GCA_MODE_PLAN_A = 1,
    UPROF_GCA_MODE_PLAN_B = 2,
    UPROF_GCA_MODE_HYBRID = 3,
};

enum UProfGcaPlatform : uint8_t {
    UPROF_GCA_PLAT_UNKNOWN = 0,
    UPROF_GCA_PLAT_IOS     = 1,
    UPROF_GCA_PLAT_ANDROID = 2,
    UPROF_GCA_PLAT_WINDOWS = 3,
    UPROF_GCA_PLAT_MACOS   = 4,
    UPROF_GCA_PLAT_LINUX   = 5,
};

enum UProfGcaHeaderFlags : uint32_t {
    UPROF_GCA_FLAG_SAMPLING      = 1u << 0,
    UPROF_GCA_FLAG_CALLSTACKS    = 1u << 1,
    UPROF_GCA_FLAG_BASELINE      = 1u << 2,
    UPROF_GCA_FLAG_FIXED_TRACKED = 1u << 3,
};

enum UProfGcaRecordTag : uint8_t {
    UPROF_REC_TYPE_DEF  = 1, // Define type metadata (type_id -> namespace.name)
    UPROF_REC_STACK_DEF = 2, // Define interned callstack (stack_id -> frame IPs)
    UPROF_REC_MODULE    = 3, // Loaded executable/DLL module image range for offline symbolication
    UPROF_REC_ALLOC     = 4, // Exact allocation event (managed object, baseline, or raw GC block)
    UPROF_REC_FREE      = 5, // Exact reclamation / free event paired by `seq`
    UPROF_REC_GC_CYCLE  = 6, // GC cycle start/reclaim summary & heap watermark
    UPROF_REC_FRAME     = 7, // Unity frame / phase boundary marker (for A -> B -> A' windowing)
};

enum UProfGcaAllocKind : uint8_t {
    UPROF_ALLOC_MANAGED_OBJECT = 0, // Plan A/B normal C# reference/boxed object
    UPROF_ALLOC_MANAGED_PTRFREE= 1, // Atomic / pointer-free object (string, byte[], primitives)
    UPROF_ALLOC_MANAGED_VECTOR = 2, // Array / SZArray (`GC_gcj_vector_malloc`)
    UPROF_ALLOC_BASELINE_LIVE  = 3, // Pre-existing live object enumerated at session attach
    UPROF_ALLOC_RAW_GC         = 4, // Plan B internal BDWGC block without Il2CppClass
    UPROF_ALLOC_UNCOLLECTABLE  = 5, // Fixed / `GC_MALLOC_UNCOLLECTABLE` (`il2cpp_gc_alloc_fixed`)
};

enum UProfGcaFreeReason : uint8_t {
    UPROF_FREE_MARK_SWEEP      = 0, // Plan A: unmarked at `RECLAIM_END` (after `GC_finalize`)
    UPROF_FREE_RECLAIM_SWEEP   = 1, // Plan B: swept in `reclaim.c` / `GC_reclaim_block`
    UPROF_FREE_DISCLAIM        = 2, // Plan B: `GC_register_disclaim_proc` callback
    UPROF_FREE_EXPLICIT        = 3, // Explicit `GC_free` / `il2cpp_gc_free_fixed`
};

#pragma pack(push, 1)

struct UProfGcaFileHeader {
    uint32_t magic;          // UPROF_GCA_MAGIC ("UGCA")
    uint16_t version;        // UPROF_GCA_VERSION (1)
    uint8_t  mode;           // UProfGcaMode
    uint8_t  platform;       // UProfGcaPlatform
    uint8_t  ptr_size;       // 4 or 8
    uint8_t  reserved0[3];
    uint32_t flags;          // UProfGcaHeaderFlags
    uint64_t sample_bytes;   // 0 = exact every allocation, >0 = Poisson mean bytes
    uint64_t start_unix_ms;  // Wall-clock start ms
};

struct UProfGcaRecordHeader {
    uint8_t  tag;            // UProfGcaRecordTag
    uint8_t  subkind;        // Record-specific subkind (e.g. UProfGcaAllocKind / FreeReason)
    uint16_t payload_len;    // Payload byte length immediately following this 4-byte header
};

// Tag = UPROF_REC_TYPE_DEF (1)
// Followed immediately by `name_len` UTF-8 bytes (`Namespace.TypeName` or `<raw:kind>`).
struct UProfGcaTypeDefPayload {
    uint32_t type_id;
    uint32_t instance_size;
    uint16_t is_valuetype_or_array; // bit0: valuetype, bit1: array
    uint16_t name_len;
};

// Tag = UPROF_REC_STACK_DEF (2)
// Followed immediately by `frame_count * sizeof(uint64_t)` instruction pointers.
struct UProfGcaStackDefPayload {
    uint32_t stack_id;
    uint16_t frame_count;
    uint16_t reserved;
};

// Tag = UPROF_REC_MODULE (3)
// Followed immediately by `path_len` UTF-8 bytes and `uuid_len` ASCII hex build-id/UUID bytes.
struct UProfGcaModulePayload {
    uint64_t base_address;
    uint64_t size_bytes;
    uint16_t path_len;
    uint16_t uuid_len;
};

// Tag = UPROF_REC_ALLOC (4), subkind = UProfGcaAllocKind
struct UProfGcaAllocPayload {
    uint64_t seq;            // Monotonic unique allocation sequence ID (solves address reuse)
    uint64_t timestamp_us;   // Monotonic microseconds since session start
    uint64_t obj_addr;       // Heap object base pointer
    uint32_t req_size;       // Requested / C# object size (bytes)
    uint32_t slot_size;      // Actual BDWGC granule/size-class slot (`GC_size(obj)`)
    uint32_t type_id;        // Interned Type ID (0 if raw/unknown)
    uint32_t stack_id;       // Interned Stack ID (0 if callstacks disabled)
    uint32_t thread_id;      // OS thread hash / ID
    uint32_t gc_no;          // `GC_get_gc_no()` at allocation time
};

// Tag = UPROF_REC_FREE (5), subkind = UProfGcaFreeReason
struct UProfGcaFreePayload {
    uint64_t seq;            // Exact `seq` of the matching UPROF_REC_ALLOC record (`0` if untracked raw)
    uint64_t timestamp_us;   // Monotonic microseconds since session start
    uint64_t obj_addr;       // Reclaimed object base pointer
    uint32_t slot_size;      // Reclaimed slot size in bytes
    uint32_t gc_no;          // `GC_get_gc_no()` of the GC cycle that reclaimed this object
};

// Tag = UPROF_REC_GC_CYCLE (6), subkind = 0 (end of reclaim summary)
struct UProfGcaGcCyclePayload {
    uint64_t timestamp_us;      // Timestamp at `RECLAIM_END`
    uint64_t duration_us;       // Collection duration (`START` -> `RECLAIM_END`)
    uint64_t heap_size_bytes;   // `GC_get_heap_size()`
    uint64_t free_bytes;        // `GC_get_free_bytes()`
    uint64_t tracked_live_bytes;// Sum of `slot_size` in tracker live table after sweep
    uint64_t freed_in_cycle;    // Bytes freed in this GC cycle
    uint32_t gc_no;             // `GC_get_gc_no()`
    uint32_t freed_objects;     // Count of objects freed in this GC cycle
    uint32_t live_objects;      // Count of tracked live objects remaining
    uint8_t  is_full_gc;        // 1 if full mark-sweep, 0 if incremental/generational partial GC
    uint8_t  reserved[3];
};

// Tag = UPROF_REC_FRAME (7), subkind = 0 (frame tick) | 1 (named phase/scene checkpoint)
// Followed immediately by `label_len` UTF-8 bytes.
struct UProfGcaFramePayload {
    uint64_t timestamp_us;
    uint32_t frame_index;
    uint16_t label_len;
    uint16_t reserved;
};

#pragma pack(pop)

// Runtime snapshot of live counters queryable from C# UI / tests without flushing file
struct UProfGcRuntimeStats {
    uint32_t active;
    uint32_t mode;
    uint64_t total_alloc_count;
    uint64_t total_alloc_bytes;
    uint64_t total_free_count;
    uint64_t total_free_bytes;
    uint64_t current_live_count;
    uint64_t current_live_bytes;
    uint64_t peak_live_bytes;
    uint64_t gc_cycle_count;
    uint64_t dropped_events;
    uint64_t resolved_symbols_mask;
};
