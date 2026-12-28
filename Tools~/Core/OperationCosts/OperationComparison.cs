#if NET8_0_OR_GREATER
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Reflection;
using System.Runtime.Loader;
using System.Threading;

// Both revisions run on the same thread. Reflection binds the workload once,
// outside measurement. Only BCL delegates cross the assembly boundary.
internal static class OperationComparison
{
    private const int Samples = 41;
    private const int Iterations = 2048;

    internal static void Run(string path)
    {
        var context = new AssemblyLoadContext("baseline");
        var assembly = context.LoadFromAssemblyPath(Path.GetFullPath(path));
        var type = assembly.GetType(nameof(OperationCosts), throwOnError: true);
        const BindingFlags flags = BindingFlags.NonPublic | BindingFlags.Static;
        var cases = type.GetMethod(nameof(OperationCosts.Cases), flags)
            .CreateDelegate<Func<IEnumerable<(string Name, Action Loop)>>>();
        var validate = type.GetMethod(nameof(OperationCosts.Validate), flags).CreateDelegate<Action<string>>();

        using var candidate = OperationCosts.Cases().GetEnumerator();
        foreach (var baseline in cases())
        {
            while (candidate.MoveNext() && candidate.Current.Name != baseline.Name) { }
            if (candidate.Current.Name != baseline.Name)
                throw new InvalidOperationException("Candidate is missing " + baseline.Name);

            var key = baseline.Name;
            if (key == "worker" && SynchronizationContext.Current != null)
                throw new InvalidOperationException("Worker case requires a bare thread.");
            if (key == "suspend" && SynchronizationContext.Current == null)
                throw new InvalidOperationException("Missing synchronization context.");

            Compare(key, baseline.Loop, candidate.Current.Loop);
            validate(key);
            OperationCosts.Validate(key);
        }
        Console.WriteLine("PAIR end");
    }

    private static void Compare(string key, Action baseline, Action candidate)
    {
        var before = new double[Samples];
        var after = new double[Samples];
        var ratios = new double[Samples];
        for (int i = 0; i < 4; i++)
        {
            Batch(baseline);
            Batch(candidate);
        }
        GC.Collect();
        for (int i = 0; i < Samples; i++)
        {
            // Reverse order every pair to balance frequency drift and scheduling.
            if ((i & 1) == 0)
            {
                before[i] = Batch(baseline);
                after[i] = Batch(candidate);
            }
            else
            {
                after[i] = Batch(candidate);
                before[i] = Batch(baseline);
            }
            ratios[i] = after[i] / before[i];
        }
        Array.Sort(before);
        Array.Sort(after);
        Array.Sort(ratios);
        const int median = Samples / 2;
        const int p95 = Samples * 95 / 100;
        Console.WriteLine(FormattableString.Invariant(
            $"PAIR {key} base={before[median]:F2} candidate={after[median]:F2} ratio={ratios[median]:F4} p95Base={before[p95]:F2} p95Candidate={after[p95]:F2}"));
    }

    private static double Batch(Action loop)
    {
        long start = Stopwatch.GetTimestamp();
        for (int i = 0; i < Iterations; i++) loop();
        return (Stopwatch.GetTimestamp() - start) * 1e9 / Stopwatch.Frequency / Iterations;
    }
}
#endif
