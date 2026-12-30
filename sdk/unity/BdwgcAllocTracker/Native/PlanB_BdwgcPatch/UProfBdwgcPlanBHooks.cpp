// =============================================================================
// UProfBdwgcPlanBHooks.cpp
// Plan B: Direct BDWGC Source-Level Reclaim / Disclaim / Alloc / Free Receiver
//
// Supports TWO Plan B operating mechanisms simultaneously (zero BDWGC headers needed):
//   Mechanism B1 (Source Macro Sink — `uprof_bdwgc_hook.h` in `reclaim.c` / `malloc.c`):
//     Receives exact callbacks for EVERY BDWGC heap allocation (including raw internal
//     non-C# `GC_MALLOC`, `PTRFREE`, `GC_gcj_malloc`, `GC_gcj_vector_malloc`, and
//     `UNCOLLECTABLE`) and EVERY physical reclamation (`GC_reclaim_clear`,
//     `GC_reclaim_uninit`, `GC_reclaim_block`, and explicit `GC_free`).
//
//   Mechanism B2 (Official BDWGC `ENABLE_DISCLAIM` — `GC_register_disclaim_proc`):
//     If BDWGC was compiled with `-DENABLE_DISCLAIM` (without editing `reclaim.c`),
//     calling `uprof_gc_plan_b_enable_disclaim(ptrfree_kind, normal_kind, gcj_kind, vector_kind)`
//     dynamically resolves `GC_register_disclaim_proc` across iOS / Android / Windows
//     and intercepts every dead object prior to freelist reconstruction (returning `0`
//     so BDWGC never accidentally resurrects the object).
//
// Note on Lazy Sweep vs Judgment Cycle:
//   Under BDWGC lazy sweep, `reclaim.c` sweeps a block when that size-class next
//   allocates (which can be 1..K frames after `GC_finish_collection`). Plan B records
//   both the exact sweep timestamp AND the `gc_no` at sweep time, while maintaining
//   strict `seq` pairing with the original `ALLOC` event.
// =============================================================================

#include "../Common/UProfGcEngine.h"
#include "uprof_bdwgc_hook.h"

extern "C" {

// Define the global sink symbol if not already provided by a patched `libil2cpp` binary;
// When `GameAssembly.dll` or `libil2cpp.so` exports `uprof_bdwgc_register_sink`, we also
// resolve and register into the engine's copy dynamically via `ResolveRuntimeSymbol`!
#if !defined(UPROF_BDWGC_EXTERNAL_SINK_ONLY)
UPROF_BDWGC_HOOK_VIS volatile const UProfBdwgcHookSink* g_uprof_bdwgc_sink = nullptr;

UPROF_BDWGC_HOOK_VIS void UPROF_BDWGC_CALL uprof_bdwgc_register_sink(const UProfBdwgcHookSink* sink) {
    g_uprof_bdwgc_sink = sink;
}
#endif

} // extern "C"

namespace {

typedef const char* (UPROF_GC_CALL *Fn_il2cpp_class_get_name)(void*);
typedef const char* (UPROF_GC_CALL *Fn_il2cpp_class_get_namespace)(void*);
typedef int32_t     (UPROF_GC_CALL *Fn_il2cpp_class_instance_size)(void*);
typedef int         (UPROF_BDWGC_CALL *Fn_GC_disclaim_proc)(void* obj);
typedef void        (UPROF_BDWGC_CALL *Fn_GC_register_disclaim_proc)(int kind, Fn_GC_disclaim_proc proc, int mark_unconditionally);
typedef size_t      (UPROF_BDWGC_CALL *Fn_GC_size)(const void* obj_addr);
typedef size_t      (UPROF_BDWGC_CALL *Fn_GC_get_gc_no)(void);
typedef void        (UPROF_BDWGC_CALL *Fn_uprof_bdwgc_register_sink)(const UProfBdwgcHookSink* sink);

struct PlanBState {
    bool                           symbols_checked{false};
    Fn_il2cpp_class_get_name       p_class_get_name{nullptr};
    Fn_il2cpp_class_get_namespace  p_class_get_namespace{nullptr};
    Fn_il2cpp_class_instance_size  p_class_instance_size{nullptr};
    Fn_GC_register_disclaim_proc   p_register_disclaim{nullptr};
    Fn_GC_size                     p_GC_size{nullptr};
    Fn_GC_get_gc_no                p_GC_get_gc_no{nullptr};

