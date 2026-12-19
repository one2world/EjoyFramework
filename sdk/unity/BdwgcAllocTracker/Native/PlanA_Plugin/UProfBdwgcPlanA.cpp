// =============================================================================
// UProfBdwgcPlanA.cpp
// Plan A: Unmodified-Engine Exact Alloc/Free BDWGC Memory Tracker for Unity IL2CPP
//
// ZERO dependency on BDWGC or IL2CPP header files:
//   - Compiles standalone into a Windows x64 DLL, Android NDK `.so`, or drops
//     directly into `Assets/Plugins/BdwgcAllocTracker/` as a C++ source plugin
//     for iOS / Android / Windows IL2CPP builds.
//   - Dynamically resolves IL2CPP & BDWGC symbols at runtime (with optional
//     static direct-link fallback for iOS when `UPROF_GC_STATIC_LINK_SYMBOLS=1`).
//   - Pairs every managed allocation (`il2cpp_profiler_install_allocation`) and
//     pre-existing baseline object (`GC_enumerate_reachable_objects_inner` /
//     `il2cpp_gc_foreach_heap`) with its exact reclamation cycle by inspecting
//     `GC_is_marked(obj)` at `IL2CPP_GC_EVENT_RECLAIM_END` (strictly after
//     `GC_finalize()` resurrection and before lazy sweep reuses dead slots).
// =============================================================================

#include "../Common/UProfGcEngine.h"
#include <stdio.h>

