//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Http;
using UnityEngine;
using EjoyFramework.GamePlay.Online;

namespace EjoyFramework.GamePlay.Matchmaking
{
    /// <summary>
    /// One authenticated account, one subscription per roster kind. Call Poll on the Unity thread
    /// at a fixed interval while connected. Dispose before switching accounts.
    /// </summary>
    public sealed class HttpRosterService : IRosterService, IRoomDirectory, IDisposable
    {
        private readonly OnlineSession m_Session;
        private readonly bool m_OwnsSession;
        private readonly Subscription[] m_Subscriptions = new Subscription[2];
        private readonly CancellationTokenSource m_Lifetime = new CancellationTokenSource();
        private bool m_Disposed;
        public string PlayerId { get; }
        public event Action<RosterKind, string, OnlineError> SyncFailed;

        public HttpRosterService(IHttpClient http, string baseUrl, string playerId, string token)
            : this(new OnlineSession(http, baseUrl, playerId, token)) => m_OwnsSession = true;

        public HttpRosterService(OnlineSession session)
        {
            m_Session = session ?? throw new ArgumentNullException(nameof(session));
            PlayerId = session.PlayerId;
        }

        public IDisposable Subscribe(RosterKind kind, string id, Action<RosterSnapshot> receive)
        {
            EnsureActive();
            if (string.IsNullOrWhiteSpace(id)) throw new ArgumentException(nameof(id));
            if (receive == null) throw new ArgumentNullException(nameof(receive));
            if (m_Subscriptions[(int)kind] != null) throw new InvalidOperationException("Already subscribed.");
            var subscription = new Subscription(this, kind, id, receive);
            m_Subscriptions[(int)kind] = subscription;
            subscription.PollAsync().Forget();
            return subscription;
        }

        public void Poll()
        {
            EnsureActive();
            foreach (var subscription in m_Subscriptions)
                if (subscription != null) subscription.PollAsync().Forget();
        }

        public GameOperation<OnlineResult<RosterSnapshot>> CreateAsync(RosterKind kind, int capacity, Guid requestId,
            CancellationToken token = default) => ReadAsync(new Command(kind, "Create", null, requestId)
                { capacity = capacity }, token);

        public GameOperation<OnlineResult<RosterSnapshot>> CreatePrivateAsync(RosterKind kind, int capacity, Guid requestId,
            CancellationToken token = default) => ReadAsync(new Command(kind, "Create", null, requestId)
                { capacity = capacity, @private = true }, token);

        public GameOperation<OnlineResult<RosterSnapshot>> SyncAsync(RosterKind kind, string id = null,
            CancellationToken token = default) => ReadAsync(new Command(kind, "Sync", id, Guid.Empty), token);

        private async GameOperation<OnlineResult<RosterSnapshot>> ReadAsync(Command command, CancellationToken token)
        {
            var reply = await SendAsync(command, token);
            if (reply.Error != OnlineError.None) return new OnlineResult<RosterSnapshot>(reply.Error);
            return reply.Snapshot == null ? new OnlineResult<RosterSnapshot>(OnlineError.Unavailable)
                : new OnlineResult<RosterSnapshot>(reply.Snapshot);
        }

        public async GameOperation<OnlineError> ExecuteAsync(RosterKind kind, string id, RosterAction action,
            string targetPlayerId, long expectedRevision, Guid requestId, CancellationToken cancellationToken)
        {
            var command = new Command(kind, action.ToString(), id, requestId)
                { target = targetPlayerId, revision = expectedRevision };
            return (await SendAsync(command, cancellationToken)).Error;
        }

        public async GameOperation<OnlineError> MoveAsync(string roomId, int seat, long revision, Guid requestId,
            CancellationToken token = default) =>
            (await SendAsync(new Command(RosterKind.Room, "Move", roomId, requestId)
                { seat = seat, revision = revision }, token)).Error;