    uint64_t                       cycle_freed_bytes{0};
    uint32_t                       cycle_freed_objects{0};
    uint8_t                        current_cycle_is_full{1};
};

PlanBState& StateB() noexcept {
    static PlanBState s_b;
    return s_b;
}

void EnsurePlanBSymbols() noexcept {
    PlanBState& b = StateB();
    if (b.symbols_checked) return;
    b.p_class_get_name      = reinterpret_cast<Fn_il2cpp_class_get_name>(uprof_gc::ResolveRuntimeSymbol("il2cpp_class_get_name"));
    b.p_class_get_namespace = reinterpret_cast<Fn_il2cpp_class_get_namespace>(uprof_gc::ResolveRuntimeSymbol("il2cpp_class_get_namespace"));
    b.p_class_instance_size = reinterpret_cast<Fn_il2cpp_class_instance_size>(uprof_gc::ResolveRuntimeSymbol("il2cpp_class_instance_size"));
    b.p_register_disclaim   = reinterpret_cast<Fn_GC_register_disclaim_proc>(uprof_gc::ResolveRuntimeSymbol("GC_register_disclaim_proc"));
    b.p_GC_size             = reinterpret_cast<Fn_GC_size>(uprof_gc::ResolveRuntimeSymbol("GC_size"));
    b.p_GC_get_gc_no        = reinterpret_cast<Fn_GC_get_gc_no>(uprof_gc::ResolveRuntimeSymbol("GC_get_gc_no"));
    b.symbols_checked = true;
}

// Synthetic pseudo-class keys for raw non-C# BDWGC internal kinds so `.gca` consumers see clean names
constexpr uint64_t kRawKindSyntheticKeyBase = 0xFFFF000000000100ULL;

uint32_t InternPlanBTypeLocked(
    uprof_gc::TrackerCoreState& core,
    int                         raw_kind,
    void*                       klass_or_descr) noexcept
{
    PlanBState& b = StateB();
    // If `klass_or_descr` is an `Il2CppClass*` (from `GC_gcj_malloc` / `GC_gcj_vector_malloc`)
    // and IL2CPP metadata getters are available, resolve the real C# Namespace.TypeName!
    if ((raw_kind == UPROF_BDWGC_KIND_GCJ || raw_kind == UPROF_BDWGC_KIND_GCJ_VECTOR) &&
        klass_or_descr != nullptr && b.p_class_get_name != nullptr)
    {
        const uint64_t kptr = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(klass_or_descr));
        bool is_new = false;
        uint32_t inst_sz = 0;
        uint32_t tid = core.types.LookupOrReserve(kptr, &inst_sz, &is_new);
        if (!is_new) return tid;

        const char* ns = b.p_class_get_namespace ? b.p_class_get_namespace(klass_or_descr) : "";
        const char* nm = b.p_class_get_name(klass_or_descr);
        if (!ns) ns = "";
        if (!nm) nm = "<gcj>";
        uint32_t csz = 0;
        if (b.p_class_instance_size) {
            int32_t s = b.p_class_instance_size(klass_or_descr);
            if (s > 0) csz = static_cast<uint32_t>(s);
        }
        core.types.SetInstanceSize(kptr, csz);

        char full[512];
        size_t pos = 0;
        if (ns[0]) {
            size_t nl = strlen(ns);
            if (nl > 240) nl = 240;
            memcpy(full, ns, nl);
            pos += nl;
            full[pos++] = '.';
        }
        size_t ml = strlen(nm);
        if (ml > sizeof(full) - pos - 1) ml = sizeof(full) - pos - 1;
        memcpy(full + pos, nm, ml);
        pos += ml;
        full[pos] = '\0';

        UProfGcaTypeDefPayload tp{};
        tp.type_id = tid;
        tp.instance_size = csz;
        tp.is_valuetype_or_array = (raw_kind == UPROF_BDWGC_KIND_GCJ_VECTOR) ? 2u : 0u;
        tp.name_len = static_cast<uint16_t>(pos);
        core.stream.EmitRecord(UPROF_REC_TYPE_DEF, 0, &tp, sizeof(tp), full, tp.name_len);
        return tid;
    }

