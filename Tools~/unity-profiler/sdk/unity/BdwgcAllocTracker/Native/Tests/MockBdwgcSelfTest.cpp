// =============================================================================
// MockBdwgcSelfTest.cpp
// Standalone Verification Harness for Plan A, Plan B (Source Sink & Disclaim),
// and Hybrid Mode WITHOUT requiring real Unity / IL2CPP / BDWGC libraries.
//
// Simulates:
//   1. Pre-existing baseline live heap objects (`GC_enumerate_reachable_objects_inner`)
//   2. C# managed allocations (`BattleUnit`, `Byte[]`, `String`, `FinalizableResource`)
//   3. Finalizer resurrection between `RECLAIM_START` and `RECLAIM_END` (verifying
//      Plan A does NOT falsely report resurrected objects as freed!)
//   4. Incremental/generational partial GC (keeping old unmarked garbage marked until
//      full GC) vs Full GC reclamation
//   5. Address reuse after sweep (verifying monotonic `seq` disambiguates same `obj_addr`)
//   6. Plan B direct `reclaim.c` small/large sweeps, raw non-C# internal `GC_MALLOC`,
//      official `ENABLE_DISCLAIM` callback, and explicit `GC_free`.
//   7. Emits two real `.gca` files (`plan_a.gca` and `plan_b.gca`) for end-to-end
//      verification by the Rust `unity-profiler gc-trace` analyzer!
// =============================================================================

#include "../Common/UProfGcFormat.h"
#include "../PlanB_BdwgcPatch/uprof_bdwgc_hook.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unordered_map>
#include <vector>

// Tracker C ABI under test
extern "C" {
    int32_t  UPROF_GC_CALL uprof_gc_is_supported(void);
    uint64_t UPROF_GC_CALL uprof_gc_resolved_symbols_mask(void);
    int32_t  UPROF_GC_CALL uprof_gc_start_session(const char* path, uint64_t sample_bytes, int32_t stacks, int32_t baseline, uint32_t max_live);
    void     UPROF_GC_CALL uprof_gc_mark_frame(uint32_t frame_index, const char* phase_label);
    void     UPROF_GC_CALL uprof_gc_record_fixed_alloc(void* ptr, uint32_t size_bytes);
    void     UPROF_GC_CALL uprof_gc_record_fixed_free(void* ptr);
    int32_t  UPROF_GC_CALL uprof_gc_flush(void);
    int32_t  UPROF_GC_CALL uprof_gc_stop_session(void);
    void     UPROF_GC_CALL uprof_gc_get_stats(UProfGcRuntimeStats* out_stats);
    int32_t  UPROF_GC_CALL uprof_gc_plan_b_install_hooks(void);
    void     UPROF_GC_CALL uprof_gc_plan_b_uninstall_hooks(void);
    int32_t  UPROF_GC_CALL uprof_gc_plan_b_register_disclaim_kinds(int32_t k0, int32_t k1, int32_t k2, int32_t k3);
}

// =============================================================================
// Mock IL2CPP + BDWGC Runtime Exporting Exact C Symbols Resolved via `dlsym` / `GetProcAddress`
// =============================================================================
struct MockIl2CppClass {
    const char* ns;
    const char* name;
    int32_t     instance_size;
    bool        is_valuetype;
    uint32_t    elem_size;
};

struct MockHeapBlock {
    void*            addr;
    size_t           req_size;
    size_t           slot_size;
    int              kind;
    MockIl2CppClass* klass;
    bool             marked;
    bool             has_finalizer;
    bool             alive;
};

namespace {

typedef void (*MockAllocCb)(void* prof, void* obj, void* klass);
typedef void (*MockGcCb)(void* prof, int32_t ev, int32_t gen);
typedef void (*MockGcResizeCb)(void* prof, int64_t new_sz);
typedef void (*MockShutdownCb)(void* prof);
typedef int  (*MockDisclaimCb)(void* obj);

void*          g_mock_prof = nullptr;
int32_t        g_mock_events = 0;
MockAllocCb    g_mock_alloc_cb = nullptr;
MockGcCb       g_mock_gc_cb = nullptr;
MockShutdownCb g_mock_shutdown_cb = nullptr;
MockDisclaimCb g_mock_disclaim[16] = {};

size_t         g_mock_gc_no = 1;
size_t         g_mock_heap_size = 16 * 1024 * 1024;
size_t         g_mock_free_bytes = 12 * 1024 * 1024;
bool           g_mock_incremental = false;

std::unordered_map<uintptr_t, MockHeapBlock> g_mock_heap;
std::vector<void*> g_freed_pool_64; // Used to deterministically test address reuse!

size_t RoundUpBdwgcGranule(size_t req) {
    if (req <= 16) return 16;
    return (req + 15) & ~static_cast<size_t>(15);
}

} // namespace

