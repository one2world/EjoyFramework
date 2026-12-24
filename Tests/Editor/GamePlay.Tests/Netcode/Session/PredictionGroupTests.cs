using System;
using EjoyFramework.Core.Ecs;
using EjoyFramework.GamePlay.Netcode.Prediction;
using NUnit.Framework;
using Client = EjoyFramework.GamePlay.Netcode.Prediction.TickPredictionCoordinator<int, EjoyFramework.GamePlay.Tests.PredictionGroupTests.Position>;

namespace EjoyFramework.GamePlay.Tests
{
    public sealed class PredictionGroupTests
    {
        public struct Position : IPredicted<Position>, IEquatable<Position>
        {
            public int X;
            public bool Equals(Position other) => X == other.X;
            public bool VerifyPrediction(in Position p) => X == p.X;
        }

        private sealed class Movement : ISystem
        {
            public Entity Player, Projectile;
            public ReplayHistory<int> Platform;
            public void Update(World world, CommandBuffer buffer, in EcsTime time)
            {
                ref var slot = ref world.Get<PredictedLifetime>(Projectile);
                int input = world.Get<int>(Player);
                if (input == 1 && !slot.Active)
                {
                    slot.Spawn(time.Tick);
                    world.Get<Position>(Projectile) = default;
                }
                if (input == -1) slot.Despawn(slot.SpawnId);
                if (slot.Active) world.Get<Position>(Projectile).X += (int)(world.Get<PredictionRandom>(Player).NextUInt() % 10);
                world.Get<Position>(Player).X += Platform.Read(1, time.Tick);
            }
        }

        private World world;
        private Client client;
        private Entity player, projectile;
        private Client.Track<Position> position;
        private Client.Track<PredictionRandom> random;
        private Client.Track<PredictedLifetime> life;
        private ReplayHistory<int> platform;

        [SetUp]
        public void Setup()
        {
            world = new World();
            player = world.CreateEntity();
            projectile = world.CreateEntity();
            world.Set(player, 0);
            world.Set(player, new Position());
            world.Set(player, new PredictionRandom());
            world.Set(projectile, new PredictedLifetime());
            world.Set(projectile, new Position());
            client = new Client(world, player, PredictionScopeMode.FixedWorld, historyCapacity: 8);
            random = client.TrackComponent<PredictionRandom>(player);
            position = client.TrackComponent<Position>(projectile);
            life = client.TrackComponent<PredictedLifetime>(projectile);
            platform = new ReplayHistory<int>(4);
            platform.Reset(1, 2);
            client.RequireHistory(platform);
            client.AddSimulation(new Movement { Player = player, Projectile = projectile, Platform = platform });
            Frame(1).Reset();
        }

        [TearDown]
        public void Cleanup() { client.Dispose(); world.Dispose(); }

        private Client.Snapshot Frame(uint tick, int x = 0, uint seed = 0)
        {
            var frame = client.BeginSnapshot(1, tick, tick, new Position { X = x });
            frame.Set(position, default);
            frame.Set(life, default);
            frame.Set(random, new PredictionRandom { State = seed });
            return frame;
        }

        private void Step(int input)
        {
            uint tick = client.Tick + 1;
            platform.Record(1, tick, (int)tick);
            client.Predict(input);
        }

        [Test]
        public void SecondaryMismatchRestoresAllComponentsAndReplaysSpawnAndDeath()
        {
            Step(0); Step(1); Step(-1); Step(1);
            var result = Frame(2, 2, 42).Reconcile();
            Assert.That(result.ReplayedTicks, Is.EqualTo(3));
            Assert.That(client.Current.X, Is.EqualTo(14));
            var rng = new PredictionRandom { State = 42 };
            rng.NextUInt();
            Assert.That(world.Get<Position>(projectile).X, Is.EqualTo(rng.NextUInt() % 10));
            Assert.That(world.Get<PredictionRandom>(player).State, Is.EqualTo(rng.State));
            Assert.That(life.TryGetPrediction(4, out var dead) && !dead.Active, Is.True);
            Assert.That(world.Get<PredictedLifetime>(projectile).Generation, Is.EqualTo(2));
            Assert.That(world.Get<PredictedLifetime>(projectile).Despawn(3), Is.False);
        }

        [Test]
        public void PartialOrExpiredSnapshotCannotMutateWorld()
        {
            Step(1);
            var old = Frame(2);
            var partial = client.BeginSnapshot(1, 2, 2, default);
            Assert.Throws<InvalidOperationException>(() => old.Reconcile());
            partial.Set(life, default);
            Assert.Throws<ArgumentException>(() => partial.Set(life, default));
            Assert.That(partial.Reconcile().Reason, Is.EqualTo(PredictionResyncReason.IncompleteSnapshot));
            Assert.That(client.AcknowledgedTick, Is.EqualTo(1));
            Assert.That(world.Get<PredictedLifetime>(projectile).Active, Is.True);
            Assert.That(client.Current.X, Is.EqualTo(2));
        }

