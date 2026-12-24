using System;
using EjoyFramework.Core.Ecs;
using EjoyFramework.GamePlay.Netcode.Prediction;
using Session = EjoyFramework.GamePlay.Netcode.Prediction.TickPredictionCoordinator<int, EjoyGame.Samples.EcsDemo.PredictedRunner>;

namespace EjoyGame.Samples.EcsDemo
{
    public struct PredictedRunner : IPredicted<PredictedRunner>
    {
        public int Position, Speed;
        public bool VerifyPrediction(in PredictedRunner predicted) =>
            Position == predicted.Position && Speed == predicted.Speed;
    }

    /// <summary>A fixed roster with one input owner and remote runners extrapolated at last known speed.
    /// Wire order is roster order, never a local Entity index. Replace the session on roster transfer.</summary>
    public sealed class PredictionGroupScenario : IDisposable
    {
        private sealed class Movement : ISystem
        {
            internal Entity[] Players;
            internal int Local;
            public void Update(World world, CommandBuffer buffer, in EcsTime time)
            {
                world.Get<PredictedRunner>(Players[Local]).Speed = world.Get<int>(Players[Local]);
                foreach (var player in Players)
                {
                    ref var runner = ref world.Get<PredictedRunner>(player);
                    runner.Position += runner.Speed;
                }
            }
        }

        private readonly World world;
        private readonly Session session;
        private readonly Movement movement;
        private readonly Session.Track<PredictedRunner>[] tracks;
        public uint Tick => session.Tick;
        public long HistoryBytes => session.HistoryBytes;
        public long ReplayTicks => session.ReplayTicks;
        public PredictedRunner Player(int index) => world.Get<PredictedRunner>(movement.Players[index]);

        public PredictionGroupScenario(int count, int localIndex, ulong epoch = 1)
        {
            if (count < 1 || count > 1024 || (uint)localIndex >= count || epoch == 0)
                throw new ArgumentOutOfRangeException();
            world = new World(count);
            var players = new Entity[count];
            movement = new Movement { Players = players, Local = localIndex };
            // Place the owner first in local storage to keep root history dense.
            for (int i = 0; i < count; i++)
            {
                var player = world.CreateEntity();
                players[(localIndex + i) % count] = player;
                world.Set(player, default(PredictedRunner));
            }
            world.Set(players[localIndex], 0);
            session = new Session(world, players[localIndex], PredictionScopeMode.FixedWorld);
            tracks = new Session.Track<PredictedRunner>[count];
            for (int i = 0; i < count; i++)
                if (i != localIndex) tracks[i] = session.TrackComponent<PredictedRunner>(players[i]);
            session.AddSimulation(movement);
            var start = session.BeginSnapshot(epoch, 1, 1, default);
            foreach (var track in tracks)
                if (track != null) start.Set(track, default);
            start.Reset();
        }

        public void Step(int speed) => session.Predict(speed);

        public PredictionCorrectionResult Receive(ulong epoch, uint tick, ReadOnlySpan<PredictedRunner> runners)
        {
            if (runners.Length != tracks.Length) throw new ArgumentException("Incomplete roster.");
            var snapshot = session.BeginSnapshot(epoch, tick, tick, runners[movement.Local]);
            for (int i = 0; i < tracks.Length; i++)
                if (tracks[i] != null) snapshot.Set(tracks[i], runners[i]);
            return snapshot.Reconcile();
        }

        public void Dispose()
        {
            session.Dispose();
            world.Dispose();
        }
    }
}
