//------------------------------------------------------------
// EjoyGame Framework — GamePlay Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Diagnostics;
using System.Text;
using EjoyFramework.Core.Http;
using System.Net;
using System.Threading;
using System.Threading.Tasks;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.GamePlay.Matchmaking;
using NUnit.Framework;

namespace EjoyFramework.GamePlay.Tests.Matchmaking
{
    [TestFixture]
    public sealed class ServerQueryAndMatchmakerTests
    {
        [TestCase(false)]
        [TestCase(true)]
        public void IdleServerQueryPollingDoesNotAllocate(bool serverSide)
        {
            using var client = new ServerQueryClient();
            using var server = new ServerQueryServer();
            if (serverSide) server.Start(0, IPAddress.Loopback);
            else client.Start();

            Action<int> poll = serverSide ? (Action<int>)server.Poll : client.Poll;
            for (int i = 0; i < 32; ++i) poll(64);
            long before = GC.GetAllocatedBytesForCurrentThread();
            for (int i = 0; i < 256; ++i) poll(64);
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;

            Assert.AreEqual(0L, allocated);
        }

        private sealed class QueueHttp : IHttpManager
        {
            public string BaseUrl { get; set; }
            public HttpRetryPolicy RetryPolicy { get; set; }
            public string SearchId;
            public int Calls;
            public void SetDefaultHeader(string key, string value) => throw new NotSupportedException();
            public void SetClient(IHttpClient client) => throw new NotSupportedException();
            public void Get(string url, Action<HttpResponse> done) => throw new NotSupportedException();
            public void PostJson(string url, string json, Action<HttpResponse> done) => throw new NotSupportedException();