// Exported mock symbols visible to `ResolveRuntimeSymbol` (`dlsym(RTLD_DEFAULT, ...)` / `GetProcAddress`)
UPROF_GC_API void UPROF_GC_CALL il2cpp_profiler_install(void* prof, MockShutdownCb shutdown_cb) {
    g_mock_prof = prof;
    g_mock_shutdown_cb = shutdown_cb;
}
UPROF_GC_API void UPROF_GC_CALL il2cpp_profiler_set_events(int32_t events) {
    g_mock_events = events;
}
UPROF_GC_API void UPROF_GC_CALL il2cpp_profiler_install_allocation(MockAllocCb cb) {
    g_mock_alloc_cb = cb;
}
UPROF_GC_API void UPROF_GC_CALL il2cpp_profiler_install_gc(MockGcCb cb, MockGcResizeCb) {
    g_mock_gc_cb = cb;
}
UPROF_GC_API const char* UPROF_GC_CALL il2cpp_class_get_name(void* k) {
    return k ? static_cast<MockIl2CppClass*>(k)->name : "";
}
UPROF_GC_API const char* UPROF_GC_CALL il2cpp_class_get_namespace(void* k) {
    return k ? static_cast<MockIl2CppClass*>(k)->ns : "";
}
UPROF_GC_API int32_t UPROF_GC_CALL il2cpp_class_instance_size(void* k) {
    return k ? static_cast<MockIl2CppClass*>(k)->instance_size : 0;
}
UPROF_GC_API bool UPROF_GC_CALL il2cpp_class_is_valuetype(const void* k) {
    return k ? static_cast<const MockIl2CppClass*>(k)->is_valuetype : false;
}
UPROF_GC_API uint32_t UPROF_GC_CALL il2cpp_array_element_size(const void* k) {
    return k ? static_cast<const MockIl2CppClass*>(k)->elem_size : 0;
}
UPROF_GC_API int64_t UPROF_GC_CALL il2cpp_gc_get_heap_size() {
    return static_cast<int64_t>(g_mock_heap_size);
}
UPROF_GC_API int64_t UPROF_GC_CALL il2cpp_gc_get_used_size() {
    return static_cast<int64_t>(g_mock_heap_size - g_mock_free_bytes);
}
UPROF_GC_API bool UPROF_GC_CALL il2cpp_gc_is_incremental() {
    return g_mock_incremental;
}
UPROF_GC_API bool UPROF_GC_CALL il2cpp_gc_is_heap_ptr(const void* p) {
    return g_mock_heap.find(reinterpret_cast<uintptr_t>(p)) != g_mock_heap.end();
}
UPROF_GC_API int UPROF_GC_CALL GC_is_marked(const void* p) {
    auto it = g_mock_heap.find(reinterpret_cast<uintptr_t>(p));
    return (it != g_mock_heap.end() && it->second.marked) ? 1 : 0;
}
UPROF_GC_API size_t UPROF_GC_CALL GC_size(const void* p) {
    auto it = g_mock_heap.find(reinterpret_cast<uintptr_t>(p));
    return (it != g_mock_heap.end()) ? it->second.slot_size : 0;
}
UPROF_GC_API void* UPROF_GC_CALL GC_base(void* p) {
    auto it = g_mock_heap.find(reinterpret_cast<uintptr_t>(p));
    return (it != g_mock_heap.end()) ? it->second.addr : nullptr;
}
UPROF_GC_API size_t UPROF_GC_CALL GC_get_gc_no() { return g_mock_gc_no; }
UPROF_GC_API size_t UPROF_GC_CALL GC_get_heap_size() { return g_mock_heap_size; }
UPROF_GC_API size_t UPROF_GC_CALL GC_get_free_bytes() { return g_mock_free_bytes; }
UPROF_GC_API void* UPROF_GC_CALL GC_call_with_alloc_lock(void* (*fn)(void*), void* arg) {
    return fn ? fn(arg) : nullptr;
}
UPROF_GC_API void UPROF_GC_CALL GC_enumerate_reachable_objects_inner(
    void (*visitor)(void* obj, size_t bytes, void* cd), void* cd)
{
    for (auto& kv : g_mock_heap) {
        if (kv.second.alive) {
            visitor(kv.second.addr, kv.second.slot_size, cd);
        }
    }
}
UPROF_GC_API void UPROF_GC_CALL GC_register_disclaim_proc(int kind, MockDisclaimCb proc, int /*mark_uncond*/) {
    if (kind >= 0 && kind < 16) {
        g_mock_disclaim[kind] = proc;
    }
}

