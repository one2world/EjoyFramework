/* =============================================================================
 * uprof_bdwgc_hook_stub.c
 * Minimal 15-line pure C translation unit to drop into `external/bdwgc/` when
 * applying Plan B (`unity_bdwgc_plan_b.patch`) on Windows (`GameAssembly.dll`),
 * Android (`libil2cpp.so`), or iOS (`UnityFramework`).
 *
 * Defines `g_uprof_bdwgc_sink` and exports `uprof_bdwgc_register_sink` directly
 * from the IL2CPP module so `UProfBdwgcPlanBHooks.cpp` can either statically
 * link or dynamically attach at runtime via `GetProcAddress` / `dlsym`.
 * =============================================================================
 */

#define UPROF_BDWGC_EXPORT_SINK 1
#include "uprof_bdwgc_hook.h"

UPROF_BDWGC_HOOK_VIS volatile const UProfBdwgcHookSink* g_uprof_bdwgc_sink = NULL;

UPROF_BDWGC_HOOK_VIS void UPROF_BDWGC_CALL uprof_bdwgc_register_sink(const UProfBdwgcHookSink* sink)
{
    g_uprof_bdwgc_sink = sink;
}