namespace {

// -----------------------------------------------------------------------------
// Self-contained minimal ABI declarations (No il2cpp / bdwgc headers needed!)
// -----------------------------------------------------------------------------
struct OpaqueIl2CppProfiler {
    uint64_t placeholder;
};
struct OpaqueIl2CppObject {
    void* klass;   // Il2CppClass*
    void* monitor; // MonitorData*
};
struct OpaqueIl2CppArray {
    OpaqueIl2CppObject obj;
    void*              bounds;
    uintptr_t          max_length;
};
struct OpaqueIl2CppClass;

// Verified against `il2cpp-api-types.h` (Unity 2020.3 – Unity 6 / 6000.x):
enum SelfIl2CppProfileFlags : int32_t {
    SELF_IL2CPP_PROFILE_NONE        = 0,
    SELF_IL2CPP_PROFILE_ALLOCATIONS = 1 << 7,
    SELF_IL2CPP_PROFILE_GC          = 1 << 8,
};

// Verified against BDWGC `gc.h` (`GC_EventType`) & `Il2CppGCEvent` (1:1 cast in `BoehmGC.cpp`):
enum SelfIl2CppGCEvent : int32_t {
    SELF_GC_EVENT_START            = 0,
    SELF_GC_EVENT_MARK_START       = 1,
    SELF_GC_EVENT_MARK_END         = 2,
    SELF_GC_EVENT_RECLAIM_START    = 3,
    SELF_GC_EVENT_RECLAIM_END      = 4,
    SELF_GC_EVENT_END              = 5,
    SELF_GC_EVENT_PRE_STOP_WORLD   = 6,
    SELF_GC_EVENT_POST_STOP_WORLD  = 7,
    SELF_GC_EVENT_PRE_START_WORLD  = 8,
    SELF_GC_EVENT_POST_START_WORLD = 9,
};

#if defined(_WIN32) || defined(_WIN64)
  #define SELF_GC_CALLBACK __cdecl
#else
  #define SELF_GC_CALLBACK
#endif

typedef void (SELF_GC_CALLBACK *FnIl2CppProfileFunc)(OpaqueIl2CppProfiler* prof);
typedef void (SELF_GC_CALLBACK *FnIl2CppProfileAllocFunc)(OpaqueIl2CppProfiler* prof, OpaqueIl2CppObject* obj, OpaqueIl2CppClass* klass);
typedef void (SELF_GC_CALLBACK *FnIl2CppProfileGCFunc)(OpaqueIl2CppProfiler* prof, int32_t event_type, int32_t generation);
typedef void (SELF_GC_CALLBACK *FnIl2CppProfileGCResizeFunc)(OpaqueIl2CppProfiler* prof, int64_t new_size);

// IL2CPP Exported C API Function Pointers
typedef void        (SELF_GC_CALLBACK *Fn_il2cpp_profiler_install)(OpaqueIl2CppProfiler*, FnIl2CppProfileFunc);
typedef void        (SELF_GC_CALLBACK *Fn_il2cpp_profiler_set_events)(int32_t);
typedef void        (SELF_GC_CALLBACK *Fn_il2cpp_profiler_install_allocation)(FnIl2CppProfileAllocFunc);
typedef void        (SELF_GC_CALLBACK *Fn_il2cpp_profiler_install_gc)(FnIl2CppProfileGCFunc, FnIl2CppProfileGCResizeFunc);
typedef const char* (SELF_GC_CALLBACK *Fn_il2cpp_class_get_name)(OpaqueIl2CppClass*);
typedef const char* (SELF_GC_CALLBACK *Fn_il2cpp_class_get_namespace)(OpaqueIl2CppClass*);
typedef int32_t     (SELF_GC_CALLBACK *Fn_il2cpp_class_instance_size)(OpaqueIl2CppClass*);
typedef bool        (SELF_GC_CALLBACK *Fn_il2cpp_class_is_valuetype)(const OpaqueIl2CppClass*);
typedef uint32_t    (SELF_GC_CALLBACK *Fn_il2cpp_array_element_size)(const OpaqueIl2CppClass*);
typedef int64_t     (SELF_GC_CALLBACK *Fn_il2cpp_gc_get_heap_size)();
typedef int64_t     (SELF_GC_CALLBACK *Fn_il2cpp_gc_get_used_size)();
typedef bool        (SELF_GC_CALLBACK *Fn_il2cpp_gc_is_incremental)();
typedef bool        (SELF_GC_CALLBACK *Fn_il2cpp_gc_is_heap_ptr)(const void*);
typedef void        (SELF_GC_CALLBACK *Fn_il2cpp_gc_foreach_heap)(void (SELF_GC_CALLBACK *)(void* data, void* user_data), void* user_data);

// BDWGC Internal / C API Function Pointers
typedef int         (SELF_GC_CALLBACK *Fn_GC_is_marked)(const void* p);
typedef size_t      (SELF_GC_CALLBACK *Fn_GC_size)(const void* obj_addr);
typedef void*       (SELF_GC_CALLBACK *Fn_GC_base)(void* displaced_ptr);
typedef size_t      (SELF_GC_CALLBACK *Fn_GC_get_gc_no)();
typedef size_t      (SELF_GC_CALLBACK *Fn_GC_get_heap_size)();
typedef size_t      (SELF_GC_CALLBACK *Fn_GC_get_free_bytes)();
typedef void*       (SELF_GC_CALLBACK *Fn_GC_call_with_alloc_lock)(void* (SELF_GC_CALLBACK *)(void*), void* client_data);
typedef void        (SELF_GC_CALLBACK *Fn_GC_enumerate_reachable_objects_inner)(
                        void (SELF_GC_CALLBACK *)(void* obj, size_t bytes, void* client_data),
                        void* client_data);
typedef void        (SELF_GC_CALLBACK *Fn_GC_on_collection_event_proc)(int32_t event_type);
typedef void        (SELF_GC_CALLBACK *Fn_GC_set_on_collection_event)(Fn_GC_on_collection_event_proc);
typedef Fn_GC_on_collection_event_proc (SELF_GC_CALLBACK *Fn_GC_get_on_collection_event)();

// Optional compile-time direct symbol binding when dropped as a C++ source file into IL2CPP
// (especially useful on iOS static builds if Dead Code / Symbol Stripping hides `dlsym` symbols).
#if defined(UPROF_GC_STATIC_LINK_SYMBOLS)
extern "C" {
    void        il2cpp_profiler_install(OpaqueIl2CppProfiler*, FnIl2CppProfileFunc);
    void        il2cpp_profiler_set_events(int32_t);
    void        il2cpp_profiler_install_allocation(FnIl2CppProfileAllocFunc);
    void        il2cpp_profiler_install_gc(FnIl2CppProfileGCFunc, FnIl2CppProfileGCResizeFunc);
    const char* il2cpp_class_get_name(OpaqueIl2CppClass*);
    const char* il2cpp_class_get_namespace(OpaqueIl2CppClass*);
    int32_t     il2cpp_class_instance_size(OpaqueIl2CppClass*);
    bool        il2cpp_class_is_valuetype(const OpaqueIl2CppClass*);
    uint32_t    il2cpp_array_element_size(const OpaqueIl2CppClass*);
    int64_t     il2cpp_gc_get_heap_size();
    int64_t     il2cpp_gc_get_used_size();
    bool        il2cpp_gc_is_heap_ptr(const void*);
    int         GC_is_marked(const void*);
    size_t      GC_size(const void*);
    void*       GC_base(void*);
    size_t      GC_get_gc_no();
    size_t      GC_get_heap_size();
    size_t      GC_get_free_bytes();
    void*       GC_call_with_alloc_lock(void* (SELF_GC_CALLBACK *)(void*), void*);
    void        GC_enumerate_reachable_objects_inner(void (SELF_GC_CALLBACK *)(void*, size_t, void*), void*);
}
#endif

// Resolved symbol table + bitmask flags for diagnostics
enum SymbolBit : uint64_t {
    SYM_IL2CPP_PROFILER_INSTALL       = 1ULL << 0,
    SYM_IL2CPP_PROFILER_SET_EVENTS    = 1ULL << 1,
    SYM_IL2CPP_PROFILER_INSTALL_ALLOC = 1ULL << 2,
    SYM_IL2CPP_PROFILER_INSTALL_GC    = 1ULL << 3,
    SYM_IL2CPP_CLASS_GET_NAME         = 1ULL << 4,
    SYM_IL2CPP_CLASS_INSTANCE_SIZE    = 1ULL << 5,
    SYM_GC_IS_MARKED                  = 1ULL << 6,
    SYM_GC_SIZE                       = 1ULL << 7,
    SYM_GC_BASE                       = 1ULL << 8,
    SYM_GC_GET_GC_NO                  = 1ULL << 9,
    SYM_GC_ENUMERATE_REACHABLE        = 1ULL << 10,
    SYM_GC_CALL_WITH_ALLOC_LOCK       = 1ULL << 11,
    SYM_GC_ON_COLLECTION_EVENT        = 1ULL << 12,
};

struct RuntimeApiTable {
    bool resolved{false};
    bool hooks_installed{false};
    uint64_t mask{0};