    // Otherwise intern a synthetic `<bdwgc:*>` bucket so internal BDWGC allocations are clearly distinguished
    const uint64_t skey = kRawKindSyntheticKeyBase + static_cast<uint64_t>(raw_kind & 0xFF);
    bool is_new = false;
    uint32_t dummy = 0;
    uint32_t tid = core.types.LookupOrReserve(skey, &dummy, &is_new);
    if (is_new && tid != 0) {
        const char* label = "<bdwgc:normal>";
        switch (raw_kind) {
            case UPROF_BDWGC_KIND_PTRFREE:       label = "<bdwgc:ptrfree>";       break;
            case UPROF_BDWGC_KIND_NORMAL:        label = "<bdwgc:normal>";        break;
            case UPROF_BDWGC_KIND_UNCOLLECTABLE: label = "<bdwgc:uncollectable>"; break;
            case UPROF_BDWGC_KIND_GCJ:           label = "<bdwgc:gcj_object>";    break;
            case UPROF_BDWGC_KIND_GCJ_VECTOR:    label = "<bdwgc:gcj_vector>";    break;
            default: break;
        }
        uint16_t len = static_cast<uint16_t>(strlen(label));
        UProfGcaTypeDefPayload tp{};
        tp.type_id = tid;
        tp.instance_size = 0;
        tp.is_valuetype_or_array = (raw_kind == UPROF_BDWGC_KIND_GCJ_VECTOR) ? 2u : 0u;
        tp.name_len = len;
        core.stream.EmitRecord(UPROF_REC_TYPE_DEF, 0, &tp, sizeof(tp), label, len);
    }
    return tid;
}

uint8_t MapRawKindToAllocSubkind(int raw_kind) noexcept {
    switch (raw_kind) {
        case UPROF_BDWGC_KIND_PTRFREE:       return UPROF_ALLOC_MANAGED_PTRFREE;
        case UPROF_BDWGC_KIND_UNCOLLECTABLE: return UPROF_ALLOC_UNCOLLECTABLE;
        case UPROF_BDWGC_KIND_GCJ:           return UPROF_ALLOC_MANAGED_OBJECT;
        case UPROF_BDWGC_KIND_GCJ_VECTOR:    return UPROF_ALLOC_MANAGED_VECTOR;
        default:                             return UPROF_ALLOC_RAW_GC;
    }
}

uint8_t MapFreeSourceToReason(int free_source) noexcept {
    switch (free_source) {
        case UPROF_BDWGC_FREE_DISCLAIM: return UPROF_FREE_DISCLAIM;
        case UPROF_BDWGC_FREE_EXPLICIT: return UPROF_FREE_EXPLICIT;
        default:                        return UPROF_FREE_RECLAIM_SWEEP;
    }
}

// -----------------------------------------------------------------------------
// Sink Callbacks Invoked Directly from Instrumented BDWGC `.c` Files
// -----------------------------------------------------------------------------
void UPROF_BDWGC_CALL PlanB_OnAlloc(
    void*    obj_addr,
    size_t   req_bytes,
    size_t   slot_bytes,
    int      raw_kind,
    void*    type_descr_or_klass,
    uint32_t gc_no) noexcept
{
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.active.load(std::memory_order_relaxed) || !obj_addr) return;

    // In Hybrid mode (`Plan A + Plan B`), let Plan A record managed objects with rich `Il2CppClass*`
    // while Plan B records raw/uncollectable/atomic blocks that bypass `Il2CppProfiler::Allocation`!
    // In pure Plan B mode, Plan B records 100% of allocations directly at the BDWGC level.
    const uint8_t cur_mode = core.mode.load(std::memory_order_relaxed);
    if (cur_mode == UPROF_GCA_MODE_HYBRID &&
        (raw_kind == UPROF_BDWGC_KIND_GCJ || raw_kind == UPROF_BDWGC_KIND_GCJ_VECTOR))
    {
        return;
    }

    size_t eff_slot = (slot_bytes >= req_bytes && slot_bytes > 0) ? slot_bytes : req_bytes;
    if (eff_slot == 0) eff_slot = sizeof(void*);
    if (!core.sampler.ShouldSample(eff_slot)) return;

    EnsurePlanBSymbols();
    uprof_gc::ScopedSpinLock guard(core.lock);
    if (!core.active.load(std::memory_order_relaxed)) return;

    uint32_t type_id  = InternPlanBTypeLocked(core, raw_kind, type_descr_or_klass);
    uint32_t stack_id = core.CaptureAndEmitStackLocked(/*skip_frames=*/2);
    core.RecordAllocLocked(
        static_cast<uint64_t>(reinterpret_cast<uintptr_t>(obj_addr)),
        static_cast<uint32_t>(req_bytes > 0 ? req_bytes : eff_slot),
        static_cast<uint32_t>(eff_slot),
        type_id,
        stack_id,
        gc_no,
        MapRawKindToAllocSubkind(raw_kind));
}

