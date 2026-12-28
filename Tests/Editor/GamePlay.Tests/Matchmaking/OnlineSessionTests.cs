//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Threading;
using System.Threading.Tasks;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.GamePlay.Matchmaking;
using EjoyFramework.GamePlay.Social;
using NUnit.Framework;

namespace EjoyFramework.GamePlay.Tests.Matchmaking
{
    public sealed class OnlineSessionTests
    {
        private sealed class Subscription : IDisposable
        {
            public bool Released;
            public void Dispose() => Released = true;
        }

        private sealed class Feed : IRosterService
        {
            public string PlayerId { get; set; } = "a";
            public Action<RosterSnapshot> Push;
            public Subscription Handle;
            public RosterSnapshot Initial;
            public readonly OperationSource<OnlineError> Reply = new();
            public long ExpectedRevision;
            public RosterAction ActionSent;

            public IDisposable Subscribe(RosterKind kind, string id, Action<RosterSnapshot> receive)
            {
                Push = receive;
                var handle = Handle = new Subscription();
                if (Initial != null) receive(Initial);
                return handle;
            }

            public GameOperation<OnlineError> ExecuteAsync(RosterKind kind, string id, RosterAction action,
                string targetPlayerId, long expectedRevision, Guid requestId, CancellationToken cancellationToken)
            {
                ActionSent = action;
                ExpectedRevision = expectedRevision;
                return Reply.Operation;
            }
        }

        [Test]
        public void Spectator_RemainsSubscribedUntilRemoved()
        {
            var feed = new Feed();
            var room = new Room("group", "test", 1);
            using var session = new RosterSession(feed, room);
            session.Connect();
            var players = new[] { new RoomSlot(0, "b", true) };
            var spectators = new[] { new RoomSlot(0, "a", false) };
            feed.Push(new RosterSnapshot(RosterKind.Room, "group", 1, "b", players, spectatorSlots: spectators));
            Assert.IsTrue(session.IsSynchronized);
            Assert.IsTrue(room.OnlineSnapshot.IsSpectator("a"));
            Assert.AreEqual(1, room.PlayerCount);
            Assert.IsFalse(feed.Handle.Released);
            feed.Push(new RosterSnapshot(RosterKind.Room, "group", 2, "b", players));
            Assert.IsTrue(feed.Handle.Released);
            Assert.Throws<ArgumentException>(() => new RosterSnapshot(RosterKind.Room, "group", 3, "b", players,
                spectatorSlots: new[] { new RoomSlot(0, "b", false) }));
        }

        private static RosterSnapshot Snapshot(long revision, string owner = "a", string first = "a",
            RosterKind kind = RosterKind.Party, RoomState state = RoomState.Waiting)
            => new RosterSnapshot(kind, "group", revision, owner,
                new[] { new RoomSlot(0, first, first != null), new RoomSlot(1, "b", false) }, state);

        [Test]
        public void Reconnect_ReplacesWholeRoster_IgnoresDuplicatesOldCallbacksAndAccountChanges()
        {
            var feed = new Feed();
            var party = new Party("group", 2);
            using var session = new RosterSession(feed, party);
            int changes = 0;
            party.OnChanged += value => { changes++; Assert.AreEqual(2, value.Count); };
            session.Connect();
            var old = feed.Push;
            old(Snapshot(2));
            old(Snapshot(2, "b"));
            old(Snapshot(1, "b"));
            Assert.AreEqual("a", party.LeaderId);
            Assert.IsTrue(party.Slots[0].IsReady);
            session.Disconnect();
            Assert.IsTrue(feed.Handle.Released);
            session.Connect();
            old(Snapshot(90));
            feed.Push(Snapshot(1));
            Assert.IsFalse(session.IsSynchronized);
            feed.Push(Snapshot(2));
            Assert.IsTrue(session.IsSynchronized);
            feed.Push(Snapshot(8, "b"));
            Assert.AreEqual("b", party.LeaderId);
            feed.PlayerId = "other";
            feed.Push(Snapshot(9));
            Assert.AreEqual(2, changes);
            session.Dispose();
            feed.PlayerId = "a";
            feed.Push(Snapshot(10));
            Assert.AreEqual(8, session.Revision);
            Assert.IsTrue(feed.Handle.Released);
        }

