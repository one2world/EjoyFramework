#pragma once
/* =============================================================================
 * uprof_bdwgc_hook.h
 * Pure C89/C99/C++ Header for Plan B: Direct BDWGC Source Instrumentation
 *
 * ZERO dependency on BDWGC internal typedefs (`ptr_t`, `word`, `hdr`, etc.)
 * or IL2CPP headers so it can be `#include`d cleanly at the top of:
 *   - `external/bdwgc/malloc.c`        (`GC_generic_malloc`, `GC_malloc_kind_global`, `GC_free`)
 *   - `external/bdwgc/mallocx.c`       (`GC_generic_malloc_ignore_off_page`, `GC_realloc`)
 *   - `external/bdwgc/gcj_mlc.c`       (`GC_gcj_malloc`, `GC_debug_gcj_malloc`)
 *   - `external/bdwgc/vector_mlc.c`    (`GC_gcj_vector_malloc` — Unity BDWGC extension)
 *   - `external/bdwgc/thread_local_alloc.c` (`GC_malloc_kind`, `GC_gcj_malloc` fast TLA paths)
 *   - `external/bdwgc/reclaim.c`       (`GC_reclaim_clear`, `GC_reclaim_uninit`, `GC_reclaim_small_nonempty_block`)
 *   - `external/bdwgc/allchblk.c`      (`GC_reclaim_block` / `GC_freehblk` for >= HBLKSIZE large blocks)
 *   - `external/bdwgc/alloc.c`         (`GC_finish_collection` cycle start & reclaim-end watermarks)
 *
 * Cross-platform: iOS (arm64), Android (NDK clang), Windows (MSVC / clang-cl).
 *
 * Design Advantage:
 *   In BDWGC source builds (Unity IL2CPP compiles `external/bdwgc/<files>.c` from source
 *   on iOS, Android, and Windows), weak/function-pointer dispatch decouples BDWGC C
 *   translation units from the C++ tracker plugin:
 *   - If the `UProfBdwgcPlanBHooks.cpp` plugin IS linked (or loaded & registered),
 *     every raw + managed BDWGC alloc, lazy-sweep reclaim, large-block free,
 *     disclaim callback, and explicit `GC_free` is captured with 100% precision.
 *   - If the plugin is NOT active, each macro short-circuits on a single relaxed
 *     pointer NULL check (`uprof_bdwgc_sink != 0`) with near-zero runtime cost.
 * =============================================================================
 */

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#if defined(_WIN32) || defined(_WIN64)
  #define UPROF_BDWGC_CALL __cdecl
  #if defined(UPROF_BDWGC_EXPORT_SINK)
    #define UPROF_BDWGC_HOOK_VIS __declspec(dllexport)
  #else
    #define UPROF_BDWGC_HOOK_VIS
  #endif
#else
  #define UPROF_BDWGC_CALL
  #define UPROF_BDWGC_HOOK_VIS __attribute__((visibility("default")))
#endif

/* BDWGC allocation kind tags passed to `on_alloc` */
enum UProfBdwgcRawKind {
    UPROF_BDWGC_KIND_PTRFREE       = 0, /* `PTRFREE` / `GC_MALLOC_ATOMIC` (strings, primitive arrays) */
    UPROF_BDWGC_KIND_NORMAL        = 1, /* `NORMAL` / `GC_MALLOC` (internal ephemerons, roots, general) */
    UPROF_BDWGC_KIND_UNCOLLECTABLE = 2, /* `UNCOLLECTABLE` / `il2cpp_gc_alloc_fixed` */
    UPROF_BDWGC_KIND_GCJ           = 3, /* `GC_gcj_malloc` (typed C# objects with `Il2CppClass*` vtable) */
    UPROF_BDWGC_KIND_GCJ_VECTOR    = 4  /* `GC_gcj_vector_malloc` (Unity IL2CPP `Il2CppArray` vectors) */
};

/* BDWGC reclamation / free source tags passed to `on_free` */
enum UProfBdwgcFreeSource {
    UPROF_BDWGC_FREE_SMALL_RECLAIM = 1, /* `reclaim.c`: unmarked small granule swept onto freelist */
    UPROF_BDWGC_FREE_LARGE_HBLK    = 2, /* `allchblk.c` / `reclaim.c`: unmarked whole large `hblk` freed */
    UPROF_BDWGC_FREE_DISCLAIM      = 3, /* `ENABLE_DISCLAIM` `GC_register_disclaim_proc` callback */
    UPROF_BDWGC_FREE_EXPLICIT      = 4  /* `malloc.c`: explicit `GC_free(p)` */
};

/* Pluggable callback table registered by `UProfBdwgcPlanBHooks.cpp` */
typedef struct UProfBdwgcHookSink {
    void (UPROF_BDWGC_CALL *on_alloc)(
        void*    obj_addr,
        size_t   req_bytes,
        size_t   slot_bytes,
        int      raw_kind,
        void*    type_descr_or_klass,
        uint32_t gc_no);

    void (UPROF_BDWGC_CALL *on_free)(
        void*    obj_addr,
        size_t   slot_bytes,
        int      free_source,
        uint32_t gc_no);

    void (UPROF_BDWGC_CALL *on_gc_cycle_begin)(
        uint32_t gc_no,
        int      is_full_gc);

    void (UPROF_BDWGC_CALL *on_gc_reclaim_end)(
        uint32_t gc_no,
        int      is_full_gc,
        size_t   heap_size,
        size_t   free_bytes);
} UProfBdwgcHookSink;

/*
 * Global sink pointer defined in `uprof_bdwgc_hook_stub.c` (compiled alongside BDWGC)
 * OR directly in `UProfBdwgcPlanBHooks.cpp` when built in a single binary.
 */