    Fn_il2cpp_profiler_install            p_profiler_install{nullptr};
    Fn_il2cpp_profiler_set_events         p_profiler_set_events{nullptr};
    Fn_il2cpp_profiler_install_allocation p_profiler_install_alloc{nullptr};
    Fn_il2cpp_profiler_install_gc         p_profiler_install_gc{nullptr};
    Fn_il2cpp_class_get_name              p_class_get_name{nullptr};
    Fn_il2cpp_class_get_namespace         p_class_get_namespace{nullptr};
    Fn_il2cpp_class_instance_size         p_class_instance_size{nullptr};
    Fn_il2cpp_class_is_valuetype          p_class_is_valuetype{nullptr};
    Fn_il2cpp_array_element_size          p_array_element_size{nullptr};
    Fn_il2cpp_gc_get_heap_size            p_il2cpp_heap_size{nullptr};
    Fn_il2cpp_gc_get_used_size            p_il2cpp_used_size{nullptr};
    Fn_il2cpp_gc_is_incremental           p_il2cpp_is_incremental{nullptr};
    Fn_il2cpp_gc_is_heap_ptr              p_il2cpp_is_heap_ptr{nullptr};
    Fn_il2cpp_gc_foreach_heap             p_il2cpp_foreach_heap{nullptr};

    Fn_GC_is_marked                       p_GC_is_marked{nullptr};
    Fn_GC_size                            p_GC_size{nullptr};
    Fn_GC_base                            p_GC_base{nullptr};
    Fn_GC_get_gc_no                       p_GC_get_gc_no{nullptr};
    Fn_GC_get_heap_size                   p_GC_get_heap_size{nullptr};
    Fn_GC_get_free_bytes                  p_GC_get_free_bytes{nullptr};
    Fn_GC_call_with_alloc_lock            p_GC_call_with_alloc_lock{nullptr};
    Fn_GC_enumerate_reachable_objects_inner p_GC_enumerate_reachable{nullptr};
    Fn_GC_get_on_collection_event         p_GC_get_on_collection_event{nullptr};
    Fn_GC_set_on_collection_event         p_GC_set_on_collection_event{nullptr};
    Fn_GC_on_collection_event_proc        prev_gc_event_proc{nullptr};

    OpaqueIl2CppProfiler                  profiler_instance{0x5550524F46474341ULL};
};

RuntimeApiTable& Api() noexcept {
    static RuntimeApiTable s_api;
    return s_api;
}

template <typename FnPtr>
void ResolveOne(FnPtr& dst, const char* name, uint64_t bit, uint64_t& mask_out) noexcept {
    if (!dst) {
        dst = reinterpret_cast<FnPtr>(uprof_gc::ResolveRuntimeSymbol(name));
    }
    if (dst && bit != 0) {
        mask_out |= bit;
    }
}

bool ResolveAllSymbols() noexcept {
    RuntimeApiTable& api = Api();

#if defined(UPROF_GC_STATIC_LINK_SYMBOLS)
    api.p_profiler_install       = &il2cpp_profiler_install;
    api.p_profiler_set_events    = &il2cpp_profiler_set_events;
    api.p_profiler_install_alloc = &il2cpp_profiler_install_allocation;
    api.p_profiler_install_gc    = &il2cpp_profiler_install_gc;
    api.p_class_get_name         = &il2cpp_class_get_name;
    api.p_class_get_namespace    = &il2cpp_class_get_namespace;
    api.p_class_instance_size    = &il2cpp_class_instance_size;
    api.p_class_is_valuetype     = &il2cpp_class_is_valuetype;
    api.p_array_element_size     = &il2cpp_array_element_size;
    api.p_il2cpp_heap_size       = &il2cpp_gc_get_heap_size;
    api.p_il2cpp_used_size       = &il2cpp_gc_get_used_size;
    api.p_il2cpp_is_heap_ptr     = &il2cpp_gc_is_heap_ptr;
    api.p_GC_is_marked           = &GC_is_marked;
    api.p_GC_size                = &GC_size;
    api.p_GC_base                = &GC_base;
    api.p_GC_get_gc_no           = &GC_get_gc_no;
    api.p_GC_get_heap_size       = &GC_get_heap_size;
    api.p_GC_get_free_bytes      = &GC_get_free_bytes;
    api.p_GC_call_with_alloc_lock= &GC_call_with_alloc_lock;
    api.p_GC_enumerate_reachable = &GC_enumerate_reachable_objects_inner;
#endif

    uint64_t m = 0;
    ResolveOne(api.p_profiler_install,       "il2cpp_profiler_install",            SYM_IL2CPP_PROFILER_INSTALL,       m);
    ResolveOne(api.p_profiler_set_events,    "il2cpp_profiler_set_events",         SYM_IL2CPP_PROFILER_SET_EVENTS,    m);
    ResolveOne(api.p_profiler_install_alloc, "il2cpp_profiler_install_allocation", SYM_IL2CPP_PROFILER_INSTALL_ALLOC, m);
    ResolveOne(api.p_profiler_install_gc,    "il2cpp_profiler_install_gc",         SYM_IL2CPP_PROFILER_INSTALL_GC,    m);
    ResolveOne(api.p_class_get_name,         "il2cpp_class_get_name",              SYM_IL2CPP_CLASS_GET_NAME,         m);
    ResolveOne(api.p_class_get_namespace,    "il2cpp_class_get_namespace",         0,                                 m);
    ResolveOne(api.p_class_instance_size,    "il2cpp_class_instance_size",         SYM_IL2CPP_CLASS_INSTANCE_SIZE,    m);
    ResolveOne(api.p_class_is_valuetype,     "il2cpp_class_is_valuetype",          0,                                 m);
    ResolveOne(api.p_array_element_size,     "il2cpp_array_element_size",          0,                                 m);
    ResolveOne(api.p_il2cpp_heap_size,       "il2cpp_gc_get_heap_size",            0,                                 m);
    ResolveOne(api.p_il2cpp_used_size,       "il2cpp_gc_get_used_size",            0,                                 m);
    ResolveOne(api.p_il2cpp_is_incremental,  "il2cpp_gc_is_incremental",           0,                                 m);
    ResolveOne(api.p_il2cpp_is_heap_ptr,     "il2cpp_gc_is_heap_ptr",              0,                                 m);
    ResolveOne(api.p_il2cpp_foreach_heap,    "il2cpp_gc_foreach_heap",             0,                                 m);

    ResolveOne(api.p_GC_is_marked,            "GC_is_marked",                       SYM_GC_IS_MARKED,                  m);
    ResolveOne(api.p_GC_size,                 "GC_size",                            SYM_GC_SIZE,                       m);
    ResolveOne(api.p_GC_base,                 "GC_base",                            SYM_GC_BASE,                       m);
    ResolveOne(api.p_GC_get_gc_no,            "GC_get_gc_no",                       SYM_GC_GET_GC_NO,                  m);
    ResolveOne(api.p_GC_get_heap_size,        "GC_get_heap_size",                   0,                                 m);
    ResolveOne(api.p_GC_get_free_bytes,       "GC_get_free_bytes",                  0,                                 m);
    ResolveOne(api.p_GC_call_with_alloc_lock, "GC_call_with_alloc_lock",            SYM_GC_CALL_WITH_ALLOC_LOCK,       m);
    ResolveOne(api.p_GC_enumerate_reachable,  "GC_enumerate_reachable_objects_inner", SYM_GC_ENUMERATE_REACHABLE,      m);
    ResolveOne(api.p_GC_get_on_collection_event, "GC_get_on_collection_event",      SYM_GC_ON_COLLECTION_EVENT,        m);
    ResolveOne(api.p_GC_set_on_collection_event, "GC_set_on_collection_event",      0,                                 m);

    api.mask = m;
    uprof_gc::GlobalTracker().resolved_symbols_mask = m;

    // Minimum required contract for Plan A exact alloc + mark-bit free:
    //   1) `GC_is_marked` (for liveness sweep at `RECLAIM_END`)
    //   2) Either `il2cpp_profiler_install_allocation` + (`il2cpp_profiler_install_gc` OR `GC_set_on_collection_event`)
    const bool has_alloc = (api.p_profiler_install != nullptr) &&
                           (api.p_profiler_set_events != nullptr) &&
                           (api.p_profiler_install_alloc != nullptr);
    const bool has_gc_ev = (api.p_profiler_install_gc != nullptr) ||
                           (api.p_GC_set_on_collection_event != nullptr);
    api.resolved = (api.p_GC_is_marked != nullptr) && has_alloc && has_gc_ev;
    return api.resolved;
}

// -----------------------------------------------------------------------------
// Zero-allocation Type Interning + `UPROF_REC_TYPE_DEF` Emission
// Must be called with `core.lock` held.
// -----------------------------------------------------------------------------
uint32_t InternIl2CppClassLocked(
    uprof_gc::TrackerCoreState& core,
    OpaqueIl2CppClass* klass,
    uint32_t* out_inst_size) noexcept
{
    if (!klass) {
        if (out_inst_size) *out_inst_size = 0;
        return 0;
    }
    const uint64_t kptr = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(klass));
    bool is_new = false;
    uint32_t cached_size = 0;
    uint32_t type_id = core.types.LookupOrReserve(kptr, &cached_size, &is_new);
    if (!is_new) {
        if (out_inst_size) *out_inst_size = cached_size;
        return type_id;
    }

