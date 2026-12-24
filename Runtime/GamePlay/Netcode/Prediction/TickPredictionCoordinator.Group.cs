using System;
using System.Collections.Generic;
using EjoyFramework.Core;
using EjoyFramework.Core.Ecs;

namespace EjoyFramework.GamePlay.Netcode.Prediction
{
    /// <summary>Group systems must touch only registered state. FixedWorld also checks entity coverage.</summary>
    public enum PredictionScopeMode { SingleEntity, Group, FixedWorld }

    /// <summary>Read-only external simulation samples, e.g. moving colliders. Never substitute current data.</summary>
    public interface IReplayDependency
    {
        bool Contains(ulong epoch, uint tick);
    }

    public sealed partial class TickPredictionCoordinator<TCommand, TState>
    {
        private readonly PredictionScopeMode mode;
        private readonly List<TrackBase> tracks;
        private readonly List<IReplayDependency> dependencies;
        private readonly HashSet<Entity> members;
        private readonly long historyLimit;
        /// <summary>Allocated input and prediction sample payload bytes, excluding object headers, bindings and external dependencies.</summary>
        public long HistoryBytes { get; private set; }

        private static class ValueSize<T> where T : unmanaged
        {
            internal static readonly int Bytes = System.Runtime.InteropServices.MemoryMarshal.AsBytes(new T[1].AsSpan()).Length;
        }

        private ulong snapshotSequence;
        private bool pending, hasForwardEffects;

        public PredictionScopeMode Mode => mode;
        public int ComponentCount => 1 + (tracks?.Count ?? 0);

        /// <summary>Register once before admission. Keep the returned handle in the snapshot decoder.</summary>
        public Track<T> TrackComponent<T>(Entity target) where T : unmanaged, IPredicted<T> =>
            Register<T>(target, 0, null);

        /// <summary>Store exact change points only. Equality must include ALL simulation fields, without tolerances.</summary>
        public Track<T> TrackChanges<T>(Entity target, int changeCapacity) where T : unmanaged, IPredicted<T>, IEquatable<T>
        {
            if (changeCapacity < 1 || changeCapacity > inputs.Capacity) throw new ArgumentOutOfRangeException(nameof(changeCapacity));
            return Register<T>(target, changeCapacity, (a, b) => a.Equals(b));
        }

        private Track<T> Register<T>(Entity target, int changes, Func<T, T, bool> equal) where T : unmanaged, IPredicted<T>
        {
            Configure();
            if (tracks == null) throw new InvalidOperationException("Choose Group or FixedWorld at construction.");
            if (target == entity && (typeof(T) == typeof(TState) || typeof(T) == typeof(TCommand)))
                throw new ArgumentException("Root state and command are already managed.");
            foreach (var item in tracks)
                if (item.Target == target && item is Track<T>) throw new ArgumentException("Duplicate component.");
            if (!world.TryGetComponentLifetime<T>(target, out var lifetime))
                throw new ArgumentException("Attach the predicted component before registration.");
            long bytes = changes == 0 ? (long)inputs.Capacity * ValueSize<T>.Bytes
                : (long)changes * (ValueSize<T>.Bytes + sizeof(uint));
            if (bytes > historyLimit - HistoryBytes) throw new InvalidOperationException("Prediction history budget exceeded.");
            var track = new Track<T>(this, target, lifetime, changes, equal);
            HistoryBytes += bytes;
            tracks.Add(track);
            members.Add(target);
            pending = false;
            return track;
        }

        public void RequireHistory(IReplayDependency dependency)
        {
            Configure();
            if (dependencies == null) throw new InvalidOperationException("External history requires group mode.");
            dependencies.Add(dependency ?? throw new ArgumentNullException(nameof(dependency)));
        }

        /// <summary>One outstanding complete snapshot per coordinator. A newer Begin invalidates old writers.</summary>
        public Snapshot BeginSnapshot(ulong sessionEpoch, uint tick, uint acknowledgedTick, in TState root)
        {
            Idle(true);
            if (tracks == null) throw new InvalidOperationException("Use Reset and Reconcile for single entity prediction.");
            pending = true;
            return new Snapshot(this, checked(++snapshotSequence), sessionEpoch, tick, acknowledgedTick, root);
        }

        public readonly struct Snapshot
        {
            private readonly TickPredictionCoordinator<TCommand, TState> host;
            private readonly ulong sequence, session;
            private readonly uint tick, ack;
            private readonly TState root;

            internal Snapshot(TickPredictionCoordinator<TCommand, TState> host, ulong sequence,
                ulong session, uint tick, uint ack, in TState root)
            {
                this.host = host;
                this.sequence = sequence;
                this.session = session;
                this.tick = tick;
                this.ack = ack;
                this.root = root;
            }

            private void Validate()
            {
                if (host == null || !host.pending || host.snapshotSequence != sequence)
                    throw new InvalidOperationException("Expired snapshot writer.");
                host.Idle(true);
            }

            public void Set<T>(Track<T> track, in T value) where T : unmanaged, IPredicted<T>
            {
                Validate();
                if (track == null || track.Host != host || track.Sequence == sequence)
                    throw new ArgumentException("Foreign or duplicate track.");
                track.Staged = value;
                track.Sequence = sequence;
            }

            public bool TryReset(RecoveryRequest request)
            {
                if (!request.Accepts(host, session, tick) || !host.pending || host.snapshotSequence != sequence)
                    return false;
                Reset();
                return true;
            }

            public void Reset()
            {
                Validate();
                if (ack != tick || !host.Complete()) throw new InvalidOperationException("Reset requires a complete resolved baseline.");
                host.pending = false;
                host.ResetCore(session, tick, root);
            }

            public PredictionCorrectionResult Reconcile()
            {
                Validate();
                host.pending = false;
                return host.ReconcileCore(session, tick, ack, root);
            }
        }

