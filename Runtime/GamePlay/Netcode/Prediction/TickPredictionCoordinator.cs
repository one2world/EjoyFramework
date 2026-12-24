using System;
using System.Diagnostics;
using EjoyFramework.Core;
using EjoyFramework.Core.Ecs;

namespace EjoyFramework.GamePlay.Netcode.Prediction
{
    public enum InputSendStatus { Empty, Ready, HistoryGap }
    public enum PredictionCorrectionOutcome { Matched, Corrected, IgnoredOld, WrongEpoch, ResyncRequired }
    public enum PredictionResyncReason { None, AuthorityAhead, HistoryUnavailable, ReplayBudget, IncompleteSnapshot, DependencyUnavailable }
    public readonly struct PredictionCorrectionResult
    {
        public PredictionCorrectionOutcome Outcome { get; }
        public PredictionResyncReason Reason { get; }
        public int ReplayedTicks { get; }
        public PredictionCorrectionResult(PredictionCorrectionOutcome outcome, PredictionResyncReason reason = PredictionResyncReason.None, int replayedTicks = 0)
        { Outcome = outcome; Reason = reason; ReplayedTicks = replayedTicks; }
    }

    public readonly struct PredictionFramePlan
    {
        public readonly uint FirstTick, LastTick, SampleTick;
        public bool IsEmpty => FirstTick == 0;
        internal PredictionFramePlan(uint firstTick, uint lastTick, uint sampleTick)
        { FirstTick = firstTick; LastTick = lastTick; SampleTick = sampleTick; }
    }

