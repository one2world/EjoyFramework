using System;
using UnityEngine.Profiling;

namespace EjoyFramework.GamePlay.Netcode
{
    /// <summary>Publish per-frame metadata on the Unity thread. Tag 1 contains three Int64 values:
    /// cumulative replay ticks, cumulative corrections, and most recent correction cost in ns.</summary>
    public static class PredictionProfiler
    {
        public static readonly Guid MetadataId = new Guid("8d9f7f90-43a7-4268-b6e9-28e18e5c1431");
        private static readonly long[] Values = new long[3];

        [System.Diagnostics.Conditional("ENABLE_PROFILER")]
        public static void Publish(Prediction.IPredictionMetrics session)
        {
            if (!Profiler.enabled) return;
            Values[0] = session.ReplayTicks;
            Values[1] = session.Corrections;
            Values[2] = (long)(session.LastReplayMs * 1000000);
            Profiler.EmitFrameMetaData(MetadataId, 1, Values);
        }
    }
}