        [Test]
        public async Task Leave_InvalidatesSubscriptionBeforeReply()
        {
            var feed = new Feed { Initial = Snapshot(4) };
            using var session = new RosterSession(feed, new Party("group", 2));
            session.Connect();
            var leave = session.ExecuteAsync(RosterAction.Leave, Guid.NewGuid());
            Assert.IsTrue(feed.Handle.Released);
            Assert.AreEqual(4, feed.ExpectedRevision);
            Assert.AreEqual(RosterAction.Leave, feed.ActionSent);
            feed.Push(Snapshot(5));
            feed.Reply.SetResult(OnlineError.None);
            Assert.AreEqual(OnlineError.None, await leave);
            Assert.AreEqual(4, session.Revision);
        }

        [Test]
        public void ReentrantDisposalDuringSearchCancellation_DropsIncomingSnapshot()
        {
            var feed = new Feed { Initial = Snapshot(1) };
            var party = new Party("group", 2);
            using var session = new RosterSession(feed, party);
            session.Connect();
            var token = session.BindMatch(new Dictionary<string, string>(), Guid.NewGuid());
            using var registration = token.Register(session.Dispose);
            feed.Push(Snapshot(2, "b"));
            Assert.IsTrue(feed.Handle.Released);
            Assert.AreEqual("a", party.LeaderId);
            Assert.AreEqual(1, session.Revision);
        }

        [TestCase(RosterKind.Party)]
        [TestCase(RosterKind.Room)]
        public void RemovalDuringSubscribe_ReleasesReturnedSubscription_AndRejectsLateUpdates(RosterKind kind)
        {
            var feed = new Feed { Initial = Snapshot(7, "b", null, kind) };
            var room = new Room("group", "test", 2, "a");
            var party = new Party("group", 2, "a");
            using var session = kind == RosterKind.Party ? new RosterSession(feed, party) : new RosterSession(feed, room);
            session.Connect();
            Assert.IsTrue(feed.Handle.Released);
            feed.Push(Snapshot(8, kind: kind));
            Assert.AreEqual("b", kind == RosterKind.Party ? party.LeaderId : room.HostId);
            Assert.IsFalse(session.IsSynchronized);
            Assert.Throws<ObjectDisposedException>(() => session.Connect());
        }

        [Test]
        public void RoomTransferAndStart_AreAppliedTogether()
        {
            var feed = new Feed();
            var room = new Room("group", "test", 2, "a");
            using var session = new RosterSession(feed, room);
            session.Connect();
            int changes = 0;
            room.OnChanged += value => changes++;
            feed.Push(Snapshot(4, "b", "a", RosterKind.Room, RoomState.Starting));
            Assert.AreEqual(RoomState.Starting, room.State);
            Assert.AreEqual("b", room.HostId);
            Assert.AreEqual(1, changes);
            Assert.Throws<ArgumentException>(() => Snapshot(5, "b", "b"));
            Assert.Throws<ArgumentException>(() => Snapshot(5, "unknown"));
        }

        private static async GameOperation<T> After<T>(GameOperation gate, Func<GameOperation<T>> request)
        {
            await gate;
            return await request();
        }

        [Test]
        public async Task LastSeat_CommitOrderWins_RetryCannotOccupyTwice()
        {
            var backend = new MemoryMatchmakingBackend();
            var host = new MemoryRoomDirectory(backend, "host");
            var a = new MemoryRoomDirectory(backend, "a");
            var b = new MemoryRoomDirectory(backend, "b");
            var create = Guid.NewGuid();
            var room = (await host.CreateAsync("room", 2, false, create, default)).Value;
            await host.CreateAsync("room", 2, false, create, default);
            Assert.AreEqual(1, backend.AllRooms.Count);
            var gateA = new OperationSource<bool>();
            var gateB = new OperationSource<bool>();
            var key = Guid.NewGuid();
            var first = After(gateA.Operation, () => a.JoinAsync(room.Id, key, default));
            var second = After(gateB.Operation, () => b.JoinAsync(room.Id, key, default));
            gateB.SetResult(true);
            Assert.AreEqual(OnlineError.None, (await second).Error);
            gateA.SetResult(true);
            Assert.AreEqual(OnlineError.Full, (await first).Error);
            Assert.AreEqual(OnlineError.None, (await b.JoinAsync(room.Id, key, default)).Error);
            Assert.AreEqual(OnlineError.Conflict, (await b.JoinAsync("other", key, default)).Error);
            Assert.AreEqual(2, room.PlayerCount);
            room.Leave("b");
            await b.JoinAsync(room.Id, key, default);
            Assert.AreEqual(1, room.PlayerCount);
        }