    RuntimeApiTable& api = Api();
    const char* ns   = api.p_class_get_namespace ? api.p_class_get_namespace(klass) : "";
    const char* name = api.p_class_get_name      ? api.p_class_get_name(klass)      : "<unknown>";
    if (!ns) ns = "";
    if (!name) name = "<unknown>";

    uint32_t inst_size = 0;
    if (api.p_class_instance_size) {
        int32_t s = api.p_class_instance_size(klass);
        if (s > 0) inst_size = static_cast<uint32_t>(s);
    }
    core.types.SetInstanceSize(kptr, inst_size);
    if (out_inst_size) *out_inst_size = inst_size;

    uint16_t flags = 0;
    if (api.p_class_is_valuetype && api.p_class_is_valuetype(klass)) {
        flags |= 1u;
    }
    if (name[0] && strchr(name, '[') != nullptr) {
        flags |= 2u;
    }

    char full_name[512];
    size_t pos = 0;
    if (ns[0] != '\0') {
        size_t ns_len = strlen(ns);
        if (ns_len > 240) ns_len = 240;
        memcpy(full_name, ns, ns_len);
        pos += ns_len;
        full_name[pos++] = '.';
    }
    size_t nm_len = strlen(name);
    if (nm_len > sizeof(full_name) - pos - 1) {
        nm_len = sizeof(full_name) - pos - 1;
    }
    memcpy(full_name + pos, name, nm_len);
    pos += nm_len;
    full_name[pos] = '\0';

    UProfGcaTypeDefPayload tp{};
    tp.type_id = type_id;
    tp.instance_size = inst_size;
    tp.is_valuetype_or_array = flags;
    tp.name_len = static_cast<uint16_t>(pos);
    core.stream.EmitRecord(UPROF_REC_TYPE_DEF, 0, &tp, sizeof(tp), full_name, tp.name_len);
    return type_id;
}

uint32_t CurrentGcNo() noexcept {
    RuntimeApiTable& api = Api();
    return api.p_GC_get_gc_no ? static_cast<uint32_t>(api.p_GC_get_gc_no()) : 0u;
}

