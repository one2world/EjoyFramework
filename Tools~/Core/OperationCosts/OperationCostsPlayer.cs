using System.Diagnostics;
using System.Collections.Generic;
#if EJOY_OPERATION_CANDIDATE
using Op = EjoyFramework.Core.Scheduling.GameOperation<object>;
using Ops = EjoyFramework.Core.Scheduling.GameOperation;
using Source = EjoyFramework.Core.Scheduling.OperationSource<object>;
#else
using Op = System.Threading.Tasks.Task<object>;
using Ops = System.Threading.Tasks.Task;
using Source = System.Threading.Tasks.TaskCompletionSource<object>;
#endif
using System;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Resource;
#if UNITY_2023_1_OR_NEWER
using EjoyFramework.Core.Unity;
#endif
internal static class OperationCosts
{

    private sealed class Context : SynchronizationContext { }
#if EJOY_OPERATION_CANDIDATE

    private static Op Read(Source source) => source.Operation;

    private static Ops Completed => Ops.Completed;
#else

    private static Op Read(Source source) => source.Task;

    private static Ops Completed => Ops.CompletedTask;
#endif

    private sealed class ManualLoader : IResourceLoader
    {
        public bool IsInitialized
        {
            get;
            private set;
        } = true;
        public bool RequiresManifest => false;
        public int LoadedBundleCount => 0;
        public int LoadedAssetCount => 0;
        public int LoadingTaskCount => 0;
        private LoadAssetCallbacks m_PendingCallbacks;
        private string m_PendingName;
        private object m_PendingUserData;
        public void Initialize(string ro, string rw, string v, AssetManifest m, Action onComplete, Action<string> onFailure)
        {
            onComplete?.Invoke();
        }
        public bool HasAsset(string n) => true;
        public void LoadAssetAsync(string assetName, Type assetType, int priority, LoadAssetCallbacks callbacks, object userData)
        {
            m_PendingCallbacks = callbacks;
            m_PendingName = assetName;
            m_PendingUserData = userData;
        }
        public void LoadSceneAsync(string n, int p, Action<float> oP, Action<string> oS, Action<string, string> oF, object ud) { }
        public void UnloadSceneAsync(string n, Action<string> oS, Action<string, string> oF, object ud) { }
        public void UnloadAsset(object asset) { }
        public void UnloadUnusedAssets(bool gc) { }
        public void Shutdown() { }
        public void FlushSuccess(object asset)
        {
            m_PendingCallbacks.LoadAssetSuccessCallback?.Invoke(m_PendingName, asset, 0.1f, m_PendingUserData);
            m_PendingCallbacks = null;
        }
    }

    private static (IResourceManager, ManualLoader) NewManager()
    {
        var t = typeof(IResourceManager).Assembly.GetType("EjoyFramework.Core.Resource.ResourceManager");
        var resources = (IResourceManager)Activator.CreateInstance(t, true);
        var loader = new ManualLoader();
        resources.SetMode(ResourceMode.EditorSimulation);
        resources.SetLoader(loader);
        resources.InitializeAsync(null, null, null);
        return (resources, loader);
    }
    private static readonly object s_Asset = new object();
    private static object s_Result;

    private static async Op Chain(Op input) => await input;
#if !UNITY_2023_1_OR_NEWER
    private static readonly AsyncLocal<object> s_Ambient = new AsyncLocal<object>();

    private static async Op ReadAmbient(Op input)
    {
        await input.ConfigureAwait(false);
        return s_Ambient.Value;
    }

#if EJOY_OPERATION_CANDIDATE
    private static async SingleUseOperation<object> ReadSingleAmbient(SingleUseOperation<object> input)
    {
        await input;
        return s_Ambient.Value;
    }
#endif
#endif
#if EJOY_OPERATION_CANDIDATE

    private static async SingleUseOperation<object> Single(SingleUseOperation<object> input) => await input;
#endif