        [Test]
        public async Task Directory_FiltersAndPages_RedactsPrivateInvites_ReportsDistinctFailures()
        {
            var backend = new MemoryMatchmakingBackend();
            var host = new MemoryRoomDirectory(backend, "host");
            var hidden = (await host.CreateAsync("hidden", 3, true, Guid.NewGuid(), default)).Value;
            foreach (string name in new[] { "x1", "y", "x2" })
                await host.CreateAsync(name, 3, false, Guid.NewGuid(), default);
            var guest = new MemoryRoomDirectory(backend, "guest", (credential, player) =>
            {
                switch (credential.GetToken())
                {
                    case "expired": return new OnlineResult<string>(OnlineError.Expired);
                    case "timeout": return new OnlineResult<string>(OnlineError.Timeout);
                    case "secret": return new OnlineResult<string>(hidden.Id);
                    default: return new OnlineResult<string>(OnlineError.InvalidCredential);
                }
            }, (room, filters) => room.Name.StartsWith(filters["prefix"], StringComparison.Ordinal));
            var filter = new Dictionary<string, string> { ["prefix"] = "x" };
            var page = (await guest.QueryAsync(new RoomQuery(1, null, 2, filter), default)).Value;
            Assert.AreEqual("x1", page.Rooms[0].Name);
            page = (await guest.QueryAsync(new RoomQuery(1, page.NextCursor, 2, filter), default)).Value;
            Assert.AreEqual("x2", page.Rooms[0].Name);
            Assert.IsNull(page.NextCursor);
            Assert.AreEqual(3, (await host.QueryAsync(new RoomQuery(10), default)).Value.Rooms.Count);
            Assert.AreEqual(OnlineError.Forbidden, (await guest.JoinAsync(hidden.Id, Guid.NewGuid(), default)).Error);
            Assert.AreEqual(OnlineError.NotFound, (await guest.JoinAsync("missing", Guid.NewGuid(), default)).Error);
            async GameOperation<OnlineError> Join(string token) =>
                (await guest.JoinByInviteAsync(new InviteCredential(token), Guid.NewGuid(), default)).Error;
            Assert.AreEqual(OnlineError.InvalidCredential, await Join("bad"));
            Assert.AreEqual(OnlineError.Expired, await Join("expired"));
            Assert.AreEqual(OnlineError.Timeout, await Join("timeout"));
            Assert.AreEqual(OnlineError.Cancelled, (await guest.JoinAsync(hidden.Id, Guid.NewGuid(), new CancellationToken(true))).Error);
            Assert.IsFalse(new InviteCredential("secret").ToString().Contains("secret"));
            hidden.SetState(RoomState.InGame);
            Assert.AreEqual(OnlineError.AlreadyStarted, await Join("secret"));
            hidden.SetState(RoomState.Waiting);
            var key = Guid.NewGuid();
            Assert.AreEqual(OnlineError.None, (await guest.JoinByInviteAsync(new InviteCredential("secret"), key, default)).Error);
            Assert.AreEqual(OnlineError.None, (await guest.JoinByInviteAsync(new InviteCredential("secret"), key, default)).Error);
            Assert.AreEqual(OnlineError.Conflict, (await guest.JoinByInviteAsync(new InviteCredential("bad"), key, default)).Error);
        }