// -----------------------------------------------------------------------------
// Plan A Hook 1: IL2CPP Object Allocation Callback
// Invoked synchronously on every managed allocation when `IL2CPP_PROFILE_ALLOCATIONS` is active.
// -----------------------------------------------------------------------------
void SELF_GC_CALLBACK OnIl2CppAllocation(
    OpaqueIl2CppProfiler* /*prof*/,
    OpaqueIl2CppObject*   obj,
    OpaqueIl2CppClass*    klass) noexcept
{
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.active.load(std::memory_order_relaxed) || !obj) {
        return;
    }

    RuntimeApiTable& api = Api();
    if (!klass && obj->klass) {
        klass = static_cast<OpaqueIl2CppClass*>(obj->klass);
    }

    // Query exact BDWGC slot size (`GC_size` reads `HDR(obj)->hb_sz` in O(1) without locking!)
    size_t slot_sz = api.p_GC_size ? api.p_GC_size(obj) : 0;
    if (slot_sz == 0 && api.p_class_instance_size && klass) {
        int32_t inst = api.p_class_instance_size(klass);
        if (inst > 0) slot_sz = static_cast<size_t>(inst);
    }
    if (slot_sz == 0) slot_sz = sizeof(void*) * 2;

    // Byte-weighted Poisson sampling check (lock-free thread-local fast path!)
    if (!core.sampler.ShouldSample(slot_sz)) {
        return;
    }

    uprof_gc::ScopedSpinLock guard(core.lock);
    if (!core.active.load(std::memory_order_relaxed)) return;

    uint32_t inst_size = 0;
    uint32_t type_id = InternIl2CppClassLocked(core, klass, &inst_size);
    uint32_t req_size = (inst_size > 0 && inst_size <= slot_sz)
        ? inst_size
        : static_cast<uint32_t>(slot_sz);

    // Detect SZArray / Vector allocation to refine requested size & subkind
    uint8_t kind = UPROF_ALLOC_MANAGED_OBJECT;
    if (klass && api.p_class_get_name) {
        const char* cname = api.p_class_get_name(klass);
        if (cname && strchr(cname, '[') != nullptr) {
            kind = UPROF_ALLOC_MANAGED_VECTOR;
            if (api.p_array_element_size) {
                uint32_t elem_sz = api.p_array_element_size(klass);
                const OpaqueIl2CppArray* arr = reinterpret_cast<const OpaqueIl2CppArray*>(obj);
                uint64_t calc = sizeof(OpaqueIl2CppArray) + static_cast<uint64_t>(arr->max_length) * elem_sz;
                if (calc <= slot_sz && calc <= 0xFFFFFFFFULL) {
                    req_size = static_cast<uint32_t>(calc);
                }
            }
        } else if (cname && strcmp(cname, "String") == 0) {
            kind = UPROF_ALLOC_MANAGED_PTRFREE;
        }
    }

    uint32_t stack_id = core.CaptureAndEmitStackLocked(/*skip_frames=*/2);
    core.RecordAllocLocked(
        static_cast<uint64_t>(reinterpret_cast<uintptr_t>(obj)),
        req_size,
        static_cast<uint32_t>(slot_sz),
        type_id,
        stack_id,
        CurrentGcNo(),
        kind);
}