    /// <summary>
    /// Fixed-tick prediction with one command owner and optional additional value-state tracks.
    /// Borrows World/entities/systems. Every mutable dependency must be tracked or supplied by
    /// exact tick history. Authority snapshots must be fully decoded and authenticated by caller.
    /// Forward-only effects never run during correction replay.
    /// </summary>
    public sealed partial class TickPredictionCoordinator<TCommand, TState> : IDisposable, IPredictionMetrics
        where TCommand : unmanaged where TState : unmanaged, IPredicted<TState>
    {
        private readonly int owner = Environment.CurrentManagedThreadId;
        private readonly World world;
        private readonly Entity entity;
        private readonly ulong stateLifetime, commandLifetime;
        private readonly TickClock clock;
        private readonly EcsLoop loop;
        private readonly RingBuffer<TCommand> inputs;
        private readonly PredictionHistoryStore<TState> predictions;
        private readonly AuthoritativeBaselineStore<TState> authority;
        private PredictionHistoryStore<TState>.Binding predictionBinding;
        private AuthoritativeBaselineStore<TState>.Binding authorityBinding;
        private readonly int replayBudget;
        private bool busy, disposed, started, faulted;
        private ulong epoch;
        private uint lastAuthorityTick, lastAcknowledgedTick;
        public ulong Epoch { get { Check(); return epoch; } }
        public uint Tick { get { Check(); return clock.Tick; } }
        public uint AcknowledgedTick { get { Check(); return lastAcknowledgedTick; } }
        public bool RequiresRecovery { get { Check(); return faulted; } }
        public TState Current { get { Check(); Scope(); return world.Get<TState>(entity); } }
        private double replayLimitMs, estimatedTickMs;
        public double LastReplayMs { get; private set; }
        public double EstimatedTickMs => estimatedTickMs;
        public long BudgetOverruns { get; private set; }
        public uint LastMismatchTick { get; private set; }
        public Type LastMismatchComponent { get; private set; }
        public Entity LastMismatchEntity { get; private set; }

        /// <summary>Soft admission budget. An admitted replay is never interrupted midway.</summary>
        public void SetReplayBudget(double milliseconds, double initialTickMs)
        {
            Idle();
            if (!(milliseconds > 0 && milliseconds < double.PositiveInfinity) ||
                !(initialTickMs > 0 && initialTickMs < double.PositiveInfinity)) throw new ArgumentOutOfRangeException();
            replayLimitMs = milliseconds;
            estimatedTickMs = initialTickMs;
        }

        public PredictionFramePlan PlanFrame(PredictionTiming timing, double localSeconds, int maxTicks)
        {
            if (timing == null || Math.Abs(timing.TickRate * clock.TickIntervalSeconds - 1) > 1e-9)
                throw new ArgumentException("Prediction tick rates must agree.");
            return PlanFrame(timing.TargetTick(localSeconds), maxTicks);
        }

        public long ForwardTicks { get; private set; }
        public long ReplayTicks { get; private set; }
        public long Corrections { get; private set; }
        public long Matches { get; private set; }
        public long ResyncRequests { get; private set; }

        public TickPredictionCoordinator(World world, Entity entity, int tickRate = 60, int historyCapacity = 128, int maxReplayTicks = 128)
            : this(world, entity, PredictionScopeMode.SingleEntity, tickRate, historyCapacity, maxReplayTicks) { }

        public TickPredictionCoordinator(World world, Entity entity, PredictionScopeMode mode,
            int tickRate = 60, int historyCapacity = 128, int maxReplayTicks = 128, long historyByteLimit = long.MaxValue)
        {
            if ((uint)mode > (uint)PredictionScopeMode.FixedWorld) throw new ArgumentOutOfRangeException(nameof(mode));
            this.mode = mode;
            if (mode != PredictionScopeMode.SingleEntity)
            {
                tracks = new System.Collections.Generic.List<TrackBase>();
                dependencies = new System.Collections.Generic.List<IReplayDependency>();
                members = new System.Collections.Generic.HashSet<Entity> { entity };
            }
            if (typeof(TCommand) == typeof(TState)) throw new ArgumentException("Command and state must be different component types.");
            this.world = world ?? throw new ArgumentNullException(nameof(world)); this.entity = entity;
            if (historyCapacity < 2 || historyCapacity > 4096) throw new ArgumentOutOfRangeException(nameof(historyCapacity));
            if (maxReplayTicks < 1 || maxReplayTicks > 4096) throw new ArgumentOutOfRangeException(nameof(maxReplayTicks));
            if (tickRate < 1 || tickRate > 1000) throw new ArgumentOutOfRangeException(nameof(tickRate));
            if (!world.TryGetComponentLifetime<TState>(entity, out stateLifetime) || !world.TryGetComponentLifetime<TCommand>(entity, out commandLifetime))
                throw new ArgumentException("Prediction requires existing state and command components.");
            historyLimit = historyByteLimit;
            HistoryBytes = PredictionHistoryStore<TState>.SampleBytes(entity.Index + 1, historyCapacity)
                + (long)historyCapacity * ValueSize<TCommand>.Bytes;
            if (HistoryBytes > historyLimit) throw new ArgumentOutOfRangeException(nameof(historyByteLimit));
            Scope(false); replayBudget = maxReplayTicks;
            clock = new TickClock(tickRate, 1, 1d / tickRate); loop = new EcsLoop(world, clock);
            inputs = new RingBuffer<TCommand>(historyCapacity, RingBufferOverflow.Overwrite);
            predictions = new PredictionHistoryStore<TState>(world, entity.Index + 1, historyCapacity);
            authority = new AuthoritativeBaselineStore<TState>(world, entity.Index + 1);
            loop.Add(EcsPhase.TickInput, new InputSystem(this), replayable: true);
            loop.TickCompletedSink = new Capture(this);
        }
        /// <summary>Configure before first Reset. Replay eligibility is an explicit purity contract.</summary>
        public void AddSimulation(ISystem system, int order = 0)
        { Configure(); loop.Add(EcsPhase.TickSimulation, system, order, replayable: true); }
        /// <summary>Notification/IO/FX consumers run once on forward ticks, never on replay.</summary>
        public void AddForwardOnly(ISystem system, int order = 0)
        { Configure(); loop.Add(EcsPhase.TickResolve, system, order, replayable: false); hasForwardEffects = true; }
        private void Configure() { Idle(); if (started) throw new InvalidOperationException("Prediction configuration is sealed."); }

        private ulong recoverySequence;

        /// <summary>Capture before issuing an asynchronous baseline request. New requests,
        /// accepted authority frames and explicit resets supersede outstanding requests.</summary>
        public RecoveryRequest BeginRecovery(ulong expectedEpoch)
        {
            Idle(allowFault: true);
            if (expectedEpoch == 0) throw new ArgumentOutOfRangeException(nameof(expectedEpoch));
            return new RecoveryRequest(this, checked(++recoverySequence), expectedEpoch);
        }

        public readonly struct RecoveryRequest
        {
            private readonly TickPredictionCoordinator<TCommand, TState> owner;
            private readonly ulong sequence, epoch;

            internal RecoveryRequest(TickPredictionCoordinator<TCommand, TState> owner, ulong sequence, ulong epoch)
            {
                this.owner = owner;
                this.sequence = sequence;
                this.epoch = epoch;
            }

            public bool IsCurrent => owner != null && !owner.disposed && sequence == owner.recoverySequence;

            internal bool Accepts(TickPredictionCoordinator<TCommand, TState> host, ulong session, uint tick)
                => IsCurrent && owner == host && epoch == session &&
                   (!host.started || host.epoch != session || tick >= host.lastAuthorityTick);
        }

        public bool TryReset(RecoveryRequest request, ulong sessionEpoch, uint tick, in TState state)
        {
            if (!request.Accepts(this, sessionEpoch, tick)) return false;
            Reset(sessionEpoch, tick, state);
            return true;
        }

        /// <summary>
        /// Explicit full-state resync/lifecycle admission, not an implicit fallback to a nearby tick.
        /// Clears inputs/history and clock fraction. Caller must restore any external native state not
        /// restored by its adapter. A new session must retain its original epoch on queued messages.
        /// Recreate this coordinator after component membership/ownership scope changes.
        /// </summary>
        public void Reset(ulong sessionEpoch, uint tick, in TState state)
        {
            if (tracks != null) throw new InvalidOperationException("Use BeginSnapshot for group prediction.");
            ResetCore(sessionEpoch, tick, state);
        }

        private void ResetCore(ulong sessionEpoch, uint tick, in TState state)
        {
            Idle(allowFault: true); Scope();
            if (sessionEpoch == 0) throw new ArgumentOutOfRangeException(nameof(sessionEpoch));
            if (tick == 0 || tick == uint.MaxValue) throw new ArgumentOutOfRangeException(nameof(tick));
            busy = true;
            try
            {
                if (tracks != null)
                    foreach (var track in tracks) track.Restore(tick, true);
                predictions.ResetTimeline(); authority.ResetTimeline();
                predictionBinding = predictions.Bind(entity); authorityBinding = authority.Bind(entity);
                world.Get<TState>(entity) = state; world.Get<TCommand>(entity) = default;
                inputs.Clear(unchecked((int)(tick + 1))); loop.ResetClock(tick);
                Record(tick); Require(authority.TrySet(in authorityBinding, tick, in state));
                LastMismatchTick = 0;
                LastMismatchEntity = default;
                LastMismatchComponent = null;
                LastReplayMs = 0;
                recoverySequence++;
                epoch = sessionEpoch; lastAuthorityTick = lastAcknowledgedTick = tick; started = true; faulted = false;
            }
            catch { faulted = true; throw; }
            finally { busy = false; }
        }
        /// <summary>Stores one immutable input and completes exactly one next tick; no render delta.</summary>
        public void Predict(in TCommand command)
        {
            Idle(); Scope(); if (!started) throw new InvalidOperationException("Reset from a complete authority state first.");
            uint next = checked(clock.Tick + 1);
            if (!HistoryAvailable(next)) throw new InvalidOperationException("Missing simulation dependency.");
            loop.ValidateReplay(clock.Tick, clock.Tick, replayBudget);
            if (inputs.NextSequence != unchecked((int)next)) throw new InvalidOperationException("Input timeline diverged.");
            busy = true;
            try
            {
                inputs.Push(command);
                if (loop.RunFrame(clock.TickIntervalSeconds) != 1 || clock.Tick != next) throw new InvalidOperationException("Prediction must complete one tick.");
                ForwardTicks++;
            }
            catch { faulted = true; throw; }
            finally { busy = false; }
        }
        /// <summary>
        /// Plans bounded catch-up without assigning a newly sampled render-frame input to elapsed
        /// ticks. Keep the previous held input before SampleTick; consume the current input only
        /// at SampleTick. Zero SampleTick means the target is not reached within this batch, so
        /// the caller must retain (not consume) pending input. Does not advance state or time.
        /// </summary>
        public PredictionFramePlan PlanFrame(uint targetTick, int maxTicks)
        {
            Check(); Scope();
            if (!started) throw new InvalidOperationException("Reset from authority first.");
            if (maxTicks < 1 || maxTicks > 4096) throw new ArgumentOutOfRangeException(nameof(maxTicks));
            if (targetTick <= clock.Tick) return default;
            uint last = (uint)Math.Min((ulong)targetTick, (ulong)clock.Tick + (uint)maxTicks);
            return new PredictionFramePlan(clock.Tick + 1, last, last == targetTick ? targetTick : 0);
        }

        public bool TryGetCommand(uint tick, out TCommand command)
        { Check(); return inputs.TryGetAtSequence(unchecked((int)tick), out command); }
        /// <summary>All new commands plus a bounded redundant tail, clipped to retained/unacknowledged input.
        /// A catch-up batch must not skip its early new commands merely because the current head advanced.</summary>
        public bool TryGetSendRange(uint lastSentTick, int redundancyTicks, out uint first, out uint last)
            => GetSendRange(lastSentTick, redundancyTicks, out first, out last) == InputSendStatus.Ready;

        /// <summary>On HistoryGap the retained range is diagnostic only. Recover before sending.</summary>
        public InputSendStatus GetSendRange(uint lastSentTick, int redundancyTicks, out uint first, out uint last)
        {
            Check(); Scope(); first = last = 0;
            if (!started || lastSentTick > clock.Tick || redundancyTicks < 0 || redundancyTicks > 4096)
                throw new ArgumentOutOfRangeException();
            if (inputs.IsEmpty) return InputSendStatus.Empty;
            ulong candidate = (ulong)lastSentTick + 1 - Math.Min((ulong)lastSentTick, (ulong)redundancyTicks);
            candidate = Math.Max(candidate, (ulong)lastAcknowledgedTick + 1);
            candidate = Math.Max(candidate, unchecked((uint)inputs.HeadSequence));
            if (candidate > clock.Tick) return InputSendStatus.Empty;
            first = (uint)candidate; last = clock.Tick;
            return candidate > (ulong)Math.Max(lastSentTick, lastAcknowledgedTick) + 1
                ? InputSendStatus.HistoryGap : InputSendStatus.Ready;
        }
        public bool TryGetPrediction(uint tick, out TState state)
        { Check(); if (!started) { state = default; return false; } return predictions.TryGet(in predictionBinding, tick, out state); }

        /// <summary>
        /// Ignores old/duplicate snapshots and rejects other epochs without mutation. Ack is the
        /// highest resolved input tick represented by this snapshot (never a transport ACK), <= its
        /// state tick and monotonic. Missing state history or required replay inputs return ResyncRequired without
        /// changing state/clock/history/ack. No current input substitutes for a missing historical tick.
        /// Once mutation begins, exceptions fault the coordinator; explicit Reset is then mandatory.
        /// </summary>
        public PredictionCorrectionResult Reconcile(ulong sessionEpoch, uint tick, uint acknowledgedTick, in TState state)
        {
            if (tracks != null) throw new InvalidOperationException("Use BeginSnapshot for group prediction.");
            return ReconcileCore(sessionEpoch, tick, acknowledgedTick, state);
        }

        private PredictionCorrectionResult ReconcileCore(ulong sessionEpoch, uint tick, uint acknowledgedTick, in TState state)
        {
            Idle(); Scope(); if (!started) throw new InvalidOperationException("Prediction is not initialized.");
            if (sessionEpoch != epoch) return new PredictionCorrectionResult(PredictionCorrectionOutcome.WrongEpoch);
            if (tick == 0 || acknowledgedTick > tick) throw new ArgumentOutOfRangeException(nameof(acknowledgedTick));
            if (tick <= lastAuthorityTick) return new PredictionCorrectionResult(PredictionCorrectionOutcome.IgnoredOld);
            if (acknowledgedTick < lastAcknowledgedTick) throw new ArgumentOutOfRangeException(nameof(acknowledgedTick));
            if (!Complete()) return Resync(PredictionResyncReason.IncompleteSnapshot);
            if (tick > clock.Tick) return Resync(PredictionResyncReason.AuthorityAhead);
            if (!predictions.TryGet(in predictionBinding, tick, out var predicted)) return Resync(PredictionResyncReason.HistoryUnavailable);
            if (tracks != null)
                foreach (var track in tracks)
                    if (!track.Contains(tick)) return Resync(PredictionResyncReason.HistoryUnavailable);
            busy = true;
            try
            {
                var authoritativeCopy = state;
                bool matched = authoritativeCopy.VerifyPrediction(in predicted);
                TrackBase mismatch = null;
                if (matched && tracks != null)
                    foreach (var track in tracks)
                        if (!track.Matches(tick)) { mismatch = track; matched = false; break; }
                if (!matched)
                {
                    if (clock.Tick - tick > replayBudget) return Resync(PredictionResyncReason.ReplayBudget);
                    for (uint t = tick; t < clock.Tick;)
                    {
                        if (!inputs.ContainsSequence(unchecked((int)++t))) return Resync(PredictionResyncReason.HistoryUnavailable);
                        if (!HistoryAvailable(t)) return Resync(PredictionResyncReason.DependencyUnavailable);
                    }
                }
                loop.ValidateReplay(matched ? clock.Tick : tick, clock.Tick, replayBudget);
                if (!matched && replayLimitMs > 0 && (clock.Tick - tick) * estimatedTickMs > replayLimitMs)
                    return Resync(PredictionResyncReason.ReplayBudget);
                Require(authority.TrySet(in authorityBinding, tick, in state));
                int replayed = 0;
                if (!matched)
                {
                    LastMismatchTick = tick;
                    LastMismatchEntity = mismatch?.Target ?? entity;
                    LastMismatchComponent = mismatch?.ComponentType ?? typeof(TState);
                    long start = Stopwatch.GetTimestamp();
                    if (!ComponentStateTransfer.TryRestoreExact(world, authority, in authorityBinding, tick))
                        throw new InvalidOperationException("Prechecked authority restoration failed.");
                    if (tracks != null)
                        foreach (var track in tracks) track.Restore(tick, false);
                    Require(predictions.TruncateAfter(in predictionBinding, tick)); Record(tick);
                    replayed = loop.Replay(tick, clock.Tick, replayBudget);
                    LastReplayMs = (Stopwatch.GetTimestamp() - start) * 1000d / Stopwatch.Frequency;
                    if (replayed > 0)
                    {
                        double measured = LastReplayMs / replayed;
                        estimatedTickMs = Math.Max(measured, estimatedTickMs * 0.875 + measured * 0.125);
                    }
                    if (replayLimitMs > 0 && LastReplayMs > replayLimitMs) BudgetOverruns++;
                    ReplayTicks += replayed; Corrections++;
                }
                else Matches++;
                recoverySequence++;
                lastAuthorityTick = tick; lastAcknowledgedTick = acknowledgedTick;
                inputs.DiscardBefore(unchecked((int)(acknowledgedTick + 1)));
                return new PredictionCorrectionResult(matched ? PredictionCorrectionOutcome.Matched : PredictionCorrectionOutcome.Corrected,
                    replayedTicks: replayed);
            }
            catch { faulted = true; throw; }
            finally { busy = false; }
        }
        private PredictionCorrectionResult Resync(PredictionResyncReason reason)
        { ResyncRequests++; return new PredictionCorrectionResult(PredictionCorrectionOutcome.ResyncRequired, reason); }
        private void Record(uint tick)
        {
            var value = world.Get<TState>(entity);
            Require(predictions.TryRecord(in predictionBinding, tick, in value));
            if (tracks != null)
                foreach (var track in tracks) track.Record(tick);
        }
        private static void Require(PredictionHistoryWriteResult result)
        { if (result != PredictionHistoryWriteResult.Accepted) throw new InvalidOperationException("Prediction history rejected: " + result); }
        private static void Require(BaselineWriteResult result)
        { if (result != BaselineWriteResult.Accepted) throw new InvalidOperationException("Authority history rejected: " + result); }
        private void Scope(bool requireCoverage = true)
        {
            if (world.IsDisposed || (tracks == null && world.EntityCount != 1) || world.PendingDespawnCount != 0 || !world.IsAlive(entity) || world.IsDespawning(entity) ||
                !world.TryGetComponentLifetime<TState>(entity, out ulong s) || s != stateLifetime ||
                !world.TryGetComponentLifetime<TCommand>(entity, out ulong c) || c != commandLifetime)
                throw new InvalidOperationException("Prediction scope changed; recreate from complete authority state.");
            if (tracks == null) return;
            if (requireCoverage && mode == PredictionScopeMode.FixedWorld && world.EntityCount != members.Count)
                throw new InvalidOperationException("FixedWorld requires every entity to be registered.");
            foreach (var track in tracks)
                if (!track.Valid()) throw new InvalidOperationException("Tracked membership changed. Rebuild prediction scope.");
        }
        private void Check()
        {
            if (Environment.CurrentManagedThreadId != owner) throw new InvalidOperationException("Use prediction on its owner thread.");
            if (disposed) throw new ObjectDisposedException(nameof(TickPredictionCoordinator<TCommand, TState>));
        }
        private void Idle(bool allowFault = false)
        { Check(); if (busy || (!allowFault && faulted)) throw new InvalidOperationException("Prediction is busy or requires explicit recovery."); }
        public void Dispose()
        {
            if (disposed) return; Idle(allowFault: true);
            loop.Dispose(); predictions.Dispose(); authority.Dispose(); inputs.Clear(); disposed = true;
        }
        private sealed class InputSystem : ISystem
        {
            private readonly TickPredictionCoordinator<TCommand, TState> host;
            public InputSystem(TickPredictionCoordinator<TCommand, TState> host) { this.host = host; }
            public void Update(World world, CommandBuffer buffer, in EcsTime time)
            {
                if (!host.inputs.TryGetAtSequence(unchecked((int)time.Tick), out var command)) throw new InvalidOperationException("Exact recorded input missing.");
                world.Get<TCommand>(host.entity) = command;
            }
        }
        private sealed class Capture : IEcsTickCompletedSink
        {
            private readonly TickPredictionCoordinator<TCommand, TState> host;
            public Capture(TickPredictionCoordinator<TCommand, TState> host) { this.host = host; }
            public void OnTickCompleted(World world, in EcsTime time) => host.Record(time.Tick);
        }
    }
}
