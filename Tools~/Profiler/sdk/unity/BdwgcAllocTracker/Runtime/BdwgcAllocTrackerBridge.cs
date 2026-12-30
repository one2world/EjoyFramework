using System;
using System.Runtime.InteropServices;

namespace UnityProfiler.BdwgcAllocTracker
{
    public enum BdwgcTrackMode : byte
    {
        PlanA_Il2CppMarkBit = 1,
        PlanB_BdwgcSourceHook = 2,
        Hybrid_PlanAAndPlanB = 3,
    }

    [StructLayout(LayoutKind.Sequential)]
    public struct BdwgcRuntimeStats
    {
        public uint Active;
        public uint Mode;
        public ulong TotalAllocCount;
        public ulong TotalAllocBytes;
        public ulong TotalFreeCount;
        public ulong TotalFreeBytes;
        public ulong CurrentLiveCount;
        public ulong CurrentLiveBytes;
        public ulong PeakLiveBytes;
        public ulong GcCycleCount;
        public ulong DroppedEvents;
        public ulong ResolvedSymbolsMask;

        public bool IsActive => Active != 0;
        public BdwgcTrackMode TrackMode => (BdwgcTrackMode)Mode;
    }

    /// <summary>
    /// Cross-platform Unity IL2CPP Bridge for Exact BDWGC `malloc/free`-style Memory Tracking.
    /// Supports both Plan A (unmodified engine via IL2CPP profiler + `RECLAIM_END` `GC_is_marked`)
    /// and Plan B (patched `external/bdwgc` reclaim/disclaim/alloc/free source hooks).
    ///
    /// Platform P/Invoke Binding:
    ///   - iOS (`UNITY_IOS && !UNITY_EDITOR`): `__Internal` (statically compiled into UnityFramework)
    ///   - Source Plugin inside IL2CPP (`UPROF_GC_SOURCE_PLUGIN` on Android / Windows / iOS): `__Internal`
    ///   - Prebuilt Shared Plugin (`UProfBdwgcTracker.dll` on Windows x64, `libUProfBdwgcTracker.so` on Android): `"UProfBdwgcTracker"`
    /// </summary>
    public static class BdwgcAllocTrackerBridge
    {
#if (UNITY_IOS || UNITY_TVOS || UNITY_WEBGL || UPROF_GC_SOURCE_PLUGIN) && !UNITY_EDITOR
        private const string NativeLib = "__Internal";
#else
        private const string NativeLib = "UProfBdwgcTracker";
#endif

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        private static extern int uprof_gc_is_supported();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        private static extern ulong uprof_gc_resolved_symbols_mask();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        private static extern int uprof_gc_start_session(
            [MarshalAs(UnmanagedType.LPUTF8Str)] string outputGcaPath,
            ulong sampleBytes,
            int captureCallstacks,
            int enumerateBaseline,
            uint maxLiveObjects);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        private static extern void uprof_gc_mark_frame(
            uint frameIndex,
            [MarshalAs(UnmanagedType.LPUTF8Str)] string phaseLabel);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        private static extern int uprof_gc_flush();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        private static extern int uprof_gc_stop_session();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        private static extern void uprof_gc_get_stats(out BdwgcRuntimeStats outStats);

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        private static extern int uprof_gc_plan_b_install_hooks();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        private static extern void uprof_gc_plan_b_uninstall_hooks();

        [DllImport(NativeLib, CallingConvention = CallingConvention.Cdecl)]
        private static extern int uprof_gc_plan_b_register_disclaim_kinds(
            int kind0,
            int kind1,
            int kind2,
            int kind3);

        /// <summary>
        /// Returns true if the current IL2CPP runtime exposes the required symbols for Plan A.
        /// </summary>
        public static bool IsPlanASupported()
        {
            try
            {
                return uprof_gc_is_supported() != 0;
            }
            catch (DllNotFoundException)
            {
                return false;
            }
            catch (EntryPointNotFoundException)
            {
                return false;
            }
        }

        /// <summary>
        /// Installs Plan B BDWGC source hooks (`uprof_bdwgc_hook.h` sink) if running on a Plan B patched build.
        /// Call this before <see cref="StartSession"/> to activate Plan B or Hybrid (Plan A + Plan B) mode.
        /// </summary>
        public static bool EnablePlanBSourceHooks()
        {
            return uprof_gc_plan_b_install_hooks() == 0;
        }

        /// <summary>
        /// Optional Plan B2: Registers official BDWGC `GC_register_disclaim_proc` callbacks when BDWGC
        /// is compiled with `-DENABLE_DISCLAIM` (returns number of registered kinds, or -1 if unsupported).
        /// </summary>
        public static int EnablePlanBDisclaimKinds(int ptrFreeKind = 0, int normalKind = 1, int gcjKind = 3, int gcjVectorKind = 4)
        {
            return uprof_gc_plan_b_register_disclaim_kinds(ptrFreeKind, normalKind, gcjKind, gcjVectorKind);
        }

        /// <summary>
        /// Starts recording exact (`sampleMeanBytes = 0`) or byte-Poisson sampled (`sampleMeanBytes > 0`, e.g. 4096)
        /// BDWGC `ALLOC` + `FREE` events to <paramref name="outputGcaPath"/>.
        /// </summary>
        public static void StartSession(
            string outputGcaPath,
            ulong sampleMeanBytes = 0,
            bool captureCallstacks = true,
            bool enumerateBaselineLiveHeap = true,
            uint maxLiveObjectsCapacity = 1u << 20)
        {
            if (string.IsNullOrWhiteSpace(outputGcaPath))
                throw new ArgumentException("Output .gca path must not be empty.", nameof(outputGcaPath));

            int rc = uprof_gc_start_session(
                outputGcaPath,
                sampleMeanBytes,
                captureCallstacks ? 1 : 0,
                enumerateBaselineLiveHeap ? 1 : 0,
                maxLiveObjectsCapacity);

            if (rc != 0)
            {
                throw new InvalidOperationException(
                    $"Failed to start BDWGC Alloc/Free session (code={rc}, symbolsMask=0x{uprof_gc_resolved_symbols_mask():X}). " +
                    "Ensure IL2CPP scripting backend is active (or Plan B hooks are installed) and output directory is writable.");
            }
        }

        /// <summary>
        /// Emits a frame tick or named scene/phase boundary (e.g. `"EnterBattle"`, `"Peak"`, `"ReturnedLobby"`)
        /// into the `.gca` stream for `A -> B -> A'` window leak intersection analysis.
        /// </summary>
        public static void MarkFrameOrPhase(uint frameIndex, string phaseLabel = null)
        {
            uprof_gc_mark_frame(frameIndex, phaseLabel ?? string.Empty);
        }

        public static void Flush()
        {
            uprof_gc_flush();
        }

        public static void StopSession()
        {
            uprof_gc_stop_session();
        }

        public static BdwgcRuntimeStats GetStats()
        {
            uprof_gc_get_stats(out var stats);
            return stats;
        }
    }
}