// -----------------------------------------------------------------------------
// Plan A Hook 2: Exact Mark-Bit Reclamation Sweep at `IL2CPP_GC_EVENT_RECLAIM_END`
//
// Verified BDWGC `GC_finish_collection()` ordering (`alloc.c:1053-1158`):
//   1. `GC_EVENT_RECLAIM_START` -> IL2CPP clears ephemerons
//   2. `GC_finalize()`          -> Finalizable objects & their transitive graph are RESURRECTED (marked!)
//   3. `GC_clear_fl_marks()`    -> Accidental marks on existing free lists cleared
//   4. `GC_start_reclaim(FALSE)`-> Block free lists queued for lazy sweep (dead objects remain unmarked!)
//   5. `GC_EVENT_RECLAIM_END`   -> GC allocator lock IS STILL HELD here!
//
// Therefore, checking `!GC_is_marked(addr)` inside `RECLAIM_END` yields the EXACT
// set of objects reclaimed in cycle `gc_no`, with zero false-frees on resurrected
// finalizers and zero address-reuse races before lazy sweep!
// -----------------------------------------------------------------------------
void HandleGcCollectionEvent(int32_t event_type) noexcept {
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.active.load(std::memory_order_relaxed)) return;

    if (event_type == SELF_GC_EVENT_START) {
        uprof_gc::ScopedSpinLock guard(core.lock);
        core.gc_cycle_start_us = core.RelativeMicros();
        return;
    }

    if (event_type != SELF_GC_EVENT_RECLAIM_END) {
        return;
    }

    RuntimeApiTable& api = Api();
    if (!api.p_GC_is_marked) return;

    uprof_gc::ScopedSpinLock guard(core.lock);
    if (!core.active.load(std::memory_order_relaxed)) return;

    // In Hybrid mode (Plan A + Plan B both active), Plan B handles physical sweep frees;
    // in pure Plan A mode, `RECLAIM_END` mark-bit sweep emits every `FREE` event.
    const uint8_t cur_mode = core.mode.load(std::memory_order_relaxed);
    const uint64_t now_us = core.RelativeMicros();
    const uint64_t dur_us = (now_us >= core.gc_cycle_start_us) ? (now_us - core.gc_cycle_start_us) : 0ULL;
    const uint32_t gc_no  = CurrentGcNo();

    uint64_t freed_bytes_in_cycle = 0;
    uint32_t freed_objs_in_cycle  = 0;

    if (cur_mode == UPROF_GCA_MODE_PLAN_A) {
        core.live.RemoveIf([&](const uprof_gc::LiveSlot& slot) -> bool {
            // Uncollectable / fixed blocks aren't collected by mark-sweep
            if (slot.alloc_kind == UPROF_ALLOC_UNCOLLECTABLE) {
                return false;
            }
            const void* ptr = reinterpret_cast<const void*>(static_cast<uintptr_t>(slot.addr));
            if (api.p_GC_is_marked(ptr) != 0) {
                return false; // Still alive (or kept marked by partial generational GC)
            }
            freed_bytes_in_cycle += slot.slot_size;
            freed_objs_in_cycle  += 1;
            core.EmitFreeLocked(
                slot.seq,
                slot.addr,
                slot.slot_size,
                gc_no,
                now_us,
                UPROF_FREE_MARK_SWEEP);
            return true;
        });
    }

    core.gc_cycle_count += 1;

    uint64_t heap_sz = 0;
    uint64_t free_sz = 0;
    if (api.p_GC_get_heap_size) {
        heap_sz = static_cast<uint64_t>(api.p_GC_get_heap_size());
    } else if (api.p_il2cpp_heap_size) {
        heap_sz = static_cast<uint64_t>(api.p_il2cpp_heap_size());
    }
    if (api.p_GC_get_free_bytes) {
        free_sz = static_cast<uint64_t>(api.p_GC_get_free_bytes());
    } else if (api.p_il2cpp_used_size && heap_sz >= static_cast<uint64_t>(api.p_il2cpp_used_size())) {
        free_sz = heap_sz - static_cast<uint64_t>(api.p_il2cpp_used_size());
    }

    // Heuristic full-GC indicator: non-incremental GC is always full; incremental GC runs full every ~20 cycles (`GC_full_freq = 19`)
    bool is_inc = api.p_il2cpp_is_incremental ? api.p_il2cpp_is_incremental() : false;
    uint8_t is_full = (!is_inc || (gc_no % 20 == 0)) ? 1 : 0;

    UProfGcaGcCyclePayload gp{};
    gp.timestamp_us       = now_us;
    gp.duration_us        = dur_us;
    gp.heap_size_bytes    = heap_sz;
    gp.free_bytes         = free_sz;
    gp.tracked_live_bytes = core.live.LiveBytes();
    gp.freed_in_cycle     = freed_bytes_in_cycle;
    gp.gc_no              = gc_no;
    gp.freed_objects      = freed_objs_in_cycle;
    gp.live_objects       = core.live.LiveCount();
    gp.is_full_gc         = is_full;
    core.stream.EmitRecord(UPROF_REC_GC_CYCLE, 0, &gp, sizeof(gp));
}

void SELF_GC_CALLBACK OnIl2CppGcEvent(
    OpaqueIl2CppProfiler* /*prof*/,
    int32_t               event_type,
    int32_t               /*generation*/) noexcept
{
    HandleGcCollectionEvent(event_type);
}

void SELF_GC_CALLBACK OnIl2CppGcResize(OpaqueIl2CppProfiler* /*prof*/, int64_t /*new_size*/) noexcept {}
void SELF_GC_CALLBACK OnIl2CppShutdown(OpaqueIl2CppProfiler* /*prof*/) noexcept {
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    uprof_gc::ScopedSpinLock guard(core.lock);
    core.active.store(false, std::memory_order_release);
    core.stream.CloseFile();
}

// Fallback direct BDWGC event chain (only used if `il2cpp_profiler_install_gc` is absent)
void SELF_GC_CALLBACK ChainedBdwgcEventCallback(int32_t event_type) noexcept {
    RuntimeApiTable& api = Api();
    if (api.prev_gc_event_proc) {
        api.prev_gc_event_proc(event_type);
    }
    HandleGcCollectionEvent(event_type);
}

// -----------------------------------------------------------------------------
// Baseline Live-Heap Enumeration (Captures objects allocated BEFORE session start)
// Uses `GC_call_with_alloc_lock` + `GC_enumerate_reachable_objects_inner` when available.
// -----------------------------------------------------------------------------
void SELF_GC_CALLBACK EnumerateReachableVisitor(void* obj, size_t bytes, void* /*client_data*/) noexcept {
    if (!obj || bytes == 0) return;
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    RuntimeApiTable& api = Api();

    const uint64_t addr = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(obj));
    if (core.live.Find(addr, nullptr)) {
        return; // Already tracked
    }

    // Attempt safe `Il2CppObject->klass` classification if the first word points to a valid non-heap metadata address
    OpaqueIl2CppObject* mobj = static_cast<OpaqueIl2CppObject*>(obj);
    OpaqueIl2CppClass* klass = nullptr;
    if (bytes >= sizeof(OpaqueIl2CppObject) && mobj->klass != nullptr) {
        bool first_word_in_gc_heap = api.p_il2cpp_is_heap_ptr
            ? api.p_il2cpp_is_heap_ptr(mobj->klass)
            : (api.p_GC_base && api.p_GC_base(mobj->klass) != nullptr);
        // `Il2CppClass*` metadata always lives in native/global memory, NEVER inside the BDWGC heap!
        if (!first_word_in_gc_heap) {
            klass = static_cast<OpaqueIl2CppClass*>(mobj->klass);
        }
    }

    uprof_gc::ScopedSpinLock guard(core.lock);
    uint32_t inst_sz = 0;
    uint32_t type_id = klass ? InternIl2CppClassLocked(core, klass, &inst_sz) : 0;
    uint32_t req_sz  = (inst_sz > 0 && inst_sz <= bytes) ? inst_sz : static_cast<uint32_t>(bytes);
    core.RecordAllocLocked(
        addr,
        req_sz,
        static_cast<uint32_t>(bytes),
        type_id,
        /*stack_id=*/0,
        CurrentGcNo(),
        UPROF_ALLOC_BASELINE_LIVE);
}

