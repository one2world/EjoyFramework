using System;
using System.Diagnostics;
using EjoyFramework.GamePlay.Netcode.Prediction;
using EjoyGame.Samples.EcsDemo;
using NUnit.Framework;

namespace EjoyFramework.GamePlay.Tests.Netcode.Session
{
    public sealed class PredictionGroupScenarioTests
    {
        [Test]
        public void IndependentOwnersConvergeAfterLossReorderAndCorrections()
        {
            using var first = new PredictionGroupScenario(2, 0);
            using var second = new PredictionGroupScenario(2, 1);
            var history = new PredictedRunner[64][];
            for (int i = 0; i < history.Length; i++) history[i] = new PredictedRunner[2];
            var random = new Random(33);
            const uint end = 100001;
            for (uint tick = 2; tick <= end; tick++)
            {
                var current = history[tick % 64];
                for (int p = 0; p < 2; p++)
                {
                    int speed = random.Next(-5, 6);
                    if (p == 0) first.Step(speed);
                    else second.Step(speed);
                    current[p].Speed = tick % 23 == 0 ? 0 : speed;
                    current[p].Position = history[(tick - 1) % 64][p].Position + current[p].Speed;
                }
                if (tick < 34 || random.Next(4) == 0) continue;
                uint delayed = tick - (uint)random.Next(1, 32);
                var frame = history[delayed % 64];
                if (first.Receive(1, delayed, frame).Outcome == PredictionCorrectionOutcome.ResyncRequired ||
                    second.Receive(1, delayed, frame).Outcome == PredictionCorrectionOutcome.ResyncRequired)
                    Assert.Fail("Unexpected lost history at " + tick);
            }
            first.Receive(1, end, history[end % 64]);
            second.Receive(1, end, history[end % 64]);
            for (int i = 0; i < 2; i++)
            {
                Assert.That(first.Player(i).VerifyPrediction(history[end % 64][i]), Is.True);
                Assert.That(second.Player(i).VerifyPrediction(history[end % 64][i]), Is.True);
            }
            Assert.That(first.ReplayTicks, Is.Positive);
        }

        [TestCase(8)]
        [TestCase(64)]
        [TestCase(256)]
        public void CorrectionCost(int players)
        {
            using var client = new PredictionGroupScenario(players, 0);
            var state = new PredictedRunner[players];
            for (int i = 0; i < 12; i++) client.Step(1);
            const int rounds = 1000;
            var samples = new long[rounds];
            for (int i = 0; i < 100; i++) Cycle(client, state);
            long replayed = client.ReplayTicks;
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < rounds; i++)
            {
                long start = Stopwatch.GetTimestamp();
                Cycle(client, state);
                samples[i] = Stopwatch.GetTimestamp() - start;
            }
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
            Array.Sort(samples);
            TestContext.Progress.WriteLine($"players={players} bytes={client.HistoryBytes} p95us={samples[949] * 1e6 / Stopwatch.Frequency:F2} allocated={allocated}");
            Assert.That(client.ReplayTicks - replayed, Is.EqualTo(8 * rounds));
            Assert.That(allocated, Is.Zero);
        }

        private static void Cycle(PredictionGroupScenario client, PredictedRunner[] state)
        {
            client.Step(1);
            client.Receive(1, client.Tick - 8, state);
        }
    }
}
