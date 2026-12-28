//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Http;
using EjoyFramework.GamePlay.Matchmaking;
using NUnit.Framework;
using EjoyFramework.GamePlay.Online;

namespace EjoyFramework.GamePlay.Tests.Matchmaking
{
    public sealed class HttpRosterServiceTests
    {
        private sealed class Transport : IHttpClient
        {
            public int Count;
            public Action<HttpResponse> Reply;
            public HttpRequest Request;

            public void Send(HttpRequest request, Action<HttpResponse> onComplete)
            {
                Count++;
                Request = request;
                Reply = onComplete;
            }
        }

        private const string Body = @"{""error"":""None"",""snapshot"":{""kind"":""Room"",""id"":""x"",
            ""revision"":3,""ownerId"":""a"",""state"":""Waiting"",""slots"":[
            {""index"":0,""playerId"":""a"",""isReady"":true},{""index"":1,""playerId"":null,""isReady"":false}]}}";

        [Test]
        public async Task RouteClose_InvalidatesDelayedCandidate()
        {
            var http = new Transport();
            using var session = new OnlineSession(http, "https://example.org", "a", "key");
            var route = new DatagramRoute(session, "game");
            var refresh = route.RefreshAsync();
            var late = http.Reply;
            var close = route.CloseAsync();
            http.Reply(HttpResponse.Success(200, Encoding.UTF8.GetBytes(@"{""error"":""None""}")));
            Assert.AreEqual(OnlineError.None, await close);
            late(HttpResponse.Success(200, Encoding.UTF8.GetBytes(@"{""error"":""None"",""candidate"":""127.0.0.1:1234""}")));
            Assert.AreEqual(OnlineError.Cancelled, await refresh);
            Assert.IsNull(route.Candidate);
        }

        [Test]
        public async Task Reconnect_ReleasesLateTransportAndClosesOnLogout()
        {
            var http = new Transport();
            using var session = new OnlineSession(http, "https://example.org", "a", "key");
            using var connection = new GameConnection(session, "game");
            var entered = new OperationSource<bool>();
            var delayed = new OperationSource<IDisposable>();
            var first = connection.ReconnectAsync((_, _) => { entered.SetResult(true); return delayed.Operation; });
            var body = Encoding.UTF8.GetBytes(@"{""error"":""None"",""matchId"":""game"",""ticketId"":""a"",""epoch"":2}");
            http.Reply(HttpResponse.Success(200, body));
            await entered.Operation;
            var current = new System.IO.MemoryStream();
            var second = connection.ReconnectAsync((_, _) => GameOperation.FromResult<IDisposable>(current));
            http.Reply(HttpResponse.Success(200, body));
            Assert.AreEqual(OnlineError.None, await second);
            var stale = new System.IO.MemoryStream();
            delayed.SetResult(stale);
            Assert.AreEqual(OnlineError.Cancelled, await first);
            Assert.IsFalse(stale.CanRead);
            Assert.IsTrue(current.CanRead);
            session.Dispose();
            Assert.IsFalse(current.CanRead);
        }

        [Test]
        public async Task SharedDeviceSession_UsesExchangedTokenAndCancelsOutstandingRequestsOnLogout()
        {
            var http = new Transport();
            var login = OnlineSession.LoginAsync(http, "https://example.org", "credential", "phone");
            Assert.AreEqual("Bearer credential", http.Request.Headers["Authorization"]);
            http.Reply(HttpResponse.Success(200, Encoding.UTF8.GetBytes(
                @"{""error"":""None"",""playerId"":""a"",""token"":""device-token""}")));
            using var session = (await login).Value;
            using var client = new HttpRosterService(session);
            var pending = client.CreatePrivateAsync(RosterKind.Room, 2, Guid.NewGuid());
            Assert.AreEqual("Bearer device-token", http.Request.Headers["Authorization"]);
            var late = http.Reply;
            var logout = session.LogoutAsync();
            http.Reply(HttpResponse.Success(200, Encoding.UTF8.GetBytes(@"{""error"":""None""}")));
            Assert.AreEqual(OnlineError.None, await logout);
            late(HttpResponse.Success(200, Encoding.UTF8.GetBytes(Body)));
            Assert.AreEqual(OnlineError.Cancelled, (await pending).Error);
        }

        [Test]
        public async Task SingleFlight_IgnoresDisposedSubscriptions()
        {
            var http = new Transport();
            using var client = new HttpRosterService(http, "http://127.0.0.1:8000", "a", "token");
            int delivered = 0;
            var subscription = client.Subscribe(RosterKind.Room, "x", _ => delivered++);
            client.Poll();
            Assert.AreEqual(1, http.Count);
            Assert.IsTrue(http.Request.DisableRedirects);
            Assert.AreEqual("Bearer token", http.Request.Headers["Authorization"]);
            Assert.AreEqual("http://127.0.0.1:8000/roster", http.Request.Url);
            subscription.Dispose();
            http.Reply(HttpResponse.Success(200, Encoding.UTF8.GetBytes(Body)));
            var task = client.SyncAsync(RosterKind.Room, "x");
            http.Reply(HttpResponse.Success(200, Encoding.UTF8.GetBytes(Body)));
            var snapshot = (await task).Value;
            Assert.AreEqual(3, snapshot.Revision);
            Assert.IsTrue(snapshot.Slots[0].IsReady);
            Assert.IsTrue(snapshot.Slots[1].IsEmpty);
            Assert.AreEqual(0, delivered);
        }

        [Test]
        public async Task NoDeliveryAfterLogoutOrCancellation()
        {
            var http = new Transport();
            Assert.Throws<ArgumentException>(() => new HttpRosterService(http, "http://example.org", "a", "token"));
            var client = new HttpRosterService(http, "https://example.org", "a", "token");
            var cancelled = await client.SyncAsync(RosterKind.Room, "x", new CancellationToken(true));
            Assert.AreEqual(OnlineError.Cancelled, cancelled.Error);
            Assert.AreEqual(0, http.Count);
            var pending = client.CreateAsync(RosterKind.Room, 4, Guid.NewGuid());
            client.Dispose();
            http.Reply(HttpResponse.Success(200, Encoding.UTF8.GetBytes(Body)));
            Assert.AreEqual(OnlineError.Cancelled, (await pending).Error);
        }
    }
}