        private bool Complete()
        {
            if (tracks != null)
                foreach (var track in tracks)
                    if (track.Sequence != snapshotSequence) return false;
            return true;
        }

        private bool HistoryAvailable(uint tick)
        {
            if (dependencies == null || dependencies.Count == 0) return true;
            bool wasBusy = busy;
            busy = true;
            try
            {
                foreach (var dependency in dependencies)
                    if (!dependency.Contains(epoch, tick)) return false;
                return true;
            }
            finally { busy = wasBusy; }
        }

        public abstract class TrackBase
        {
            internal readonly TickPredictionCoordinator<TCommand, TState> Host;
            internal readonly ulong Lifetime;
            internal ulong Sequence;
            public Entity Target { get; }
            internal TrackBase(TickPredictionCoordinator<TCommand, TState> host, Entity target, ulong lifetime)
            {
                Host = host;
                Target = target;
                Lifetime = lifetime;
            }

            public abstract Type ComponentType { get; }
            internal abstract Recording.IComparison CreateComparison(int capacity);
            internal abstract bool Valid();
            internal abstract bool Contains(uint tick);
            internal abstract bool Matches(uint tick);
            internal abstract void Restore(uint tick, bool reset);
            internal abstract void Record(uint tick);
        }

        public sealed class Track<T> : TrackBase where T : unmanaged, IPredicted<T>
        {
            // Dense timeline per registered pair. Sparse world indices never multiply the group budget.
            private readonly RingBuffer<T> samples;
            private readonly RingBuffer<uint> changes;
            private readonly Func<T, T, bool> equal;
            private uint latest;
            internal T Staged;
            internal Track(TickPredictionCoordinator<TCommand, TState> host, Entity target, ulong lifetime,
                int changeCapacity, Func<T, T, bool> equal) : base(host, target, lifetime)
            {
                this.equal = equal;
                if (changeCapacity > 0) changes = new RingBuffer<uint>(changeCapacity, RingBufferOverflow.Overwrite);
                samples = new RingBuffer<T>(changeCapacity > 0 ? changeCapacity : host.inputs.Capacity, RingBufferOverflow.Overwrite);
            }

            public bool TryGetPrediction(uint tick, out T value)
            {
                Host.Check();
                if (!Contains(tick)) { value = default; return false; }
                value = Read(tick);
                return true;
            }

            public override Type ComponentType => typeof(T);
            internal override Recording.IComparison CreateComparison(int capacity) => new Recording.Comparison<T>(this, capacity);
            internal override bool Valid() =>
                Host.world.TryGetComponentLifetime<T>(Target, out var lifetime) && lifetime == Lifetime;

            internal override bool Contains(uint tick) => changes == null
                ? samples.ContainsSequence(unchecked((int)tick))
                : !changes.IsEmpty && tick >= changes.PeekFront() && tick <= latest && latest - tick < Host.inputs.Capacity;

            private T Read(uint tick)
            {
                if (changes == null) return samples.AtSequence(unchecked((int)tick));
                int lo = 0, hi = changes.Count;
                while (lo + 1 < hi)
                {
                    int mid = (lo + hi) / 2;
                    if (changes[mid] <= tick) lo = mid;
                    else hi = mid;
                }
                return samples[lo];
            }

            internal override bool Matches(uint tick)
            {
                var copy = Staged;
                var predicted = Read(tick);
                return copy.VerifyPrediction(in predicted);
            }

            internal override void Restore(uint tick, bool reset)
            {
                Host.world.Get<T>(Target) = Staged;
                if (reset)
                {
                    samples.Clear(unchecked((int)tick));
                    changes?.Clear();
                }
                else if (changes == null) samples.DiscardFrom(unchecked((int)tick));
                else while (!changes.IsEmpty && changes.PeekBack() >= tick)
                {
                    changes.PopBack();
                    samples.PopBack();
                }
            }

            internal override void Record(uint tick)
            {
                ref var value = ref Host.world.Get<T>(Target);
                if (changes != null)
                {
                    latest = tick;
                    if (!samples.IsEmpty && equal(samples.PeekBack(), value)) return;
                    changes.Push(tick);
                }
                else if (samples.NextSequence != unchecked((int)tick))
                    throw new InvalidOperationException("Group timeline diverged.");
                samples.Push(value);
            }
        }
    }
}