        [Test]
        public async Task DuplicateAccept_OneAdmission_AndTerminalTransitionsAreIdempotent()
        {
            var now = DateTimeOffset.UtcNow;
            Invitation Create() => new Invitation("id", InvitationKind.Room, "a", "b", "group", now.AddMinutes(1));
            var invite = Create();
            var room = new Room("group", "test", 2, "a", true);
            int calls = 0;
            OnlineError nested = OnlineError.None;
            room.OnChanged += _ => nested = invite.Respond("b", InvitationState.Accepted, now,
                () => { calls++; return OnlineError.None; });
            GameOperation<OnlineError> Accept() => GameOperation.FromResult(invite.Respond("b", InvitationState.Accepted, now,
                () => { calls++; return RoomAdmission.TryJoin(room, "b", true); }));
            var gate = new OperationSource<bool>();
            var pending = After(gate.Operation, Accept);
            Assert.AreEqual(OnlineError.None, await Accept());
            gate.SetResult(true);
            Assert.AreEqual(OnlineError.None, await pending);
            Assert.AreEqual(1, calls);
            Assert.AreEqual(OnlineError.Conflict, nested);
            Assert.AreEqual(2, room.PlayerCount);
            Assert.AreEqual(OnlineError.Conflict, invite.Respond("a", InvitationState.Revoked, now));
            Assert.AreEqual(OnlineError.Forbidden, Create().Respond("a", InvitationState.Declined, now));
            Assert.AreEqual(OnlineError.None, Create().Respond("a", InvitationState.Revoked, now));
            Assert.AreEqual(OnlineError.None, Create().Respond("b", InvitationState.Declined, now));
            Assert.AreEqual(OnlineError.Expired, Create().Respond("b", InvitationState.Accepted, now.AddMinutes(1)));
        }

        private sealed class Allocator : IMatchmakerTransport
        {
            private readonly Dictionary<string, OperationSource<MatchmakingResult>> m_Searches = new();
            public int Searches => m_Searches.Count;
            public GameOperation<MatchmakingResult> ExchangeAsync(string endpoint, MatchmakingTicketRequest request, CancellationToken token)
            {
                var attributes = request.GroupAttributes;
                string key = attributes["partyId"] + "/" + attributes["partyRevision"] + "/" + attributes["searchId"];
                if (!m_Searches.TryGetValue(key, out var pending))
                    m_Searches.Add(key, pending = new OperationSource<MatchmakingResult>());
                return pending.Operation;
            }

            public void Complete()
            {
                foreach (var pending in m_Searches.Values)
                    pending.TrySetResult(MatchmakingResult.Success(new MatchAssignment("ticket", "match", "host", 1234)));
            }
        }

        [Test]
        public async Task SharedSearch_OneAllocation_PartySurvives_CancelAndRevisionInvalidateLateResults()
        {
            var allocator = new Allocator();
            var a = new Feed { Initial = Snapshot(1) };
            var b = new Feed { PlayerId = "b", Initial = Snapshot(1) };
            var party = new Party("group", 2);
            using var first = new RosterSession(a, party);
            using var second = new RosterSession(b, new Party("group", 2));
            first.Connect();
            second.Connect();
            using var clientA = new MatchmakerClient("endpoint", allocator);
            using var clientB = new MatchmakerClient("endpoint", allocator);
            Guid search = Guid.NewGuid();
            GameOperation<MatchmakingResult> Start(MatchmakerClient client, RosterSession session)
            {
                var ticket = new MatchmakingTicketRequest { PlayerId = session.PlayerId, TeamSize = 2 };
                var token = session.BindMatch(ticket.GroupAttributes, search);
                return client.RequestMatchAsync(ticket, cancellationToken: token);
            }
            var one = Start(clientA, first);
            var two = Start(clientB, second);
            Assert.AreEqual(1, allocator.Searches);
            allocator.Complete();
            Assert.AreEqual("match", (await one).Assignment.MatchId);
            Assert.AreEqual("match", (await two).Assignment.MatchId);
            Assert.AreEqual(2, party.Count);
            search = Guid.NewGuid();
            one = Start(clientA, first);
            two = Start(clientB, second);
            Assert.AreEqual(2, allocator.Searches);
            clientA.Cancel();
            b.Push(Snapshot(2, "b"));
            allocator.Complete();
            Assert.IsTrue((await one).IsCancelled);
            Assert.IsTrue((await two).IsCancelled);
            Assert.AreEqual(MatchmakingState.Cancelled, clientB.State);
        }
    }
}
