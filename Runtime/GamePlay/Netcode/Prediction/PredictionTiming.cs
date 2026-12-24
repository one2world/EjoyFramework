using System;

namespace EjoyFramework.GamePlay.Netcode.Prediction
{
    public interface IPredictionMetrics
    {
        long ReplayTicks { get; }
        long Corrections { get; }
        double LastReplayMs { get; }
    }

    /// <summary>One per admitted connection. Sample ordered server timestamps in seconds, not wall clock time.</summary>
    public sealed class PredictionTiming
    {
        private readonly NetworkClock clock;
        private readonly int maxLead, snapshotInterval;
        private double previousRtt, lastServerTime = -1, lastLocalTime;
        public double JitterSeconds { get; private set; }
        public double InterpolationSeconds { get; private set; }
        public int LeadTicks { get; private set; }
        public int RedundancyTicks { get; private set; }
        public int TickRate { get; }

        public PredictionTiming(int tickRate, int ticksPerSnapshot = 1, int maxLeadTicks = 12)
        {
            if (tickRate < 1 || tickRate > 1000 || ticksPerSnapshot < 1 || ticksPerSnapshot > 4096 ||
                maxLeadTicks < 1 || maxLeadTicks > 4096) throw new ArgumentOutOfRangeException();
            clock = new NetworkClock(tickRate);
            TickRate = tickRate;
            maxLead = maxLeadTicks;
            snapshotInterval = ticksPerSnapshot;
        }

        public bool Observe(double serverSeconds, double localSeconds, double rttSeconds, double lossFraction)
        {
            if (!(serverSeconds >= 0 && serverSeconds <= uint.MaxValue / clock.TickRateHz) ||
                !(localSeconds >= 0 && localSeconds < double.PositiveInfinity) ||
                !(rttSeconds >= 0 && rttSeconds < double.PositiveInfinity) ||
                !(lossFraction >= 0 && lossFraction <= 1)) throw new ArgumentOutOfRangeException();
            if (serverSeconds <= lastServerTime || localSeconds < lastLocalTime) return false;

            if (lastServerTime >= 0) JitterSeconds += (Math.Abs(rttSeconds - previousRtt) - JitterSeconds) * 0.125;
            previousRtt = rttSeconds;
            lastServerTime = serverSeconds;
            lastLocalTime = localSeconds;
            clock.OnServerTimeReceived(serverSeconds, localSeconds, rttSeconds);
            int lossMargin = (int)Math.Ceiling(4 * lossFraction);
            double variation = Math.Ceiling(2 * JitterSeconds * TickRate);
            LeadTicks = (int)Math.Min(maxLead, 1 + Math.Ceiling(clock.SmoothedRttSeconds * TickRate * 0.5) + variation + lossMargin);
            RedundancyTicks = (int)Math.Min(maxLead, 1 + variation + lossMargin);
            InterpolationSeconds = (snapshotInterval * 2 + Math.Min(maxLead, variation + lossMargin)) / TickRate;
            return true;
        }

        public uint TargetTick(double localSeconds)
        {
            if (lastServerTime < 0 || !(localSeconds >= lastLocalTime && localSeconds < double.PositiveInfinity))
                throw new InvalidOperationException("A current timing sample is required.");
            return checked(clock.TimeToTick(clock.EstimateServerTimeSeconds(localSeconds)) + (uint)LeadTicks);
        }

        public double RenderTime(double localSeconds) => clock.CalculateRenderTimeSeconds(localSeconds, InterpolationSeconds);
    }

    /// <summary>Project only visual fields. Use a separate instance per lifetime and clear on teleports.</summary>
    public sealed class PredictionSmoother<T> where T : unmanaged
    {
        public delegate void Project(in T state, Span<float> output);
        private readonly Project project;
        private readonly float[] before, after;
        private readonly PredictionPresentationOffset offset;

        public PredictionSmoother(int dimensions, Project project)
        {
            this.project = project ?? throw new ArgumentNullException(nameof(project));
            offset = new PredictionPresentationOffset(dimensions);
            before = new float[dimensions];
            after = new float[dimensions];
        }

        public void Clear() => offset.Clear();
        public void Correct(in T oldHead, in T newHead)
        {
            project(in oldHead, before);
            project(in newHead, after);
            offset.Correct(before, after);
        }

        public void Render(in T current, Span<float> output, double deltaSeconds, double halfLifeSeconds)
        {
            project(in current, after);
            offset.Advance(deltaSeconds, halfLifeSeconds);
            offset.Apply(after, output);
        }
    }
}