    private static void Print(string msg)
    {
#if UNITY_2023_1_OR_NEWER
        UnityEngine.Debug.Log(msg);
#else
        Console.WriteLine(msg);
#endif
    }

    private static void Time(string key, Action loop)
    {
        const int N = 1024;
        var times = new double[31];
        for (int i = 0; i < N; i++) loop();
#if UNITY_2023_1_OR_NEWER
        var m = new UnityAllocationProbe();
        m.Begin();
#else
        long start = GC.GetAllocatedBytesForCurrentThread();
#endif
        for (int i = 0; i < 512; i++) loop();
#if UNITY_2023_1_OR_NEWER
        double alloc = m.End() / 512d;
#else
        double alloc = (GC.GetAllocatedBytesForCurrentThread() - start) / 512d;
#endif
        GC.Collect();
        int gc;
#if UNITY_2023_1_OR_NEWER
        var original = UnityEngine.Scripting.GarbageCollector.GCMode;
        if (s_DisableGc) UnityEngine.Scripting.GarbageCollector.GCMode = UnityEngine.Scripting.GarbageCollector.Mode.Disabled;
        try
        {
#endif
            int c = GC.CollectionCount(0);
            for (int k = 0; k < times.Length; k++)
            {
                long t = Stopwatch.GetTimestamp();
                for (int i = 0; i < N; i++) loop();
                times[k] = (Stopwatch.GetTimestamp() - t) * 1e9 / Stopwatch.Frequency / N;
            }
            gc = GC.CollectionCount(0) - c;
#if UNITY_2023_1_OR_NEWER
        }
        finally
        {
            if (s_DisableGc) UnityEngine.Scripting.GarbageCollector.GCMode = original;
        }
#endif
        Array.Sort(times);
        Print($"COST {s_DisableGc} {key} med={times[15]:F1} p95={times[29]:F1} alloc={alloc} gc={gc}");
        if (key == "ctrl" && alloc <= 0) throw new InvalidOperationException("Missing allocation control.");
        Validate(key);
    }