void UPROF_BDWGC_CALL PlanB_OnFree(
    void*    obj_addr,
    size_t   slot_bytes,
    int      free_source,
    uint32_t gc_no) noexcept
{
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.active.load(std::memory_order_relaxed) || !obj_addr) return;

    uprof_gc::ScopedSpinLock guard(core.lock);
    if (!core.active.load(std::memory_order_relaxed)) return;

    const uint64_t addr = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(obj_addr));
    uprof_gc::LiveSlot removed{};
    if (core.live.Remove(addr, &removed)) {
        uint32_t sz = (removed.slot_size > 0) ? removed.slot_size : static_cast<uint32_t>(slot_bytes);
        StateB().cycle_freed_bytes   += sz;
        StateB().cycle_freed_objects += 1;
        core.EmitFreeLocked(
            removed.seq,
            addr,
            sz,
            gc_no,
            core.RelativeMicros(),
            MapFreeSourceToReason(free_source));
    }
}

void UPROF_BDWGC_CALL PlanB_OnCycleBegin(uint32_t /*gc_no*/, int is_full_gc) noexcept {
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.active.load(std::memory_order_relaxed)) return;

    uprof_gc::ScopedSpinLock guard(core.lock);
    core.gc_cycle_start_us = core.RelativeMicros();
    StateB().cycle_freed_bytes = 0;
    StateB().cycle_freed_objects = 0;
    StateB().current_cycle_is_full = is_full_gc ? 1 : 0;
}

void UPROF_BDWGC_CALL PlanB_OnReclaimEnd(
    uint32_t gc_no,
    int      is_full_gc,
    size_t   heap_size,
    size_t   free_bytes) noexcept
{
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.active.load(std::memory_order_relaxed)) return;
    // In Hybrid mode, Plan A already emits `UPROF_REC_GC_CYCLE`
    if (core.mode.load(std::memory_order_relaxed) == UPROF_GCA_MODE_HYBRID) return;

    uprof_gc::ScopedSpinLock guard(core.lock);
    if (!core.active.load(std::memory_order_relaxed)) return;

    const uint64_t now_us = core.RelativeMicros();
    const uint64_t dur_us = (now_us >= core.gc_cycle_start_us) ? (now_us - core.gc_cycle_start_us) : 0ULL;
    core.gc_cycle_count += 1;

    UProfGcaGcCyclePayload gp{};
    gp.timestamp_us       = now_us;
    gp.duration_us        = dur_us;
    gp.heap_size_bytes    = static_cast<uint64_t>(heap_size);
    gp.free_bytes         = static_cast<uint64_t>(free_bytes);
    gp.tracked_live_bytes = core.live.LiveBytes();
    gp.freed_in_cycle     = StateB().cycle_freed_bytes;
    gp.gc_no              = gc_no;
    gp.freed_objects      = StateB().cycle_freed_objects;
    gp.live_objects       = core.live.LiveCount();
    gp.is_full_gc         = is_full_gc ? 1 : StateB().current_cycle_is_full;
    core.stream.EmitRecord(UPROF_REC_GC_CYCLE, 0, &gp, sizeof(gp));

    StateB().cycle_freed_bytes = 0;
    StateB().cycle_freed_objects = 0;
}

const UProfBdwgcHookSink kPlanBSink = {
    &PlanB_OnAlloc,
    &PlanB_OnFree,
    &PlanB_OnCycleBegin,
    &PlanB_OnReclaimEnd,
};

