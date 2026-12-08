//------------------------------------------------------------
// EjoyGame Framework — GamePlay Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Diagnostics;
using System.Net;
using System.Threading;
using System.Threading.Tasks;
using EjoyFramework.GamePlay.Matchmaking;
using NUnit.Framework;

namespace EjoyFramework.GamePlay.Tests.Matchmaking
{
    [TestFixture]
    public sealed class ServerQueryAndMatchmakerTests
    {
        [Test]
        public void SqpChallengeHandshake_QueriesServerInfoAndMeasuresPing()
        {
            var expected = new ServerQueryInfo(
                serverName: "Arena-US-West-01",
                gameType: "Assault",
                map: "Level_01",
                buildId: "2.1.0-rc1",
                currentPlayers: 9,
                maxPlayers: 16,
                port: 7913);

            using var server = new ServerQueryServer(expected);
            using var client = new ServerQueryClient(pollIntervalSeconds: 0.5, requestTimeoutSeconds: 1.0);

            server.Start(0, IPAddress.Loopback);
            client.Start(0);

            var endpoint = new IPEndPoint(IPAddress.Loopback, server.LocalPort);
            ServerQueryResult? received = null;
            client.OnServerResponded += r => received = r;

            // Unauthenticated forged QueryRequest with bogus challengeId must be rejected (zero amplification)
            Span<byte> forged = stackalloc byte[ServerQueryCodec.QueryRequestBytes];
            Assert.IsTrue(ServerQueryCodec.TryWriteQueryRequest(0xDEADBEEFu, SqpChunkFlags.ServerInfo, forged, out _));
            using (var raw = new System.Net.Sockets.UdpClient(new IPEndPoint(IPAddress.Loopback, 0)))
            {
                raw.Send(forged.ToArray(), forged.Length, endpoint);
                Thread.Sleep(5);
                server.Poll();
                Assert.AreEqual(1, server.RejectedDatagrams);
                Assert.AreEqual(0, server.QueryCount);
            }

            client.AddEndpoint(endpoint);
            client.RefreshAll();

            var sw = Stopwatch.StartNew();
            while (!received.HasValue && sw.Elapsed.TotalSeconds < 2.0)
            {
                server.Poll();
                client.Poll();
                Thread.Sleep(2);
            }

            Assert.IsTrue(received.HasValue, "SQP two-step handshake should complete.");
            Assert.AreEqual(expected, received.Value.Info);
            Assert.GreaterOrEqual(received.Value.PingMs, 0f);
            Assert.Less(received.Value.PingMs, 500f);
            Assert.AreEqual(1, server.ChallengeCount);
            Assert.AreEqual(1, server.QueryCount);
        }

        private sealed class FakeMatchmakerTransport : IMatchmakerTransport
        {
            public int DelayMs;
            public MatchmakingResult NextResult = MatchmakingResult.Success(new MatchAssignment("t1", "m1", "127.0.0.1", 7913));

            public async Task<MatchmakingResult> ExchangeAsync(
                string endpoint,
                MatchmakingTicketRequest request,
                CancellationToken cancellationToken)
            {
                if (DelayMs > 0)
                {
                    await Task.Delay(DelayMs, cancellationToken).ConfigureAwait(false);
                }
                cancellationToken.ThrowIfCancellationRequested();
                return NextResult;
            }
        }

        [Test]
        public async Task MatchmakerClient_SupportsAssignmentTimeoutAndExplicitCancel()
        {
            var transport = new FakeMatchmakerTransport();
            using var client = new MatchmakerClient("https://mm.example.com/v1/match", transport, TimeSpan.FromSeconds(2));

            var ok = await client.RequestMatchAsync(new MatchmakingTicketRequest { PlayerId = "p_1001", GameMode = "TDM" });
            Assert.IsTrue(ok.IsSuccess);
            Assert.AreEqual(MatchmakingState.Found, client.State);
            Assert.AreEqual("127.0.0.1", ok.Assignment.ServerHost);
            Assert.AreEqual(7913, ok.Assignment.ServerPort);

            // Timeout transitions to Error
            transport.DelayMs = 300;
            var timedOut = await client.RequestMatchAsync(
                new MatchmakingTicketRequest { PlayerId = "p_1001" },
                timeout: TimeSpan.FromMilliseconds(40));
            Assert.IsFalse(timedOut.IsSuccess);
            Assert.IsFalse(timedOut.IsCancelled);
            Assert.AreEqual(MatchmakingState.Error, client.State);

            // Caller cancellation transitions to Cancelled
            using var cts = new CancellationTokenSource(30);
            var cancelled = await client.RequestMatchAsync(
                new MatchmakingTicketRequest { PlayerId = "p_1001" },
                timeout: TimeSpan.FromSeconds(5),
                cancellationToken: cts.Token);
            Assert.IsFalse(cancelled.IsSuccess);
            Assert.IsTrue(cancelled.IsCancelled);
            Assert.AreEqual(MatchmakingState.Cancelled, client.State);
        }
    }
}