extern UPROF_BDWGC_HOOK_VIS volatile const UProfBdwgcHookSink* g_uprof_bdwgc_sink;

UPROF_BDWGC_HOOK_VIS void UPROF_BDWGC_CALL uprof_bdwgc_register_sink(const UProfBdwgcHookSink* sink);

/* -----------------------------------------------------------------------------
 * Single-Line Instrumentation Macros for BDWGC `.c` files:
 *
 * 1) Allocation sites (`malloc.c`, `gcj_mlc.c`, `vector_mlc.c`, `thread_local_alloc.c`):
 *      UPROF_BDWGC_ON_ALLOC(result, lb, GRANULES_TO_BYTES(lg), k, descr_ptr, (uint32_t)GC_gc_no);
 *
 * 2) Small-object sweep sites (`reclaim.c` inside `GC_reclaim_clear` / `GC_reclaim_uninit`,
 *    right in the `else` branch of `if (mark_bit_from_hdr(hhdr, bit_no))` BEFORE `obj_link(p) = list`):
 *      UPROF_BDWGC_ON_SMALL_RECLAIM(p, sz, (uint32_t)GC_gc_no);
 *
 * 3) Whole-block sweep sites (`reclaim.c` `GC_reclaim_block` when `!IS_PTRFREE` / empty unmarked block,
 *    or `allchblk.c` before `GC_freehblk(hbp)` on unmarked single-object large blocks):
 *      UPROF_BDWGC_ON_LARGE_RECLAIM(hbp, hhdr->hb_sz, (uint32_t)GC_gc_no);
 *
 * 4) Explicit `GC_free(p)` (`malloc.c`, right after `hhdr = HDR(base)` validation):
 *      UPROF_BDWGC_ON_EXPLICIT_FREE(p, (size_t)hhdr->hb_sz, (uint32_t)GC_gc_no);
 *
 * 5) Collection cycle boundaries (`alloc.c` `GC_try_to_collect_general` / `GC_finish_collection`):
 *      UPROF_BDWGC_ON_CYCLE_BEGIN((uint32_t)GC_gc_no, (int)GC_is_full_gc);
 *      UPROF_BDWGC_ON_RECLAIM_END((uint32_t)GC_gc_no, (int)GC_is_full_gc, (size_t)GC_heapsize, (size_t)GC_large_free_bytes);
 * ----------------------------------------------------------------------------- */

#define UPROF_BDWGC_ON_ALLOC(ptr, req_sz, slot_sz, kind, klass_ptr, gc_no) \
    do { \
        const UProfBdwgcHookSink* _s = (const UProfBdwgcHookSink*)g_uprof_bdwgc_sink; \
        if (_s != NULL && (ptr) != NULL && _s->on_alloc != NULL) { \
            _s->on_alloc((void*)(ptr), (size_t)(req_sz), (size_t)(slot_sz), (int)(kind), (void*)(klass_ptr), (uint32_t)(gc_no)); \
        } \
    } while (0)

#define UPROF_BDWGC_ON_SMALL_RECLAIM(ptr, slot_sz, gc_no) \
    do { \
        const UProfBdwgcHookSink* _s = (const UProfBdwgcHookSink*)g_uprof_bdwgc_sink; \
        if (_s != NULL && (ptr) != NULL && _s->on_free != NULL) { \
            _s->on_free((void*)(ptr), (size_t)(slot_sz), UPROF_BDWGC_FREE_SMALL_RECLAIM, (uint32_t)(gc_no)); \
        } \
    } while (0)

#define UPROF_BDWGC_ON_LARGE_RECLAIM(ptr, slot_sz, gc_no) \
    do { \
        const UProfBdwgcHookSink* _s = (const UProfBdwgcHookSink*)g_uprof_bdwgc_sink; \
        if (_s != NULL && (ptr) != NULL && _s->on_free != NULL) { \
            _s->on_free((void*)(ptr), (size_t)(slot_sz), UPROF_BDWGC_FREE_LARGE_HBLK, (uint32_t)(gc_no)); \
        } \
    } while (0)

#define UPROF_BDWGC_ON_EXPLICIT_FREE(ptr, slot_sz, gc_no) \
    do { \
        const UProfBdwgcHookSink* _s = (const UProfBdwgcHookSink*)g_uprof_bdwgc_sink; \
        if (_s != NULL && (ptr) != NULL && _s->on_free != NULL) { \
            _s->on_free((void*)(ptr), (size_t)(slot_sz), UPROF_BDWGC_FREE_EXPLICIT, (uint32_t)(gc_no)); \
        } \
    } while (0)

#define UPROF_BDWGC_ON_CYCLE_BEGIN(gc_no, is_full) \
    do { \
        const UProfBdwgcHookSink* _s = (const UProfBdwgcHookSink*)g_uprof_bdwgc_sink; \
        if (_s != NULL && _s->on_gc_cycle_begin != NULL) { \
            _s->on_gc_cycle_begin((uint32_t)(gc_no), (int)(is_full)); \
        } \
    } while (0)

#define UPROF_BDWGC_ON_RECLAIM_END(gc_no, is_full, heap_sz, free_sz) \
    do { \
        const UProfBdwgcHookSink* _s = (const UProfBdwgcHookSink*)g_uprof_bdwgc_sink; \
        if (_s != NULL && _s->on_gc_reclaim_end != NULL) { \
            _s->on_gc_reclaim_end((uint32_t)(gc_no), (int)(is_full), (size_t)(heap_sz), (size_t)(free_sz)); \
        } \
    } while (0)

#ifdef __cplusplus
}
#endif