            public void Send(HttpRequest request, Action<HttpResponse> done)
            {
                Assert.IsTrue(request.DisableRedirects);
                Assert.AreEqual("Bearer session", request.Headers["Authorization"]);
                string body = Encoding.UTF8.GetString(request.Body);
                Assert.That(body, Does.Contain(SearchId));
                Calls++;
                if (Calls == 2) Assert.That(body, Does.Contain("Current"));
                if (Calls == 3) Assert.That(body, Does.Contain("Cancel"));
                string status = Calls == 1 ? "Queued" : Calls == 2 ? "Assigned" : "Cancelled";
                string response = $@"{{""error"":""None"",""status"":""{status}"",""searchId"":""{SearchId}"",
                    ""serverHost"":""localhost"",""serverPort"":7777,""ticketId"":""a"",""matchId"":""m""}}";
                done(HttpResponse.Success(200, Encoding.UTF8.GetBytes(response)));
            }
        }

        [Test]
        public async Task QueueTransport_PollsAndExplicitlyCancelsRemoteTicket()
        {
            var search = Guid.NewGuid();
            var http = new QueueHttp { SearchId = search.ToString("N") };
            const string url = "https://example.org/match";
            var transport = new HttpMatchmakerTransport(http, "session", url);
            var ticket = new MatchmakingTicketRequest { PlayerId = "player" };
            ticket.GroupAttributes["searchId"] = http.SearchId;
            var result = await transport.ExchangeAsync(url, ticket, default);
            Assert.AreEqual("m", result.Assignment.MatchId);
            Assert.IsTrue(await transport.CancelSearchAsync(url, search));
            Assert.AreEqual(3, http.Calls);
        }

        [TestCase("localhost", 1, true)]
        [TestCase("localhost", 65535, true)]
        [TestCase("localhost", 0, false)]
        [TestCase("localhost", 65536, false)]
        [TestCase("", 7913, false)]
        public void HasValidServerEndpoint_OnlyRequiresHostAndPort(string host, int port, bool expected)
        {
            var assignment = new MatchAssignment(null, null, host, port);
            Assert.AreEqual(expected, assignment.HasValidServerEndpoint);
        }

        [TestCase(false)]
        [TestCase(true)]
        public void SqpChallengeHandshake_QueriesServerInfoAndMeasuresPing(bool refreshAll)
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

            if (refreshAll)
            {
                client.AddEndpoint(endpoint);
                client.RefreshAll();
            }
            else
            {
                client.RequestServerInfo(endpoint);
            }
            Assert.IsFalse(client.TryGetLatestResult(endpoint, out _));

            var sw = Stopwatch.StartNew();
            while (!received.HasValue && sw.Elapsed.TotalSeconds < 2.0)
            {
                server.Poll();
                client.Poll();
                Thread.Sleep(2);
            }

            Assert.IsTrue(client.TryGetLatestResult(endpoint, out var latest));
            Assert.AreEqual(expected, latest.Info);
            Assert.IsTrue(received.HasValue, "SQP two-step handshake should complete.");
            Assert.AreEqual(expected, received.Value.Info);
            Assert.GreaterOrEqual(received.Value.PingMs, 0f);
            Assert.Less(received.Value.PingMs, 500f);
            Assert.AreEqual(1, server.ChallengeCount);
            Assert.AreEqual(1, server.QueryCount);
        }

        // Cancellation and completion are independent so a stale transport can finish in any order.
        private sealed class ControlledTransport : IMatchmakerTransport
        {
            public sealed class Exchange
            {
                public readonly OperationSource<MatchmakingResult> Reply =
                    new OperationSource<MatchmakingResult>(deferContinuations: true);
                public CancellationToken Token;

                public void Succeed() => Reply.SetResult(MatchmakingResult.Success(
                    new MatchAssignment("ticket", "match", "127.0.0.1", 7913)));
            }

            public Exchange Last { get; private set; }

            public GameOperation<MatchmakingResult> ExchangeAsync(string endpoint, MatchmakingTicketRequest request,
                CancellationToken cancellationToken)
            {
                Last = new Exchange { Token = cancellationToken };
                return Last.Reply.Operation;
            }
        }

        private static MatchmakingTicketRequest Ticket() => new MatchmakingTicketRequest { PlayerId = "player" };

        [TestCase(true)]
        [TestCase(false)]
        public async Task ExplicitCancel_WithoutCallerToken_RemainsCancelled(bool throws)
        {
            var transport = new ControlledTransport();
            using var client = new MatchmakerClient("local", transport);
            var pending = client.RequestMatchAsync(Ticket());
            client.Cancel();
            Assert.AreEqual(MatchmakingState.Cancelled, client.State);
            Assert.IsTrue(transport.Last.Token.IsCancellationRequested);
            if (throws) transport.Last.Reply.SetCanceled();
            else transport.Last.Succeed();
            Assert.IsTrue((await pending).IsCancelled);
            Assert.AreEqual(MatchmakingState.Cancelled, client.State);
        }

        [TestCase(true)]
        [TestCase(false)]
        public async Task SupersededRequest_CannotOverwriteNewRequest(bool finishNewFirst)
        {
            var transport = new ControlledTransport();
            using var client = new MatchmakerClient("local", transport);
            var first = client.RequestMatchAsync(Ticket());
            var stale = transport.Last;
            var second = client.RequestMatchAsync(Ticket());
            Assert.IsTrue(stale.Token.IsCancellationRequested);
            if (finishNewFirst)
            {
                transport.Last.Succeed();
                Assert.IsTrue((await second).IsSuccess);
                stale.Succeed();
            }
            else stale.Reply.SetException(new InvalidOperationException("stale failure"));

            var oldResult = await first;
            Assert.AreEqual(finishNewFirst ? MatchmakingState.Found : MatchmakingState.Searching, client.State);
            Assert.IsTrue(oldResult.IsCancelled);
            if (!finishNewFirst)
            {
                client.Cancel();
                Assert.IsTrue(transport.Last.Token.IsCancellationRequested);
                transport.Last.Reply.SetCanceled();
                Assert.IsTrue((await second).IsCancelled);
            }
        }

        [TestCase(false)]
        [TestCase(true)]
        public async Task Timeout_PreservesReasonAndAllowsRetry(bool cancelCallerAfterTimeout)
        {
            var transport = new ControlledTransport();
            using var client = new MatchmakerClient("local", transport);
            using var caller = new CancellationTokenSource();
            var pending = client.RequestMatchAsync(Ticket(), TimeSpan.FromMilliseconds(200), caller.Token);
            var signal = new TaskCompletionSource<bool>(TaskCreationOptions.RunContinuationsAsynchronously);
            using var registration = transport.Last.Token.Register(() => signal.TrySetResult(true));
            Assert.AreSame(signal.Task, await Task.WhenAny(signal.Task, Task.Delay(5000)));
            Assert.AreEqual(MatchmakingState.Error, client.State);
            if (cancelCallerAfterTimeout) caller.Cancel();
            transport.Last.Reply.SetCanceled();
            var result = await pending;
            Assert.IsFalse(result.IsSuccess);
            Assert.IsFalse(result.IsCancelled);
            StringAssert.Contains("timed out", result.ErrorMessage);
            Assert.AreEqual(MatchmakingState.Error, client.State);

            var retry = client.RequestMatchAsync(Ticket());
            transport.Last.Succeed();
            Assert.IsTrue((await retry).IsSuccess);
            Assert.AreEqual(MatchmakingState.Found, client.State);
        }

        [Test]
        public async Task CallerCancellation_IgnoresLateTransportFailure()
        {
            var transport = new ControlledTransport();
            using var client = new MatchmakerClient("local", transport);
            using var caller = new CancellationTokenSource();
            var pending = client.RequestMatchAsync(Ticket(), cancellationToken: caller.Token);
            caller.Cancel();
            Assert.AreEqual(MatchmakingState.Cancelled, client.State);
            transport.Last.Reply.SetException(new InvalidOperationException("late failure"));
            Assert.IsTrue((await pending).IsCancelled);
            Assert.AreEqual(MatchmakingState.Cancelled, client.State);
        }

        [Test]
        public async Task AlreadyCancelledCaller_DoesNotStartTransport()
        {
            var transport = new ControlledTransport();
            using var client = new MatchmakerClient("local", transport);
            var result = await client.RequestMatchAsync(Ticket(), cancellationToken: new CancellationToken(true));
            Assert.IsTrue(result.IsCancelled);
            Assert.AreEqual(MatchmakingState.Cancelled, client.State);
            Assert.IsNull(transport.Last);
        }

        [Test]
        public async Task CancellationCallback_StartsThirdRequest_OnlyThirdCanPublish()
        {
            var transport = new ControlledTransport();
            using var client = new MatchmakerClient("local", transport);
            var first = client.RequestMatchAsync(Ticket());
            var stale = transport.Last;
            GameOperation<MatchmakingResult>? third = null;
            using var registration = stale.Token.Register(() => third = client.RequestMatchAsync(Ticket()));

            var second = client.RequestMatchAsync(Ticket());
            Assert.IsNotNull(third);
            Assert.IsTrue(second.IsCompleted);
            Assert.IsTrue((await second).IsCancelled);
            Assert.AreEqual(MatchmakingState.Searching, client.State);
            transport.Last.Succeed();
            Assert.IsTrue((await third.Value).IsSuccess);
            stale.Reply.SetCanceled();
            Assert.IsTrue((await first).IsCancelled);
            Assert.AreEqual(MatchmakingState.Found, client.State);
        }

        [Test]
        public async Task InvalidRequest_DoesNotChangeActiveSearch()
        {
            var transport = new ControlledTransport();
            using var client = new MatchmakerClient("local", transport);
            var pending = client.RequestMatchAsync(Ticket());
            Assert.IsFalse((await client.RequestMatchAsync(new MatchmakingTicketRequest())).IsSuccess);
            Assert.AreEqual(MatchmakingState.Searching, client.State);
            transport.Last.Succeed();
            Assert.IsTrue((await pending).IsSuccess);
        }

        private sealed class FakeMatchmakerTransport : IMatchmakerTransport
        {
            public int DelayMs;
            public MatchmakingResult NextResult = MatchmakingResult.Success(new MatchAssignment("t1", "m1", "127.0.0.1", 7913));

            public async GameOperation<MatchmakingResult> ExchangeAsync(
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
        public async Task MatchmakerClient_SupportsAssignmentTimeoutAndCallerCancellation()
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