// -----------------------------------------------------------------------------
// Mechanism B2: Official BDWGC `GC_register_disclaim_proc` Callback (`ENABLE_DISCLAIM`)
// CRITICAL: Must return `0`! Returning non-zero tells BDWGC to keep the object marked/alive.
// -----------------------------------------------------------------------------
int UPROF_BDWGC_CALL PlanB_DisclaimProc(void* obj) noexcept {
    if (!obj) return 0;
    PlanBState& b = StateB();
    size_t sz = b.p_GC_size ? b.p_GC_size(obj) : 0;
    uint32_t gc_no = b.p_GC_get_gc_no ? static_cast<uint32_t>(b.p_GC_get_gc_no()) : 0u;
    PlanB_OnFree(obj, sz, UPROF_BDWGC_FREE_DISCLAIM, gc_no);
    return 0; // 0 = allow reclamation to proceed!
}

} // namespace

// =============================================================================
// Public C ABI for Activating Plan B (Source Sink & Optional `ENABLE_DISCLAIM`)
// =============================================================================

// Attaches `kPlanBSink` to BDWGC (both local static link AND dynamic `GameAssembly.dll` / `libil2cpp.so`)
// and switches the tracker mode to `PLAN_B` (or `HYBRID` if Plan A is subsequently started).
UPROF_GC_API int32_t UPROF_GC_CALL uprof_gc_plan_b_install_hooks(void) {
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.EnsureInitialized()) return -1;
    EnsurePlanBSymbols();

#if !defined(UPROF_BDWGC_EXTERNAL_SINK_ONLY)
    uprof_bdwgc_register_sink(&kPlanBSink);
#endif

    // Also bind dynamically if BDWGC lives inside a separate DLL / SO (`GameAssembly.dll` / `libil2cpp.so`)
    Fn_uprof_bdwgc_register_sink ext_reg = reinterpret_cast<Fn_uprof_bdwgc_register_sink>(
        uprof_gc::ResolveRuntimeSymbol("uprof_bdwgc_register_sink"));
    if (ext_reg) {
        ext_reg(&kPlanBSink);
    }

    uint8_t expected = UPROF_GCA_MODE_PLAN_A;
    core.mode.compare_exchange_strong(expected, UPROF_GCA_MODE_PLAN_B, std::memory_order_acq_rel);
    return 0;
}

UPROF_GC_API void UPROF_GC_CALL uprof_gc_plan_b_uninstall_hooks(void) {
    auto& core = uprof_gc::GlobalTracker();
    if (core.active.load(std::memory_order_acquire)) return;
    core.mode.store(UPROF_GCA_MODE_PLAN_A, std::memory_order_release);
#if !defined(UPROF_BDWGC_EXTERNAL_SINK_ONLY)
    uprof_bdwgc_register_sink(nullptr);
#endif
    Fn_uprof_bdwgc_register_sink ext_reg = reinterpret_cast<Fn_uprof_bdwgc_register_sink>(
        uprof_gc::ResolveRuntimeSymbol("uprof_bdwgc_register_sink"));
    if (ext_reg) {
        ext_reg(nullptr);
    }
}

// Registers BDWGC official `GC_register_disclaim_proc` across requested object kinds
// (requires BDWGC compiled with `-DENABLE_DISCLAIM`).
// Pass `-1` for any kind index not used. Standard BDWGC kinds:
//   `PTRFREE = 0`, `NORMAL = 1`; `GC_gcj_kind` & `GC_gcj_vector_kind` are typically 3..5.
// Returns number of kinds registered, or `-1` if `GC_register_disclaim_proc` is absent.
UPROF_GC_API int32_t UPROF_GC_CALL uprof_gc_plan_b_register_disclaim_kinds(
    int32_t kind0,
    int32_t kind1,
    int32_t kind2,
    int32_t kind3)
{
    EnsurePlanBSymbols();
    PlanBState& b = StateB();
    if (!b.p_register_disclaim) {
        return -1; // BDWGC was not compiled with `-DENABLE_DISCLAIM`
    }
    int32_t kinds[4] = {kind0, kind1, kind2, kind3};
    int32_t registered = 0;
    for (int i = 0; i < 4; ++i) {
        if (kinds[i] >= 0 && kinds[i] < 64) {
            // `mark_unconditionally = 0` so dead objects are NOT unconditionally marked during mark phase!
            b.p_register_disclaim(kinds[i], &PlanB_DisclaimProc, /*mark_unconditionally=*/0);
            ++registered;
        }
    }
    return registered;
}
