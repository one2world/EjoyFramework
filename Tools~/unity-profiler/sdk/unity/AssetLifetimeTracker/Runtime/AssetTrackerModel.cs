using System;

namespace UnityProfiler.AssetLifetime
{
    public readonly struct OwnerId : IEquatable<OwnerId>
    {
        public readonly ulong Value;
        public OwnerId(ulong v) => Value = v;
        public bool Equals(OwnerId other) => Value == other.Value;
        public override bool Equals(object obj) => obj is OwnerId o && Equals(o);
        public override int GetHashCode() => Value.GetHashCode();
        public override string ToString() => Value.ToString();
    }

    public readonly struct RequestId : IEquatable<RequestId>
    {
        public readonly ulong Value;
        public RequestId(ulong v) => Value = v;
        public bool Equals(RequestId other) => Value == other.Value;
        public override bool Equals(object obj) => obj is RequestId o && Equals(o);
        public override int GetHashCode() => Value.GetHashCode();
        public override string ToString() => Value.ToString();
    }

    public readonly struct OpId : IEquatable<OpId>
    {
        public readonly ulong Value;
        public OpId(ulong v) => Value = v;
        public bool Equals(OpId other) => Value == other.Value;
        public override bool Equals(object obj) => obj is OpId o && Equals(o);
        public override int GetHashCode() => Value.GetHashCode();
        public override string ToString() => Value.ToString();
    }

    public readonly struct EdgeId : IEquatable<EdgeId>
    {
        public readonly ulong Value;
        public EdgeId(ulong v) => Value = v;
        public bool Equals(EdgeId other) => Value == other.Value;
        public override bool Equals(object obj) => obj is EdgeId o && Equals(o);
        public override int GetHashCode() => Value.GetHashCode();
        public override string ToString() => Value.ToString();
    }

    public readonly struct RuntimeId : IEquatable<RuntimeId>
    {
        public readonly ulong Value;
        public RuntimeId(ulong v) => Value = v;
        public bool Equals(RuntimeId other) => Value == other.Value;
        public override bool Equals(object obj) => obj is RuntimeId o && Equals(o);
        public override int GetHashCode() => Value.GetHashCode();
        public override string ToString() => Value.ToString();
    }

    public readonly struct ContentId : IEquatable<ContentId>
    {
        public readonly ulong Value;
        public ContentId(ulong v) => Value = v;
        public bool Equals(ContentId other) => Value == other.Value;
        public override bool Equals(object obj) => obj is ContentId o && Equals(o);
        public override int GetHashCode() => Value.GetHashCode();
        public override string ToString() => Value.ToString();
    }

    public readonly struct BundleId : IEquatable<BundleId>
    {
        public readonly ulong Value;
        public BundleId(ulong v) => Value = v;
        public bool Equals(BundleId other) => Value == other.Value;
        public override bool Equals(object obj) => obj is BundleId o && Equals(o);
        public override int GetHashCode() => Value.GetHashCode();
        public override string ToString() => Value.ToString();
    }

    public readonly struct AllocationId : IEquatable<AllocationId>
    {
        public readonly ulong Value;
        public AllocationId(ulong v) => Value = v;
        public bool Equals(AllocationId other) => Value == other.Value;
        public override bool Equals(object obj) => obj is AllocationId o && Equals(o);
        public override int GetHashCode() => Value.GetHashCode();
        public override string ToString() => Value.ToString();
    }

    public readonly struct SiteId : IEquatable<SiteId>
    {
        public readonly ulong Value;
        public SiteId(ulong v) => Value = v;
        public bool Equals(SiteId other) => Value == other.Value;
        public override bool Equals(object obj) => obj is SiteId o && Equals(o);
        public override int GetHashCode() => Value.GetHashCode();
        public override string ToString() => Value.ToString();
    }

    /// <summary>
    /// Prerequisite compliance status declared/verified by the integrating project's ResourceManager.
    /// Synchronous cold-loading is an integration prerequisite; this SDK never alters loading behavior.
    /// </summary>
    public enum SyncPrerequisiteStatus
    {
        VerifiedSync,
        BoundaryAsync,
        PartialCoverage,
        AsyncBypassDetected,
        Unknown,
    }

    public enum AgentTraceState
    {
        Disabled,
        Idle,
        Starting,
        Recording,
        Stopping,
        Flushing,
        Faulted,
    }

    public enum RequestIntent { Preload, Demand, Cache, Internal, Unknown }
    public enum RequestRoute { ReadyHit, Cold, Reentrant, Unsupported }
    public enum RequestOutcome { Pending, Delivered, Failed, Cancelled }
    public enum EdgeSemantic { Lease, Retention, Reference, CatalogDependency, MemoryBinding }
    public enum GraphNodeKind { Owner, Asset, Bundle, Allocation, UnknownRoot }
    public enum Provenance { Explicit, NativeObserved, SnapshotObserved, CatalogOnly, Inferred, PreExisting, Unknown }
    public enum MemoryDomain { CpuNative, Managed, GpuEstimate, BundleData, Staging }
}