    internal static void Validate(string key)
    {
        if (s_Result != s_Asset && key != "ctrl") throw new InvalidOperationException(key);
    }
    private static bool s_DisableGc = false;

#if NET8_0_OR_GREATER
    public static void Main(string[] args)
    {
        if (args.Length == 2 && args[0] == "--compare")
        {
            OperationComparison.Run(args[1]);
            return;
        }
#else
    public static void Main()
    {
#endif
        Run();
#if UNITY_2023_1_OR_NEWER
        s_DisableGc = true;
        Run();
#endif
        Print("COST end");
    }

    private static void Run()
    {
        foreach (var item in Cases()) Time(item.Name, item.Loop);
    }

    internal static IEnumerable<(string Name, Action Loop)> Cases()
    {
        if (SynchronizationContext.Current == null) SynchronizationContext.SetSynchronizationContext(new Context());
#if NET8_0_OR_GREATER
        var scheduler = SynchronizationContext.Current;
#endif
        var (resources, loader) = NewManager();
        using var cts = new CancellationTokenSource();

        yield return ("ctrl", () => s_Result = new byte[64]);

        yield return ("baseline", () => s_Result = s_Asset);
        Op done = Ops.FromResult(s_Asset);

        yield return ("sync", () => s_Result = Chain(done).GetAwaiter().GetResult());

        Action suspend = () =>
        {
            var s = new Source();
            var t = Chain(Read(s));
            s.SetResult(s_Asset);
            s_Result = t.GetAwaiter().GetResult();
        };
        yield return ("suspend", suspend);
#if NET8_0_OR_GREATER
        SynchronizationContext.SetSynchronizationContext(null);
        try { yield return ("worker", suspend); }
        finally { SynchronizationContext.SetSynchronizationContext(scheduler); }
#endif

        yield return ("fan4", () =>
        {
            var s = new Source();
            var a = Chain(Read(s));
            var b = Chain(Read(s));
            var c = Chain(Read(s));
            var d = Chain(Read(s));
            s.SetResult(s_Asset);
            s_Result = a.GetAwaiter().GetResult();
            s_Result = b.GetAwaiter().GetResult();
            s_Result = c.GetAwaiter().GetResult();
            s_Result = d.GetAwaiter().GetResult();
        });
        var group = new[] { Completed, Completed };

        yield return ("pair", () => Ops.WhenAll(group).GetAwaiter().GetResult());

        yield return ("handle", () =>
        {
            using var s = resources.CreateScope("a");
            var h = s.LoadAsset("a", typeof(object));
            loader.FlushSuccess(s_Asset);
            s_Result = h.Asset;
        });

        yield return ("load", () =>
        {
            using var s = resources.CreateScope("a");
            var t = s.LoadAssetAsync<object>("a");
            loader.FlushSuccess(s_Asset);
            s_Result = t.GetAwaiter().GetResult();
        });

        yield return ("loadToken", () =>
        {
            using var s = resources.CreateScope("a");
            var t = s.LoadAssetAsync<object>("a", cts.Token);
            loader.FlushSuccess(s_Asset);
            s_Result = t.GetAwaiter().GetResult();
        });

        yield return ("loadChain", () =>
        {
            using var s = resources.CreateScope("a");
            var t = Chain(s.LoadAssetAsync<object>("a"));
            loader.FlushSuccess(s_Asset);
            s_Result = t.GetAwaiter().GetResult();
        });
#if EJOY_OPERATION_CANDIDATE

        yield return ("single", () =>
        {
            var s = SingleUseSource<object>.Rent();
            var t = Single(s.Operation);
            s.TrySetResult(s_Asset);
            s_Result = t.GetAwaiter().GetResult();
        });

        yield return ("once", () =>
        {
            using var s = resources.CreateScope("a");
            var t = s.LoadAssetOnceAsync<object>("a");
            loader.FlushSuccess(s_Asset);
            s_Result = t.GetAwaiter().GetResult();
        });

        yield return ("onceChain", () =>
        {
            using var s = resources.CreateScope("a");
            var t = Single(s.LoadAssetOnceAsync<object>("a"));
            loader.FlushSuccess(s_Asset);
            s_Result = t.GetAwaiter().GetResult();
        });

        yield return ("onceToken", () =>
        {
            using var s = resources.CreateScope("a");
            var t = s.LoadAssetOnceAsync<object>("a", cts.Token);
            loader.FlushSuccess(s_Asset);
            s_Result = t.GetAwaiter().GetResult();
        });
#endif
#if !UNITY_2023_1_OR_NEWER
        // Set the ambient value outside the measured loop. The cost of changing
        // AsyncLocal is independent of the cost of preserving it across awaits.
        var previous = s_Ambient.Value;
        s_Ambient.Value = s_Asset;
        try
        {
            yield return ("ambient", () =>
            {
                var source = new Source();
                var pending = ReadAmbient(Read(source));
                source.SetResult(s_Asset);
                s_Result = pending.GetAwaiter().GetResult();
            });
#if EJOY_OPERATION_CANDIDATE
            yield return ("singleAmbient", () =>
            {
                var source = SingleUseSource<object>.Rent();
                var pending = ReadSingleAmbient(source.Operation);
                source.TrySetResult(s_Asset);
                s_Result = pending.GetAwaiter().GetResult();
            });
#endif
        }
        finally { s_Ambient.Value = previous; }
#endif
    }
}
#if UNITY_2023_1_OR_NEWER
public class OperationCostsPlayer : UnityEngine.MonoBehaviour
{
    void Start()
    {
        try
        {
            OperationCosts.Main();
            UnityEngine.Application.Quit(0);
        }
        catch (Exception e)
        {
            UnityEngine.Debug.LogException(e);
            UnityEngine.Application.Quit(2);
        }
    }
}
#endif