        [Test]
        public void MissingColliderPreventsPartialCorrection()
        {
            for (int i = 0; i < 6; i++) Step(0);
            Assert.That(Frame(2).Reconcile().Reason, Is.EqualTo(PredictionResyncReason.DependencyUnavailable));
            Assert.That(client.Current.X, Is.EqualTo(27));
            Assert.That(client.AcknowledgedTick, Is.EqualTo(1));
        }

        [Test]
        public void ResetDropsPriorEpochAndAllHistory()
        {
            Step(1); Step(0);
            var snapshot = client.BeginSnapshot(2, 2, 2, default);
            snapshot.Set(life, default);
            snapshot.Set(position, default);
            snapshot.Set(random, default);
            snapshot.Reset();
            Assert.That(life.TryGetPrediction(1, out _), Is.False);
            Assert.That(Frame(3).Reconcile().Outcome, Is.EqualTo(PredictionCorrectionOutcome.WrongEpoch));
            Assert.Throws<InvalidOperationException>(() => client.Predict(1));
        }

        [Test]
        public void FixedWorldRejectsMembershipChangesBeforeMutation()
        {
            world.CreateEntity();
            Assert.Throws<InvalidOperationException>(() => client.Predict(0));
            Assert.That(client.Tick, Is.EqualTo(1));
        }

        [Test]
        public void TimingAdaptsToLossWithoutRewindingForStaleSamples()
        {
            var timing = new PredictionTiming(60, 2, 9);
            timing.Observe(1, 2, 0.02, 0);
            double delay = timing.InterpolationSeconds;
            int lead = timing.LeadTicks;
            timing.Observe(1.1, 2.2, 0.22, 0.2);
            Assert.That(timing.LeadTicks, Is.GreaterThan(lead).And.LessThanOrEqualTo(9));
            Assert.That(timing.InterpolationSeconds, Is.GreaterThan(delay));
            Assert.That(timing.Observe(1, 2.3, 0, 0), Is.False);
            Assert.That(client.PlanFrame(timing, 2.3, 3).LastTick, Is.EqualTo(4));
            Assert.Throws<ArgumentOutOfRangeException>(() => timing.Observe(2, 3, double.NaN, 0));
        }

        [Test]
        public void TimeBudgetRejectsWithoutPartialCommit()
        {
            Step(0); Step(1);
            client.SetReplayBudget(0.5, 1);
            Assert.That(Frame(2, 2, 1).Reconcile().Reason, Is.EqualTo(PredictionResyncReason.ReplayBudget));
            Assert.That(client.AcknowledgedTick, Is.EqualTo(1));
            client.SetReplayBudget(5, 1);
            Assert.That(Frame(2, 2, 1).Reconcile().Outcome, Is.EqualTo(PredictionCorrectionOutcome.Corrected));
            Assert.That(client.LastMismatchComponent, Is.EqualTo(typeof(PredictionRandom)));
            Assert.That(client.LastMismatchEntity, Is.EqualTo(player));
        }

        [Test]
        public void PerEntitySmoothingDoesNotChangeSimulation()
        {
            var smoother = new PredictionSmoother<Position>(1, (in Position state, Span<float> output) => output[0] = state.X);
            float[] rendered = new float[1];
            Step(0);
            var old = client.Current;
            Frame(2, 8).Reconcile();
            smoother.Correct(old, client.Current);
            smoother.Render(client.Current, rendered, 1, 1);
            Assert.That(rendered[0], Is.EqualTo(5));
            Assert.That(client.Current.X, Is.EqualTo(8));
        }

        [Test]
        public void RecordingFindsFirstDivergentEntityAndComponent()
        {
            var tape = new Client.Recording(client, 3);
            Step(0); tape.Capture();
            Step(1); tape.Capture();
            Step(0); tape.Capture();
            Frame(1).Reset();
            Assert.That(tape.Replay(), Is.True);
            Frame(1, 0, 99).Reset();
            Assert.That(tape.Replay(), Is.False);
            Assert.That(tape.FirstMismatchTick, Is.EqualTo(2));
            Assert.That(tape.Component, Is.EqualTo(typeof(PredictionRandom)));
            Assert.That(tape.Target, Is.EqualTo(player));
        }

