using System;
using EjoyFramework.Core;
using EjoyFramework.Core.Ecs;

namespace EjoyFramework.GamePlay.Netcode.Prediction
{
    /// <summary>One fixed ECS slot. Spawn identity comes from the owner's stable command/event sequence.
    /// Initialize all payload components on spawn. Skip inactive slots in every simulation query.</summary>
    public struct PredictedLifetime : IPredicted<PredictedLifetime>
    {
        public ulong SpawnId { get; private set; }
        public uint Generation { get; private set; }
        public bool Active { get; private set; }

        public PredictedLifetime(ulong spawnId, uint generation, bool active)
        {
            if (spawnId == 0 || generation == 0) throw new ArgumentOutOfRangeException();
            SpawnId = spawnId;
            Generation = generation;
            Active = active;
        }

        public void Spawn(ulong spawnId)
        {
            if (Active || spawnId == SpawnId) throw new InvalidOperationException("Slot occupied or spawn identity reused.");
            this = new PredictedLifetime(spawnId, checked(Generation + 1), true);
        }

        public bool Despawn(ulong spawnId)
        {
            if (!Active || SpawnId != spawnId) return false;
            Active = false;
            return true;
        }

        public PredictionEventScope EventScope(ulong epoch) => new PredictionEventScope(epoch, SpawnId, Generation);
        public bool VerifyPrediction(in PredictedLifetime predicted) =>
            SpawnId == predicted.SpawnId && Generation == predicted.Generation && Active == predicted.Active;
    }

    /// <summary>Authority-authored AOI lease for a preallocated slot. A zero owner leaves the
    /// entity visible but remote. Never use simulation ownership to authorize network traffic.</summary>
    public readonly struct PredictionOwnership : IPredicted<PredictionOwnership>
    {
        public readonly ulong OwnerId;
        public readonly uint Revision;
        public readonly bool Visible;

        public PredictionOwnership(uint revision, bool visible, ulong ownerId)
        {
            if (revision == 0 || (!visible && ownerId != 0)) throw new ArgumentException("Invalid ownership revision or visibility.");
            Revision = revision;
            Visible = visible;
            OwnerId = ownerId;
        }

        public bool CanPredict(ulong localId) => Visible && localId != 0 && localId == OwnerId;

        public bool VerifyPrediction(in PredictionOwnership predicted) =>
            OwnerId == predicted.OwnerId && Revision == predicted.Revision && Visible == predicted.Visible;
    }

    /// <summary>Replayable simulation RNG. Persist State, including the draw position, in authority snapshots.</summary>
    public struct PredictionRandom : IPredicted<PredictionRandom>
    {
        public uint State;
        public uint NextUInt()
        {
            unchecked
            {
                uint x = State += 0x9e3779b9u;
                x = (x ^ (x >> 16)) * 0x85ebca6bu;
                x = (x ^ (x >> 13)) * 0xc2b2ae35u;
                return x ^ (x >> 16);
            }
        }
        public bool VerifyPrediction(in PredictionRandom predicted) => State == predicted.State;
    }

    /// <summary>Contiguous immutable-by-copy samples. One per external dependency or packed set.
    /// Read with simulation time.Tick, never render time. Owner thread only.</summary>
    public sealed class ReplayHistory<T> : IReplayDependency where T : unmanaged
    {
        private readonly RingBuffer<T> samples;
        private ulong epoch;

        public ReplayHistory(int capacity)
        {
            if (capacity < 1 || capacity > 4096) throw new ArgumentOutOfRangeException(nameof(capacity));
            samples = new RingBuffer<T>(capacity, RingBufferOverflow.Overwrite);
        }

        public void Reset(ulong sessionEpoch, uint firstTick)
        {
            if (sessionEpoch == 0 || firstTick == 0) throw new ArgumentOutOfRangeException();
            epoch = sessionEpoch;
            samples.Clear(unchecked((int)firstTick));
        }

        public void Record(ulong sessionEpoch, uint tick, in T sample)
        {
            if (epoch == 0 || sessionEpoch != epoch || tick == 0 || unchecked((int)tick) != samples.NextSequence)
                throw new InvalidOperationException("Expected next sample in the current epoch.");
            samples.Push(sample);
        }

        public bool Contains(ulong sessionEpoch, uint tick) =>
            sessionEpoch == epoch && samples.ContainsSequence(unchecked((int)tick));

        public T Read(ulong sessionEpoch, uint tick)
        {
            if (!Contains(sessionEpoch, tick)) throw new InvalidOperationException("Missing exact replay sample.");
            return samples.AtSequence(unchecked((int)tick));
        }
    }
}