        public async GameOperation<OnlineResult<RoomPage>> QueryAsync(RoomQuery query, CancellationToken token = default)
        {
            EnsureActive();
            if (query.Filters?.Count > 0) throw new ArgumentException("Unsupported directory filters.", nameof(query));
            using var linked = CancellationTokenSource.CreateLinkedTokenSource(token, m_Lifetime.Token);
            var result = await m_Session.CallAsync<Page>(OnlineEndpoint.Roster,
                new Command(RosterKind.Room, "List", null, default)
                { cursor = query.Cursor, pageSize = query.PageSize, minimumFreeSlots = query.MinimumFreeSlots, role = query.Role.ToString() }, linked.Token);
            if (result.Error != OnlineError.None) return new OnlineResult<RoomPage>(result.Error);
            if (result.Value.items == null) return new OnlineResult<RoomPage>(OnlineError.Unavailable);
            return new OnlineResult<RoomPage>(new RoomPage(Array.ConvertAll(result.Value.items,
                r => new RoomSummary(r.id, r.name, r.playerCount, r.capacity, r.requiresPassword, r.spectatorCount, r.spectatorCapacity)), result.Value.nextCursor));
        }

        public GameOperation<OnlineResult<Room>> CreateAsync(string name, int capacity, bool isPrivate, Guid requestId,
            CancellationToken token = default) => RoomAsync(new Command(RosterKind.Room, "Create", null, requestId)
                { name = name, capacity = capacity, @private = isPrivate }, token);

        public GameOperation<OnlineResult<Room>> CreateRoomAsync(string name, int capacity, int spectatorCapacity,
            Guid requestId, bool isPrivate = false, string password = null, bool requireSeatApproval = false,
            CancellationToken token = default) =>
            RoomAsync(new Command(RosterKind.Room, "Create", null, requestId)
            {
                name = name, capacity = capacity, spectatorCapacity = spectatorCapacity, @private = isPrivate,
                password = password, requireSeatApproval = requireSeatApproval
            }, token);

        public GameOperation<OnlineResult<Room>> JoinAsSpectatorAsync(string roomId, Guid requestId,
            string password = null, CancellationToken token = default) =>
            RoomAsync(new Command(RosterKind.Room, "Join", roomId, requestId)
                { role = "Spectator", password = password }, token);

        public GameOperation<OnlineResult<Room>> SpectateByInviteAsync(InviteCredential credential, Guid requestId,
            CancellationToken token = default) =>
            RoomAsync(new Command(RosterKind.Room, "JoinByInvite", null, requestId)
                { role = "Spectator", invite = credential.GetToken() }, token);

        public GameOperation<OnlineResult<RosterSnapshot>> RequestSeatChangeAsync(RosterSnapshot room, RoomMemberRole role,
            int seat, Guid requestId, CancellationToken token = default) =>
            ReadAsync(new Command(RosterKind.Room, "RequestSeatChange", room.Id, requestId)
                { role = role.ToString(), seat = seat, revision = room.Revision }, token);

        public GameOperation<OnlineResult<RosterSnapshot>> ApproveSeatChangeAsync(RosterSnapshot room, string seatRequestId,
            Guid requestId, CancellationToken token = default) =>
            ReadAsync(new Command(RosterKind.Room, "ApproveSeatChange", room.Id, requestId)
                { seatRequestId = seatRequestId, revision = room.Revision }, token);

        public GameOperation<OnlineResult<RosterSnapshot>> RejectSeatChangeAsync(RosterSnapshot room, string seatRequestId,
            Guid requestId, CancellationToken token = default) =>
            ReadAsync(new Command(RosterKind.Room, "RejectSeatChange", room.Id, requestId)
                { seatRequestId = seatRequestId, revision = room.Revision }, token);

        public GameOperation<OnlineResult<RosterSnapshot>> MoveMemberAsync(RosterSnapshot room, string playerId,
            RoomMemberRole role, int seat, Guid requestId, CancellationToken token = default) =>
            ReadAsync(new Command(RosterKind.Room, "MoveMember", room.Id, requestId)
                { target = playerId, role = role.ToString(), seat = seat, revision = room.Revision }, token);

        public GameOperation<OnlineResult<Room>> JoinWithPasswordAsync(string roomId, string password, Guid requestId,
            CancellationToken token = default) =>
            RoomAsync(new Command(RosterKind.Room, "Join", roomId, requestId) { password = password }, token);

