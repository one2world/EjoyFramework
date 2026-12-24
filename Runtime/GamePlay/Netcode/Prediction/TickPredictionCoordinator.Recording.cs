using System;
using EjoyFramework.Core.Ecs;

namespace EjoyFramework.GamePlay.Netcode.Prediction
{
    public sealed partial class TickPredictionCoordinator<TCommand, TState>
    {
        /// <summary>Bounded diagnostic recording of a contiguous forward run. Capture after each
        /// Predict, before acknowledging its command. Restore the same full baseline and external
        /// dependencies before replay. Never dispatch real effects from the diagnostic world.</summary>
        public sealed class Recording
        {
            private readonly TickPredictionCoordinator<TCommand, TState> host;
            private readonly TCommand[] commands;
            private readonly TState[] expected;
            private readonly IComparison[] components;
            private readonly uint baseline;
            private readonly ulong epoch;
            public int Count { get; private set; }
            public uint FirstMismatchTick { get; private set; }
            public Type Component { get; private set; }
            public Entity Target { get; private set; }

            internal interface IComparison
            {
                void Save(int index);
                bool Matches(int index);
            }

            internal sealed class Comparison<T> : IComparison where T : unmanaged, IPredicted<T>
            {
                private readonly Track<T> track;
                private readonly T[] values;
                public Comparison(Track<T> track, int capacity)
                {
                    this.track = track;
                    values = new T[capacity];
                }
                public void Save(int index) => values[index] = track.Host.world.Get<T>(track.Target);
                public bool Matches(int index)
                {
                    var value = values[index];
                    return value.VerifyPrediction(in track.Host.world.Get<T>(track.Target));
                }
            }

            public Recording(TickPredictionCoordinator<TCommand, TState> session, int capacity)
            {
                host = session ?? throw new ArgumentNullException(nameof(session));
                host.Idle();
                if (!host.started || capacity < 1) throw new ArgumentException("Start from an admitted baseline and a positive capacity.");
                epoch = host.Epoch;
                baseline = host.Tick;
                commands = new TCommand[capacity];
                expected = new TState[capacity];
                components = new IComparison[host.ComponentCount - 1];
                for (int i = 0; i < components.Length; i++) components[i] = host.tracks[i].CreateComparison(capacity);
            }

            public void Capture()
            {
                host.Idle();
                if (Count == commands.Length || host.Epoch != epoch || host.Tick != baseline + Count + 1 ||
                    !host.TryGetCommand(host.Tick, out commands[Count]))
                    throw new InvalidOperationException("Recording requires a contiguous forward timeline with retained input.");
                expected[Count] = host.Current;
                foreach (var component in components) component.Save(Count);
                Count++;
            }

            /// <summary>Advances the supplied session using normal fixed ticks. Stops at first divergence.</summary>
            public bool Replay()
            {
                host.Idle();
                if (host.Tick != baseline || host.Epoch != epoch || host.hasForwardEffects)
                    throw new InvalidOperationException("Restore the recording baseline in an effects-free session.");
                FirstMismatchTick = 0;
                Component = null;
                Target = default;
                for (int i = 0; i < Count; i++)
                {
                    host.Predict(commands[i]);
                    var state = expected[i];
                    if (!state.VerifyPrediction(host.Current)) return Diverged(host.entity, typeof(TState));
                    for (int j = 0; j < components.Length; j++)
                        if (!components[j].Matches(i))
                            return Diverged(host.tracks[j].Target, host.tracks[j].ComponentType);
                }
                return true;
            }

            private bool Diverged(Entity target, Type component)
            {
                FirstMismatchTick = host.Tick;
                Component = component;
                Target = target;
                return false;
            }
        }
    }
}