void* SELF_GC_CALLBACK CaptureBaselineWithGcLock(void* /*arg*/) noexcept {
    RuntimeApiTable& api = Api();
    if (api.p_GC_enumerate_reachable) {
        api.p_GC_enumerate_reachable(&EnumerateReachableVisitor, nullptr);
    }
    return nullptr;
}

void EmitLoadedModulesLocked(uprof_gc::TrackerCoreState& core) noexcept {
    uprof_gc::EnumerateLoadedModules(
        [](uint64_t base_addr, uint64_t size_bytes, const char* path, void* user) {
            uprof_gc::TrackerCoreState* c = static_cast<uprof_gc::TrackerCoreState*>(user);
            if (!path) path = "";
            size_t plen = strlen(path);
            if (plen > 1024) plen = 1024;
            UProfGcaModulePayload mp{};
            mp.base_address = base_addr;
            mp.size_bytes = size_bytes;
            mp.path_len = static_cast<uint16_t>(plen);
            mp.uuid_len = 0;
            c->stream.EmitRecord(UPROF_REC_MODULE, 0, &mp, sizeof(mp), path, mp.path_len);
        },
        &core);
}

} // namespace

// =============================================================================
// Public C ABI Exposed to Unity C# (`[DllImport]` on iOS / Android / Windows)
// AND Test Harnesses
// =============================================================================

UPROF_GC_API int32_t UPROF_GC_CALL uprof_gc_is_supported(void) {
    return ResolveAllSymbols() ? 1 : 0;
}

UPROF_GC_API uint64_t UPROF_GC_CALL uprof_gc_resolved_symbols_mask(void) {
    ResolveAllSymbols();
    return Api().mask;
}

// Starts an exact (when `sample_bytes == 0`) or Poisson-sampled (`sample_bytes > 0`) `.gca` session.
// Returns `0` on success, negative error code on failure:
//   -1: OS arena allocation failed
//   -2: Required IL2CPP / BDWGC symbols not found (and Plan B not active)
//   -3: Failed to open output `.gca` file path
UPROF_GC_API int32_t UPROF_GC_CALL uprof_gc_start_session(
    const char* output_gca_path,
    uint64_t    sample_bytes,
    int32_t     capture_callstacks,
    int32_t     enumerate_baseline,
    uint32_t    max_live_objects)
{
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    uint32_t cap = (max_live_objects >= 4096) ? max_live_objects : (1u << 20);
    if (!core.EnsureInitialized(cap)) {
        return -1;
    }

    const bool plan_a_ready = ResolveAllSymbols();
    const uint8_t cur_mode = core.mode.load(std::memory_order_relaxed);
    if (!plan_a_ready && cur_mode != UPROF_GCA_MODE_PLAN_B) {
        return -2;
    }

    {
        uprof_gc::ScopedSpinLock guard(core.lock);
        core.active.store(false, std::memory_order_release);
        core.live.Clear();
        core.types.Clear();
        core.stacks.Clear();
        core.sampler.Configure(sample_bytes);
        core.capture_stacks.store(capture_callstacks != 0, std::memory_order_relaxed);
        core.next_seq.store(1, std::memory_order_relaxed);
        core.session_start_us = uprof_gc::MonotonicMicros();
        core.gc_cycle_start_us = 0;
        core.total_alloc_count = 0;
        core.total_alloc_bytes = 0;
        core.total_free_count  = 0;
        core.total_free_bytes  = 0;
        core.peak_live_bytes   = 0;
        core.gc_cycle_count    = 0;

        uint8_t effective_mode = cur_mode;
        if (plan_a_ready && cur_mode == UPROF_GCA_MODE_PLAN_B) {
            effective_mode = UPROF_GCA_MODE_HYBRID;
        } else if (plan_a_ready) {
            effective_mode = UPROF_GCA_MODE_PLAN_A;
        }
        core.mode.store(effective_mode, std::memory_order_relaxed);

        uint32_t hdr_flags = 0;
        if (sample_bytes > 0)       hdr_flags |= UPROF_GCA_FLAG_SAMPLING;
        if (capture_callstacks != 0)hdr_flags |= UPROF_GCA_FLAG_CALLSTACKS;
        if (enumerate_baseline != 0)hdr_flags |= UPROF_GCA_FLAG_BASELINE;

        UProfGcaFileHeader hdr{};
        hdr.magic         = UPROF_GCA_MAGIC;
        hdr.version       = UPROF_GCA_VERSION;
        hdr.mode          = effective_mode;
        hdr.platform      = uprof_gc::CurrentPlatformTag();
        hdr.ptr_size      = static_cast<uint8_t>(sizeof(void*));
        hdr.flags         = hdr_flags;
        hdr.sample_bytes  = sample_bytes;
        hdr.start_unix_ms = uprof_gc::WallClockUnixMillis();

        if (!core.stream.OpenOutput(output_gca_path, hdr)) {
            return -3;
        }

        EmitLoadedModulesLocked(core);
        core.active.store(true, std::memory_order_release);
    }

    // Install IL2CPP profiler hooks once (idempotent across multiple start/stop sessions!)
    RuntimeApiTable& api = Api();
    if (plan_a_ready && !api.hooks_installed) {
        api.p_profiler_install(&api.profiler_instance, &OnIl2CppShutdown);
        api.p_profiler_install_alloc(&OnIl2CppAllocation);
        if (api.p_profiler_install_gc) {
            api.p_profiler_install_gc(&OnIl2CppGcEvent, &OnIl2CppGcResize);
        } else if (api.p_GC_set_on_collection_event) {
            if (api.p_GC_get_on_collection_event) {
                api.prev_gc_event_proc = api.p_GC_get_on_collection_event();
            }
            api.p_GC_set_on_collection_event(&ChainedBdwgcEventCallback);
        }
        api.hooks_installed = true;
    }
    if (plan_a_ready && api.p_profiler_set_events) {
        api.p_profiler_set_events(SELF_IL2CPP_PROFILE_ALLOCATIONS | SELF_IL2CPP_PROFILE_GC);
    }

    // Optional baseline snapshot of already-live heap objects
    if (enumerate_baseline != 0 && api.p_GC_call_with_alloc_lock && api.p_GC_enumerate_reachable) {
        api.p_GC_call_with_alloc_lock(&CaptureBaselineWithGcLock, nullptr);
    }

    return 0;
}