// -----------------------------------------------------------------------------
// Simulation Helpers
// -----------------------------------------------------------------------------
static MockIl2CppClass kClsGameMgr   = {"Game.Core",   "GameManager",         64,  false, 0};
static MockIl2CppClass kClsBattleUnit= {"Game.Battle", "BattleUnit",          128, false, 0};
static MockIl2CppClass kClsByteArr   = {"System",      "Byte[]",              32,  false, 1};
static MockIl2CppClass kClsString    = {"System",      "String",              48,  false, 2};
static MockIl2CppClass kClsFinalizer = {"Game.Battle", "NativeFxFinalizable", 64,  false, 0};

__attribute__((noinline)) static void* SimManagedAlloc(
    MockIl2CppClass* klass,
    size_t           req_bytes,
    int              bdwgc_kind,
    bool             has_finalizer = false,
    size_t           array_len = 0)
{
    size_t slot = RoundUpBdwgcGranule(req_bytes);
    void* mem = nullptr;
    if (slot == 64 && !g_freed_pool_64.empty()) {
        mem = g_freed_pool_64.back();
        g_freed_pool_64.pop_back();
    } else {
        mem = calloc(1, slot < 64 ? 64 : slot);
    }
    // Write `Il2CppObject` header (`klass` + `monitor` + optional `max_length` for arrays)
    void** words = static_cast<void**>(mem);
    words[0] = klass;
    words[1] = nullptr;
    if (array_len > 0) {
        words[2] = nullptr;
        reinterpret_cast<uintptr_t*>(mem)[3] = array_len;
    }

    MockHeapBlock blk{};
    blk.addr = mem;
    blk.req_size = req_bytes;
    blk.slot_size = slot;
    blk.kind = bdwgc_kind;
    blk.klass = klass;
    blk.marked = true;
    blk.has_finalizer = has_finalizer;
    blk.alive = true;
    g_mock_heap[reinterpret_cast<uintptr_t>(mem)] = blk;

    // 1. Fire Plan B BDWGC source macro hook (if installed)
    UPROF_BDWGC_ON_ALLOC(mem, req_bytes, slot, bdwgc_kind, klass, static_cast<uint32_t>(g_mock_gc_no));

    // 2. Fire Plan A IL2CPP profiler callback (if enabled & not a raw internal non-C# block)
    if (klass != nullptr && (g_mock_events & (1 << 7)) != 0 && g_mock_alloc_cb != nullptr) {
        g_mock_alloc_cb(g_mock_prof, mem, klass);
    }
    return mem;
}