        public async GameOperation<OnlineError> SetRoomPasswordAsync(RosterSnapshot room, string password, Guid requestId,
            CancellationToken token = default) =>
            (await SendAsync(new Command(RosterKind.Room, "SetPassword", room.Id, requestId)
                { revision = room.Revision, password = password }, token)).Error;

        public async GameOperation<OnlineError> ClearRoomPasswordAsync(RosterSnapshot room, Guid requestId,
            CancellationToken token = default) =>
            (await SendAsync(new Command(RosterKind.Room, "ClearPassword", room.Id, requestId)
                { revision = room.Revision }, token)).Error;

        public GameOperation<OnlineResult<Room>> JoinAsync(string roomId, Guid requestId, CancellationToken token = default) =>
            RoomAsync(new Command(RosterKind.Room, "Join", roomId, requestId), token);

        public GameOperation<OnlineResult<Room>> JoinByInviteAsync(InviteCredential credential, Guid requestId,
            CancellationToken token = default) => RoomAsync(new Command(RosterKind.Room, "JoinByInvite", null, requestId)
                { invite = credential.GetToken() }, token);

        private async GameOperation<OnlineResult<Room>> RoomAsync(Command command, CancellationToken token)
        {
            var result = await ReadAsync(command, token);
            if (result.Error != OnlineError.None) return new OnlineResult<Room>(result.Error);
            var snapshot = result.Value;
            var room = new Room(snapshot.Id, snapshot.Name, snapshot.Slots.Count, isPrivate: snapshot.IsPrivate);
            room.Apply(snapshot);
            return new OnlineResult<Room>(room);
        }

        public async GameOperation<OnlineError> SetPropertiesAsync(RosterSnapshot snapshot, RosterProperty[] fields,
            Guid requestId, bool resetReady = false, CancellationToken token = default) =>
            await UpdateAsync(snapshot, fields, requestId, false, resetReady, token);

        public GameOperation<OnlineError> SetMemberPropertiesAsync(RosterSnapshot snapshot, RosterProperty[] fields,
            Guid requestId, CancellationToken token = default) =>
            UpdateAsync(snapshot, fields, requestId, true, false, token);

        private async GameOperation<OnlineError> UpdateAsync(RosterSnapshot snapshot, RosterProperty[] fields,
            Guid requestId, bool personal, bool resetReady, CancellationToken token)
        {
            var command = new Command(snapshot.Kind, personal ? "SetMemberProperties" : "SetProperties",
                snapshot.Id, requestId)
            {
                revision = snapshot.Revision,
                resetReady = resetReady,
                properties = Array.ConvertAll(fields, field => new Property { key = field.Key, value = field.Value })
            };
            return (await SendAsync(command, token)).Error;
        }

        private async GameOperation<(OnlineError Error, RosterSnapshot Snapshot)> SendAsync(Command command, CancellationToken token)
        {
            EnsureActive();
            using var linked = CancellationTokenSource.CreateLinkedTokenSource(m_Lifetime.Token, token);
            var response = await m_Session.PostAsync(OnlineEndpoint.Roster, command, linked.Token);
            if (m_Disposed || linked.IsCancellationRequested) return (OnlineError.Cancelled, null);
            if (response.Error != OnlineError.None) return (response.Error, null);

            try
            {
                var reply = JsonUtility.FromJson<Reply>(response.Value);
                if (reply == null || !Enum.TryParse(reply.error, out OnlineError error))
                    return (OnlineError.Unavailable, null);
                if (error != OnlineError.None || command.action == "Leave") return (error, null);
                var data = reply.snapshot;
                if (data?.slots == null || data.kind != command.kind || (command.id != null && command.id != data.id)
                    || !Enum.TryParse(data.kind, out RosterKind kind) || !Enum.TryParse(data.state, out RoomState state))
                    return (OnlineError.Unavailable, null);
                var slots = new RoomSlot[data.slots.Length];
                for (int i = 0; i < slots.Length; i++)
                {
                    var slot = data.slots[i];
                    slots[i] = new RoomSlot(slot.index, string.IsNullOrEmpty(slot.playerId) ? null : slot.playerId, slot.isReady);
                }
                return (error, new RosterSnapshot(kind, data.id, data.revision, data.ownerId, slots, state,
                    Array.ConvertAll(data.properties ?? Array.Empty<Property>(), p =>
                        new RosterProperty(p.key, p.value, string.IsNullOrEmpty(p.playerId) ? null : p.playerId)), data.name, data.isPrivate, data.requiresPassword,
                    Array.ConvertAll(data.spectatorSlots ?? Array.Empty<Slot>(), slot =>
                        new RoomSlot(slot.index, string.IsNullOrEmpty(slot.playerId) ? null : slot.playerId, slot.isReady)),
                    data.requireSeatApproval, Array.ConvertAll(data.seatRequests ?? Array.Empty<SeatRequest>(), request =>
                        new SeatChangeRequest(request.id, request.playerId, Enum.Parse<RoomMemberRole>(request.role), request.seat))));
            }
            catch (ArgumentException) { return (OnlineError.Unavailable, null); }
        }

