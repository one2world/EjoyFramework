using System;
using System.Diagnostics;
using EjoyFramework.Core;
using EjoyFramework.Core.Benchmarking;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Timer;

// Run only in an isolated validation process. This probe drives the timer manually.
internal static class GameOperationProbe
{
    private static async SingleUseOperation<int> Wait(ITimerManager timers, SingleUseOperation<int> input)
    {
        int value = await input;
        await timers.WaitFramesAsync();
        await timers.WaitFramesAsync(2);
        return value + 1;
    }

    internal static void Run(int iterations, IAllocationProbe meter, Action<string> report)
    {
        if (iterations <= 0) throw new ArgumentOutOfRangeException(nameof(iterations));
        if (!meter.IsAvailable) throw new InvalidOperationException("Missing allocation meter.");
        EjoyFramework.Core.Generated.FrameworkModuleRegistrations.RegisterAll();
        var timers = Framework.GetModule<ITimerManager>();
        var clock = (FrameworkModule)timers;
        if (timers.ActiveTimerCount != 0) throw new InvalidOperationException("Expected idle timer manager.");
        var group = new[] { GameOperation.Completed, GameOperation.Completed };

        long Loop(int count)
        {
            long total = 0;
            for (int i = 0; i < count; i++)
            {
                var source = SingleUseSource<int>.Rent();
                var result = Wait(timers, source.Operation);
                if (!source.TrySetResult(i)) throw new InvalidOperationException("Rejected first completion.");
                clock.Update(0, 0);
                clock.Update(0, 0);
                if (result.IsCompleted) throw new InvalidOperationException("Early frame completion.");
                clock.Update(0, 0);
                total += result.GetAwaiter().GetResult();
                if (source.TrySetCanceled()) throw new InvalidOperationException("Accepted stale producer.");
                GameOperation.WhenAll(group).GetAwaiter().GetResult();
            }
            return total;
        }

        Loop(256);
        meter.Begin();
        var control = new byte[512];
        long positive = meter.End();
        GC.KeepAlive(control);
        if (positive <= 0) throw new InvalidOperationException("Meter missed control allocation.");
        long start = Stopwatch.GetTimestamp();
        meter.Begin();
        long sum = Loop(iterations);
        long allocated = meter.End();
        double us = (Stopwatch.GetTimestamp() - start) * 1e6 / Stopwatch.Frequency / iterations;
        report($"iterations={iterations} positive={positive} {meter.Unit}={allocated} meanUs={us:F3} active={timers.ActiveTimerCount}");
        if (sum != iterations * (iterations + 1L) / 2 || allocated != 0 || timers.ActiveTimerCount != 0)
            throw new InvalidOperationException("Operation probe failed.");
    }
}

#if NET8_0_OR_GREATER
internal sealed class ThreadAllocationProbe : IAllocationProbe
{
    private long m_Start;
    public bool IsAvailable => true;
    public string Unit => "bytes";
    public void Begin() => m_Start = GC.GetAllocatedBytesForCurrentThread();
    public long End() => GC.GetAllocatedBytesForCurrentThread() - m_Start;

    public static void Main(string[] args) =>
        GameOperationProbe.Run(args.Length == 0 ? 100000 : int.Parse(args[0]), new ThreadAllocationProbe(), Console.WriteLine);
}
#endif