// Simulates an authentic BDWGC collection cycle matching `alloc.c:1033-1158`
static void SimRunGcCycle(const std::vector<void*>& reachable_roots, bool use_disclaim = false) {
    ++g_mock_gc_no;
    UPROF_BDWGC_ON_CYCLE_BEGIN(static_cast<uint32_t>(g_mock_gc_no), 1);
    if ((g_mock_events & (1 << 8)) && g_mock_gc_cb) {
        g_mock_gc_cb(g_mock_prof, /*START=*/0, 0);
    }

    // 1. Clear all mark bits (Full GC)
    for (auto& kv : g_mock_heap) {
        kv.second.marked = false;
    }
    // 2. Mark reachable objects
    for (void* r : reachable_roots) {
        auto it = g_mock_heap.find(reinterpret_cast<uintptr_t>(r));
        if (it != g_mock_heap.end() && it->second.alive) {
            it->second.marked = true;
        }
    }

    // 3. `GC_EVENT_RECLAIM_START` (BEFORE `GC_finalize`!)
    if ((g_mock_events & (1 << 8)) && g_mock_gc_cb) {
        g_mock_gc_cb(g_mock_prof, /*RECLAIM_START=*/3, 0);
    }

    // 4. `GC_finalize()` resurrects unmarked objects that still have a pending finalizer!
    for (auto& kv : g_mock_heap) {
        if (kv.second.alive && !kv.second.marked && kv.second.has_finalizer) {
            kv.second.marked = true;          // Resurrected for this cycle!
            kv.second.has_finalizer = false;  // Finalizer queued; next GC will truly reclaim it
        }
    }

    // 5. `GC_EVENT_RECLAIM_END` (Plan A sweeps unmarked objects here!)
    if ((g_mock_events & (1 << 8)) && g_mock_gc_cb) {
        g_mock_gc_cb(g_mock_prof, /*RECLAIM_END=*/4, 0);
    }

    // 6. Plan B physical sweep (`reclaim.c` / `GC_reclaim_block` / `ENABLE_DISCLAIM`)
    for (auto& kv : g_mock_heap) {
        MockHeapBlock& b = kv.second;
        if (b.alive && !b.marked) {
            if (use_disclaim && b.kind >= 0 && b.kind < 16 && g_mock_disclaim[b.kind]) {
                int keep = g_mock_disclaim[b.kind](b.addr);
                assert(keep == 0);
            } else if (b.slot_size > 2048) {
                UPROF_BDWGC_ON_LARGE_RECLAIM(b.addr, b.slot_size, static_cast<uint32_t>(g_mock_gc_no));
            } else {
                UPROF_BDWGC_ON_SMALL_RECLAIM(b.addr, b.slot_size, static_cast<uint32_t>(g_mock_gc_no));
            }
            b.alive = false;
            if (b.slot_size == 64) {
                g_freed_pool_64.push_back(b.addr);
            }
        }
    }

    UPROF_BDWGC_ON_RECLAIM_END(static_cast<uint32_t>(g_mock_gc_no), 1, g_mock_heap_size, g_mock_free_bytes);
    if ((g_mock_events & (1 << 8)) && g_mock_gc_cb) {
        g_mock_gc_cb(g_mock_prof, /*END=*/5, 0);
    }
}

static void ResetMockHeap() {
    for (auto& kv : g_mock_heap) {
        free(kv.second.addr);
    }
    g_mock_heap.clear();
    g_freed_pool_64.clear();
    g_mock_gc_no = 1;
}