        private void EnsureActive()
        {
            if (m_Disposed || m_Session.IsDisposed) throw new ObjectDisposedException(nameof(HttpRosterService));
        }

        public void Dispose()
        {
            if (m_Disposed) return;
            m_Disposed = true;
            foreach (var subscription in m_Subscriptions) subscription?.Dispose();
            m_Lifetime.Cancel();
            m_Lifetime.Dispose();
            if (m_OwnsSession) m_Session.Dispose();
        }

        private sealed class Subscription : IDisposable
        {
            private readonly HttpRosterService m_Client;
            private readonly RosterKind m_Kind;
            private readonly string m_Id;
            private readonly Action<RosterSnapshot> m_Receive;
            private bool m_Pending;
            private bool m_Released;

            internal Subscription(HttpRosterService client, RosterKind kind, string id, Action<RosterSnapshot> receive)
            {
                m_Client = client;
                m_Kind = kind;
                m_Id = id;
                m_Receive = receive;
            }

            internal async GameOperation PollAsync()
            {
                if (m_Pending || m_Released) return;
                m_Pending = true;
                try
                {
                    var result = await m_Client.SyncAsync(m_Kind, m_Id);
                    if (m_Released) return;
                    if (result.Error == OnlineError.None) m_Receive(result.Value);
                    else m_Client.SyncFailed?.Invoke(m_Kind, m_Id, result.Error);
                }
                catch (Exception ex) { Debug.LogException(ex); }
                finally { m_Pending = false; }
            }

            public void Dispose()
            {
                if (m_Released) return;
                m_Released = true;
                m_Client.m_Subscriptions[(int)m_Kind] = null;
            }
        }

        [Serializable]
        private sealed class Command
        {
            public string kind, action, id, requestId, target, cursor, name, invite, password, role, seatRequestId;
            public int pageSize, minimumFreeSlots;
            public long revision = -1;
            public int capacity, spectatorCapacity, seat = -1;
            public bool @private, resetReady, requireSeatApproval;
            public Property[] properties;

            public Command(RosterKind kind, string action, string id, Guid requestId)
            {
                this.kind = kind.ToString();
                this.action = action;
                this.id = id;
                this.requestId = requestId.ToString();
            }
        }

#pragma warning disable CS0649 // Wire fields populated by JsonUtility.
        [Serializable] private sealed class Page : ServiceReply { public Listing[] items; public string nextCursor; }
        [Serializable] private sealed class Listing { public string id, name; public bool requiresPassword; public int capacity, playerCount, spectatorCount, spectatorCapacity; }
        [Serializable] private sealed class Property { public string key, value, playerId; }
        [Serializable] private sealed class Reply { public string error; public Snapshot snapshot; }
        [Serializable] private sealed class Snapshot
        {
            public string kind, id, ownerId, state, name;
            public bool isPrivate, requiresPassword, requireSeatApproval;
            public Property[] properties;
            public long revision;
            public Slot[] slots, spectatorSlots;
            public SeatRequest[] seatRequests;
        }
        [Serializable] private sealed class SeatRequest { public string id, playerId, role; public int seat; }
        [Serializable] private struct Slot { public int index; public string playerId; public bool isReady; }
#pragma warning restore CS0649
    }
}