        [Test]
        public void ChangeWindowEvictionAndCorrectionRequireExactCoverage()
        {
            using var group = new Client(world, player, PredictionScopeMode.Group, historyCapacity: 12);
            var changes = group.TrackChanges<Position>(projectile, 2);
            var baseline = group.BeginSnapshot(1, 1, 1, default);
            baseline.Set(changes, default);
            baseline.Reset();
            group.Predict(0);
            world.Get<Position>(projectile).X = 4;
            group.Predict(0);
            group.Predict(0);
            world.Get<Position>(projectile).X = 9;
            group.Predict(0);
            var expired = group.BeginSnapshot(1, 2, 2, default);
            expired.Set(changes, default);
            Assert.That(expired.Reconcile().Reason, Is.EqualTo(PredictionResyncReason.HistoryUnavailable));
            Assert.That(changes.TryGetPrediction(4, out var prior) && prior.X == 4, Is.True);
            var correction = group.BeginSnapshot(1, 4, 4, default);
            correction.Set(changes, new Position { X = 11 });
            Assert.That(correction.Reconcile().ReplayedTicks, Is.EqualTo(1));
            Assert.That(changes.TryGetPrediction(5, out var latest) && latest.X == 11, Is.True);
            Assert.That(changes.TryGetPrediction(3, out var first) && first.X == 4, Is.True);
        }

        [Test]
        public void HistoryBudgetRejectsRegistrationBeforeAllocation()
        {
            using var root = new Client(world, player, PredictionScopeMode.Group);
            using var group = new Client(world, player, PredictionScopeMode.Group, historyByteLimit: root.HistoryBytes);
            Assert.Throws<InvalidOperationException>(() => group.TrackComponent<Position>(projectile));
            Assert.That(group.ComponentCount, Is.EqualTo(1));
        }

        [Test]
        public void WarmSpawnAndGroupCorrectionsDoNotAllocate()
        {
            for (int i = 0; i < 32; i++) Correct();
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 256; i++) Correct();
            long bytes = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.That(bytes, Is.Zero);
            Assert.That(client.Corrections, Is.EqualTo(288));
        }

        private void Correct()
        {
            Step(-1); Step(1);
            Frame(client.Tick - 1, 0, client.Tick).Reconcile();
        }

        [Test]
        public void LedgerRetractsOnSlotExitAndRejectsRetiredSpawn()
        {
            var ledger = new PredictedEventLedger(4);
            var slot = new PredictedLifetime(3, 1, true);
            var old = slot.EventScope(1);
            var output = new PredictionEventTransition[4];
            ledger.Follow(1, slot, 1, output);
            Assert.That(ledger.Predict(old, new PredictionEventId(2)), Is.EqualTo(PredictedEventAdmission.Started));
            slot.Despawn(3);
            Assert.That(ledger.Follow(1, slot, 2, output), Is.EqualTo(1));
            Assert.That(output[0].Resolution, Is.EqualTo(PredictionEventResolution.ScopeReset));
            slot.Spawn(4);
            ledger.Follow(1, slot, 2, output);
            Assert.That(ledger.Predict(old, new PredictionEventId(3)), Is.EqualTo(PredictedEventAdmission.WrongScope));
        }

        [Test]
        public void AuthorityTransfersAndRevokesPredictionAcrossAoiBoundary()
        {
            world.Set(projectile, default(PredictionOwnership));
            using var group = new Client(world, player, PredictionScopeMode.Group);
            var lease = group.TrackComponent<PredictionOwnership>(projectile);
            var initial = group.BeginSnapshot(3, 1, 1, default);
            initial.Set(lease, new PredictionOwnership(1, true, 7));
            initial.Reset();
            group.Predict(0);
            group.Predict(0);
            var transfer = group.BeginSnapshot(3, 2, 2, default);
            transfer.Set(lease, new PredictionOwnership(2, true, 8));
            Assert.That(transfer.Reconcile().ReplayedTicks, Is.EqualTo(1));
            Assert.That(world.Get<PredictionOwnership>(projectile).CanPredict(8), Is.True);
            var leave = group.BeginSnapshot(3, 3, 3, default);
            leave.Set(lease, new PredictionOwnership(3, false, 0));
            leave.Reconcile();
            Assert.That(world.Get<PredictionOwnership>(projectile).CanPredict(8), Is.False);
        }

        [Test] public void GroupRecoveryRequiresLatestRequestAndWriter()
        {
            var old = client.BeginRecovery(1);
            var current = client.BeginRecovery(1);
            var stale = Frame(2);
            var latest = Frame(3, 12);
            Assert.IsFalse(stale.TryReset(current));
            Assert.IsFalse(latest.TryReset(old));
            Assert.IsTrue(latest.TryReset(current));
            Assert.IsFalse(latest.TryReset(current));
            Assert.AreEqual(12, client.Current.X);
        }

        [Test] public void MatchingGroupDoesNotRequireEvictedReplayDependencies()
        {
            for (int i = 0; i < 6; i++) Step(0);
            var request = client.BeginRecovery(1);
            Assert.AreEqual(PredictionCorrectionOutcome.Matched, Frame(2, 2).Reconcile().Outcome);
            Assert.IsFalse(request.IsCurrent);
            Assert.AreEqual(2, client.AcknowledgedTick);
        }
    }
}