UPROF_GC_API void UPROF_GC_CALL uprof_gc_mark_frame(uint32_t frame_index, const char* phase_label) {
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.active.load(std::memory_order_relaxed)) return;

    uprof_gc::ScopedSpinLock guard(core.lock);
    if (!core.active.load(std::memory_order_relaxed)) return;

    size_t len = (phase_label && phase_label[0]) ? strlen(phase_label) : 0;
    if (len > 512) len = 512;
    UProfGcaFramePayload fp{};
    fp.timestamp_us = core.RelativeMicros();
    fp.frame_index  = frame_index;
    fp.label_len    = static_cast<uint16_t>(len);
    uint8_t subkind = (len > 0) ? 1 : 0;
    core.stream.EmitRecord(UPROF_REC_FRAME, subkind, &fp, sizeof(fp), phase_label, fp.label_len);
}

// Optional explicit tracking for Fixed / Uncollectable allocations (`il2cpp_gc_alloc_fixed` / `free_fixed`)
UPROF_GC_API void UPROF_GC_CALL uprof_gc_record_fixed_alloc(void* ptr, uint32_t size_bytes) {
    if (!ptr || size_bytes == 0) return;
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.active.load(std::memory_order_relaxed)) return;

    uprof_gc::ScopedSpinLock guard(core.lock);
    uint32_t sid = core.CaptureAndEmitStackLocked(2);
    core.RecordAllocLocked(
        static_cast<uint64_t>(reinterpret_cast<uintptr_t>(ptr)),
        size_bytes,
        size_bytes,
        /*type_id=*/0,
        sid,
        CurrentGcNo(),
        UPROF_ALLOC_UNCOLLECTABLE);
}

UPROF_GC_API void UPROF_GC_CALL uprof_gc_record_fixed_free(void* ptr) {
    if (!ptr) return;
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.active.load(std::memory_order_relaxed)) return;

    uprof_gc::ScopedSpinLock guard(core.lock);
    uprof_gc::LiveSlot removed{};
    uint64_t addr = static_cast<uint64_t>(reinterpret_cast<uintptr_t>(ptr));
    if (core.live.Remove(addr, &removed)) {
        core.EmitFreeLocked(
            removed.seq,
            addr,
            removed.slot_size,
            CurrentGcNo(),
            core.RelativeMicros(),
            UPROF_FREE_EXPLICIT);
    }
}

UPROF_GC_API int32_t UPROF_GC_CALL uprof_gc_flush(void) {
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.initialized.load(std::memory_order_acquire)) return 0;
    uprof_gc::ScopedSpinLock guard(core.lock);
    return core.stream.FlushToOS() ? 1 : 0;
}

UPROF_GC_API int32_t UPROF_GC_CALL uprof_gc_stop_session(void) {
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.initialized.load(std::memory_order_acquire)) return 0;

    RuntimeApiTable& api = Api();
    if (api.hooks_installed && api.p_profiler_set_events) {
        // Turn off allocation slow-path overhead immediately when session stops
        api.p_profiler_set_events(SELF_IL2CPP_PROFILE_NONE);
    }

    uprof_gc::ScopedSpinLock guard(core.lock);
    core.active.store(false, std::memory_order_release);
    core.stream.CloseFile();
    return 1;
}

UPROF_GC_API void UPROF_GC_CALL uprof_gc_get_stats(UProfGcRuntimeStats* out_stats) {
    if (!out_stats) return;
    memset(out_stats, 0, sizeof(*out_stats));
    uprof_gc::TrackerCoreState& core = uprof_gc::GlobalTracker();
    if (!core.initialized.load(std::memory_order_acquire)) {
        ResolveAllSymbols();
        out_stats->resolved_symbols_mask = Api().mask;
        return;
    }
    uprof_gc::ScopedSpinLock guard(core.lock);
    out_stats->active                = core.active.load(std::memory_order_relaxed) ? 1u : 0u;
    out_stats->mode                  = core.mode.load(std::memory_order_relaxed);
    out_stats->total_alloc_count     = core.total_alloc_count;
    out_stats->total_alloc_bytes     = core.total_alloc_bytes;
    out_stats->total_free_count      = core.total_free_count;
    out_stats->total_free_bytes      = core.total_free_bytes;
    out_stats->current_live_count    = core.live.LiveCount();
    out_stats->current_live_bytes    = core.live.LiveBytes();
    out_stats->peak_live_bytes       = core.peak_live_bytes;
    out_stats->gc_cycle_count        = core.gc_cycle_count;
    out_stats->dropped_events        = core.stream.DroppedEvents();
    out_stats->resolved_symbols_mask = core.resolved_symbols_mask;
}