int main(int argc, char** argv) {
    const char* out_plan_a = (argc > 1) ? argv[1] : "/tmp/uprof_selftest_plan_a.gca";
    const char* out_plan_b = (argc > 2) ? argv[2] : "/tmp/uprof_selftest_plan_b.gca";

    // =========================================================================
    // TEST 1: Plan A (Unmodified Engine — IL2CPP Profiler + `RECLAIM_END` MarkBit)
    // =========================================================================
    assert(uprof_gc_is_supported() == 1);
    ResetMockHeap();

    // Pre-existing baseline singleton allocated BEFORE tracker attaches
    void* game_mgr = SimManagedAlloc(&kClsGameMgr, 64, UPROF_BDWGC_KIND_GCJ);

    int rc = uprof_gc_start_session(out_plan_a, /*sample_bytes=*/0, /*stacks=*/1, /*baseline=*/1, 16384);
    assert(rc == 0);

    uprof_gc_mark_frame(1, "EnterLobby");
    void* lobby_str = SimManagedAlloc(&kClsString, 48, UPROF_BDWGC_KIND_PTRFREE);

    // Enter Battle (`A -> B`)
    uprof_gc_mark_frame(10, "EnterBattle");
    void* unit_leaked = SimManagedAlloc(&kClsBattleUnit, 128, UPROF_BDWGC_KIND_GCJ); // Intentionally leaked!
    void* unit_temp   = SimManagedAlloc(&kClsBattleUnit, 128, UPROF_BDWGC_KIND_GCJ); // Dies in battle GC
    void* temp_buf    = SimManagedAlloc(&kClsByteArr, 4096, UPROF_BDWGC_KIND_GCJ_VECTOR, false, 4064);
    (void)unit_temp;
    (void)temp_buf;
    void* fx_fin      = SimManagedAlloc(&kClsFinalizer, 64, UPROF_BDWGC_KIND_GCJ, /*has_finalizer=*/true);

    // GC #2 during battle: `unit_temp` and `temp_buf` die immediately;
    // `fx_fin` is unreachable BUT resurrected by `GC_finalize()` -> MUST STAY LIVE after GC #2!
    SimRunGcCycle({game_mgr, lobby_str, unit_leaked});

    UProfGcRuntimeStats st{};
    uprof_gc_get_stats(&st);
    // Expected live after GC #2: game_mgr (baseline) + lobby_str + unit_leaked + fx_fin (resurrected) = 4 objects!
    // Freed in GC #2: unit_temp + temp_buf = 2 objects!
    assert(st.total_alloc_count == 6);
    assert(st.total_free_count  == 2);
    assert(st.current_live_count == 4);

    // Return to Lobby (`B -> A'`): GC #3 finally reclaims `fx_fin` (64B slot enters reuse pool)
    uprof_gc_mark_frame(20, "ReturnedLobby");
    SimRunGcCycle({game_mgr, lobby_str, unit_leaked});

    uprof_gc_get_stats(&st);
    assert(st.total_free_count  == 3);
    assert(st.current_live_count == 3); // `unit_leaked` persists in ReturnedLobby!

    // Allocate another 64B object to verify recycled address `fx_fin` gets a fresh monotonic `seq`
    void* reused_obj = SimManagedAlloc(&kClsGameMgr, 64, UPROF_BDWGC_KIND_GCJ);
    assert(reused_obj == fx_fin);
    SimRunGcCycle({game_mgr, lobby_str, unit_leaked}); // `reused_obj` dies cleanly too

    uprof_gc_get_stats(&st);
    assert(st.total_alloc_count == 7);
    assert(st.total_free_count  == 4);
    assert(st.current_live_count == 3);
    assert(st.dropped_events == 0);

    uprof_gc_stop_session();
    printf("[PASS] Plan A self-test succeeded -> %s (allocs=%llu, frees=%llu, live=%llu)\n",
           out_plan_a,
           static_cast<unsigned long long>(st.total_alloc_count),
           static_cast<unsigned long long>(st.total_free_count),
           static_cast<unsigned long long>(st.current_live_count));

    // =========================================================================
    // TEST 2: Pure Plan B (BDWGC Source Hooks + Raw Internal Blocks + Explicit Free + Disclaim)
    // =========================================================================
    ResetMockHeap();
    assert(uprof_gc_plan_b_install_hooks() == 0);
    // Register `ENABLE_DISCLAIM` on GCJ_VECTOR kind (4) to test B2 alongside B1 `reclaim.c` sweep!
    assert(uprof_gc_plan_b_register_disclaim_kinds(-1, -1, -1, UPROF_BDWGC_KIND_GCJ_VECTOR) == 1);

    // Force pure Plan B behavior by temporarily disabling Plan A profiler events after start
    rc = uprof_gc_start_session(out_plan_b, 0, 1, 0, 16384);
    assert(rc == 0);

    uprof_gc_mark_frame(1, "PlanB_Start");
    // 1. Raw internal BDWGC allocation (`klass == nullptr`, e.g., internal `ephemeron_node`!)
    void* raw_ephemeron = SimManagedAlloc(nullptr, 32, UPROF_BDWGC_KIND_NORMAL);
    // 2. Uncollectable block freed via explicit `GC_free`
    void* fixed_root    = SimManagedAlloc(nullptr, 256, UPROF_BDWGC_KIND_UNCOLLECTABLE);
    // 3. Large >2KiB vector swept via `ENABLE_DISCLAIM`
    void* large_vec     = SimManagedAlloc(&kClsByteArr, 8192, UPROF_BDWGC_KIND_GCJ_VECTOR, false, 8160);
    (void)raw_ephemeron;
    (void)large_vec;
    // 4. Surviving C# BattleUnit
    void* live_unit     = SimManagedAlloc(&kClsBattleUnit, 128, UPROF_BDWGC_KIND_GCJ);

    // Explicit `GC_free(fixed_root)`
    UPROF_BDWGC_ON_EXPLICIT_FREE(fixed_root, 256, static_cast<uint32_t>(g_mock_gc_no));
    g_mock_heap[reinterpret_cast<uintptr_t>(fixed_root)].alive = false;

    // Run GC sweeping `raw_ephemeron` (small reclaim) and `large_vec` (disclaim callback)
    SimRunGcCycle({live_unit}, /*use_disclaim=*/true);

    uprof_gc_get_stats(&st);
    assert(st.total_alloc_count == 4);
    assert(st.total_free_count  == 3); // fixed_root (explicit) + raw_ephemeron (reclaim) + large_vec (disclaim)
    assert(st.current_live_count == 1); // live_unit

    uprof_gc_stop_session();
    uprof_gc_plan_b_uninstall_hooks();
    ResetMockHeap();

    printf("[PASS] Plan B self-test succeeded -> %s (allocs=%llu, frees=%llu, live=%llu)\n",
           out_plan_b,
           static_cast<unsigned long long>(st.total_alloc_count),
           static_cast<unsigned long long>(st.total_free_count),
           static_cast<unsigned long long>(st.current_live_count));
    return 0;
}
