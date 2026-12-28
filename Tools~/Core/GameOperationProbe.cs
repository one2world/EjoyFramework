using System;
using System.Diagnostics;
using System.Threading;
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
                SingleUseOperation.WhenAll(SingleUseOperation.Completed, SingleUseOperation.Completed).GetAwaiter().GetResult();
                GameOperation.WhenAll(group).GetAwaiter().GetResult();
            }
            return total;
        }

        Loop(256);
        var before = ReferencePool.GetAllReferencePoolInfos();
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
        foreach (var pool in ReferencePool.GetAllReferencePoolInfos())
        {
            int index = Array.FindIndex(before, previous => previous.Type == pool.Type);
            if (index < 0 || before[index].UsingReferenceCount != pool.UsingReferenceCount ||
                before[index].AddReferenceCount != pool.AddReferenceCount)
                throw new InvalidOperationException($"Pool grew or retained a rental: {pool.Type}");
        }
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

    public static void Main(string[] args)
    {
        GameOperationProbe.Run(args.Length == 0 ? 100000 : int.Parse(args[0]), new ThreadAllocationProbe(), Console.WriteLine);
        if (args.Length > 1) Race(int.Parse(args[1]));
        MeasureSuspension();
        Burst(50000);
    }

    private static async SingleUseOperation<int> Increment(SingleUseOperation<int> input) => await input + 1;

    private static void MeasureSuspension()
    {
        const int iterations = 1024;
        var samples = new double[31];
        long sum = 0;
        for (int batch = -2; batch < samples.Length; batch++)
        {
            long start = Stopwatch.GetTimestamp();
            for (int i = 0; i < iterations; i++)
            {
                var source = SingleUseSource<int>.Rent();
                var pending = Increment(source.Operation);
                source.TrySetResult(i);
                sum += pending.GetAwaiter().GetResult();
            }
            if (batch >= 0)
                samples[batch] = (Stopwatch.GetTimestamp() - start) * 1e9 / Stopwatch.Frequency / iterations;
        }
        if (sum != (samples.Length + 2L) * iterations * (iterations + 1) / 2)
            throw new InvalidOperationException("Suspension checksum mismatch.");
        Array.Sort(samples);
        Console.WriteLine($"single medianNs={samples[15]:F1} p95Ns={samples[29]:F1}");
    }

    private static void Burst(int count)
    {
        var inputs = new SingleUseSource<int>[count];
        var outputs = new SingleUseOperation<int>[count];
        for (int i = 0; i < count; i++)
        {
            inputs[i] = SingleUseSource<int>.Rent();
            outputs[i] = Increment(inputs[i].Operation);
        }
        for (int i = 0; i < count; i++)
        {
            if (!inputs[i].TrySetResult(i) || outputs[i].GetAwaiter().GetResult() != i + 1)
                throw new InvalidOperationException("Burst completion failed.");
        }
        foreach (var pool in ReferencePool.GetAllReferencePoolInfos())
        {
            if (pool.Type.Namespace != typeof(GameOperation).Namespace) continue;
            Console.WriteLine($"burst={count} type={pool.Type.Name} active={pool.UsingReferenceCount} idle={pool.UnusedReferenceCount}");
            if (pool.UsingReferenceCount != 0 || pool.UnusedReferenceCount > ReferencePool.OperationCapacity)
                throw new InvalidOperationException("Async rental retained after burst.");
        }
    }

    private static void Race(int count)
    {
        if (count <= 0) throw new ArgumentOutOfRangeException(nameof(count));
        using var start = new AutoResetEvent(false);
        using var finish = new AutoResetEvent(false);
        SingleUseSource<int> source = default;
        bool completed = false;
        var worker = new Thread(() =>
        {
            for (int i = 0; i < count; i++)
            {
                start.WaitOne();
                var producer = source;
                completed = producer.TrySetResult(i);
                if (producer.TrySetResult(-1)) throw new InvalidOperationException("Duplicate completion.");
                finish.Set();
            }
        }) { IsBackground = true };
        worker.Start();
        int canceled = 0;
        for (int i = 0; i < count; i++)
        {
            source = SingleUseSource<int>.Rent();
            start.Set();
            var result = Increment(source.Operation);
            bool won = (i & 1) != 0 && source.TrySetCanceled();
            if (!finish.WaitOne(5000) || completed == won)
                throw new InvalidOperationException("Expected exactly one winner.");
            if (!SpinWait.SpinUntil(() => result.IsCompleted, 5000)) throw new TimeoutException();
            try
            {
                if (result.GetAwaiter().GetResult() != i + 1 || won)
                    throw new InvalidOperationException("Unexpected result.");
            }
            catch (OperationCanceledException) when (won) { canceled++; }
            if (source.TrySetCanceled()) throw new InvalidOperationException("Stale producer.");
        }
        worker.Join();
        Console.WriteLine($"success={count - canceled} canceled={canceled} total={count}");
    }
}
#endif
