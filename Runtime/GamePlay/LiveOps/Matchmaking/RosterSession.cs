//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Globalization;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.GamePlay.Social;

namespace EjoyFramework.GamePlay.Matchmaking
{
    public enum RosterKind { Party, Room }
    public enum RoomMemberRole { Player, Spectator }

    public sealed class SeatChangeRequest
    {
        public string Id { get; }
        public string PlayerId { get; }
        public RoomMemberRole Role { get; }
        public int Seat { get; }

        public SeatChangeRequest(string id, string playerId, RoomMemberRole role, int seat)
        {
            Id = id;
            PlayerId = playerId;
            Role = role;
            Seat = seat;
        }
    }

    public enum RosterAction { Join, Leave, Ready, Unready, Remove, TransferOwnership }

    /// <summary>Bounded public text visible only to current roster members.</summary>
    public sealed class RosterProperty
    {
        public string Key { get; }
        public string Value { get; }
        public string PlayerId { get; }
        public RosterProperty(string key, string value, string playerId = null)
        {
            Key = key;
            Value = value;
            PlayerId = playerId;
        }
    }

    /// <summary>全量快照。复用不可变的 RoomSlot 表示固定座位，包含空位。</summary>
    public sealed class RosterSnapshot
    {
        public RosterKind Kind { get; }
        public string Id { get; }
        public long Revision { get; }
        public string OwnerId { get; }
        public RoomState State { get; }
        public IReadOnlyList<RoomSlot> Slots { get; }

        public string Name { get; }
        public bool IsPrivate { get; }
        public bool RequiresPassword { get; }
        public bool RequireSeatApproval { get; }
        public IReadOnlyList<RoomSlot> SpectatorSlots { get; }
        public IReadOnlyList<SeatChangeRequest> SeatRequests { get; }

        public bool IsSpectator(string playerId)
        {
            if (string.IsNullOrEmpty(playerId)) return false;
            for (int i = 0; i < SpectatorSlots.Count; i++)
                if (SpectatorSlots[i].PlayerId == playerId) return true;
            return false;
        }
        public IReadOnlyList<RosterProperty> Properties { get; }

        public string GetProperty(string key, string playerId = null)
        {
            foreach (var property in Properties)
                if (property.Key == key && property.PlayerId == playerId) return property.Value;
            return null;
        }

        public RosterSnapshot(RosterKind kind, string id, long revision, string ownerId,
            IReadOnlyList<RoomSlot> slots, RoomState state = RoomState.Waiting,
            IReadOnlyList<RosterProperty> properties = null, string name = null, bool isPrivate = false, bool requiresPassword = false,
            IReadOnlyList<RoomSlot> spectatorSlots = null, bool requireSeatApproval = false,
            IReadOnlyList<SeatChangeRequest> seatRequests = null)
        {
            if (string.IsNullOrWhiteSpace(id)) throw new ArgumentException(nameof(id));
            if (revision < 0) throw new ArgumentOutOfRangeException(nameof(revision));
            if (slots == null) throw new ArgumentNullException(nameof(slots));
            if (kind != RosterKind.Party && kind != RosterKind.Room) throw new ArgumentOutOfRangeException(nameof(kind));
            if (state < RoomState.Waiting || state > RoomState.Closed) throw new ArgumentOutOfRangeException(nameof(state));

            var players = new HashSet<string>(StringComparer.Ordinal);
            var copy = new RoomSlot[slots.Count];
            for (int i = 0; i < slots.Count; i++)
            {
                var slot = slots[i];
                if (slot == null || slot.Index != i || (slot.IsEmpty
                    ? slot.IsReady || slot.PlayerId != null
                    : string.IsNullOrWhiteSpace(slot.PlayerId) || !players.Add(slot.PlayerId)))
                    throw new ArgumentException("Invalid or duplicate roster slot.", nameof(slots));
                copy[i] = slot;
            }
            if (players.Count == 0 ? ownerId != null : !players.Contains(ownerId))
                throw new ArgumentException("Owner must occupy a slot.", nameof(ownerId));

            if (spectatorSlots?.Count > 64 || (kind == RosterKind.Party && spectatorSlots?.Count > 0))
                throw new ArgumentException(nameof(spectatorSlots));
            var spectators = new RoomSlot[spectatorSlots?.Count ?? 0];
            for (int i = 0; i < spectators.Length; i++)
            {
                var slot = spectatorSlots[i];
                if (slot == null || slot.Index != i || slot.IsReady || (slot.PlayerId != null &&
                    (string.IsNullOrWhiteSpace(slot.PlayerId) || !players.Add(slot.PlayerId))))
                    throw new ArgumentException(nameof(spectatorSlots));
                spectators[i] = slot;
            }
            SpectatorSlots = Array.AsReadOnly(spectators);
            RequireSeatApproval = requireSeatApproval;
            SeatRequests = seatRequests == null ? Array.Empty<SeatChangeRequest>() :
                new List<SeatChangeRequest>(seatRequests).AsReadOnly();
            Kind = kind;
            Id = id;
            Revision = revision;
            OwnerId = ownerId;
            State = state;
            Slots = Array.AsReadOnly(copy);
            Name = string.IsNullOrWhiteSpace(name) ? id : name;
            IsPrivate = isPrivate;
            RequiresPassword = requiresPassword;
            Properties = properties == null ? Array.Empty<RosterProperty>() :
                new List<RosterProperty>(properties).AsReadOnly();
        }
    }

    /// <summary>绑定已认证账号。订阅时先发送全量快照。命令成功后向订阅者发布新版本，包括离开的成员。</summary>
    public interface IRosterService
    {
        string PlayerId { get; }
        IDisposable Subscribe(RosterKind kind, string id, Action<RosterSnapshot> receive);
        GameOperation<OnlineError> ExecuteAsync(RosterKind kind, string id, RosterAction action,
            string targetPlayerId, long expectedRevision, Guid requestId, CancellationToken cancellationToken);
    }

    /// <summary>一个本地模型对应一个会话。调用、推送与模型事件都在同一线程串行执行。</summary>
    public sealed class RosterSession : IDisposable
    {
        private readonly IRosterService m_Service;
        private readonly Party m_Party;
        private readonly Room m_Room;
        private IDisposable m_Subscription;
        private CancellationTokenSource m_SearchLifetime;
        private long m_Generation;
        private bool m_Disposed;

        public string PlayerId { get; }
        public string Id => m_Party != null ? m_Party.Id : m_Room.Id;
        public RosterKind Kind => m_Party != null ? RosterKind.Party : RosterKind.Room;
        public long Revision { get; private set; } = -1;
        public RosterSnapshot Snapshot { get; private set; }
        public bool IsSynchronized { get; private set; }

        public RosterSession(IRosterService service, Party party)
            : this(service, party ?? throw new ArgumentNullException(nameof(party)), null) { }

        public RosterSession(IRosterService service, Room room)
            : this(service, null, room ?? throw new ArgumentNullException(nameof(room))) { }

        private RosterSession(IRosterService service, Party party, Room room)
        {
            m_Service = service ?? throw new ArgumentNullException(nameof(service));
            PlayerId = service.PlayerId;
            m_Party = party;
            m_Room = room;
            if (string.IsNullOrWhiteSpace(PlayerId) || string.IsNullOrWhiteSpace(Id))
                throw new ArgumentException("Player and roster identifiers are required.");
        }

        public void Connect()
        {
            if (m_Disposed) throw new ObjectDisposedException(nameof(RosterSession));
            long generation = ++m_Generation;
            DisconnectSubscription();
            if (generation != m_Generation) return;
            var subscription = m_Service.Subscribe(Kind, Id, snapshot => Receive(generation, snapshot));
            // Subscribe 可能同步回放首帧，事件中允许退队或重新订阅。
            if (generation == m_Generation) m_Subscription = subscription;
            else subscription.Dispose();
        }

        private void Receive(long generation, RosterSnapshot snapshot)
        {
            if (generation != m_Generation || PlayerId != m_Service.PlayerId ||
                snapshot.Kind != Kind || snapshot.Id != Id || snapshot.Revision < Revision ||
                (snapshot.Revision == Revision && IsSynchronized)) return;
            if (snapshot.Slots.Count != (m_Party?.MaxSize ?? m_Room.MaxPlayers))
                throw new ArgumentException("Roster capacity changed.", nameof(snapshot));

            if (snapshot.Revision == Revision)
            {
                IsSynchronized = true;
                return;
            }

            bool member = snapshot.IsSpectator(PlayerId);
            foreach (var slot in snapshot.Slots)
                if (slot.PlayerId == PlayerId) member = true;

            // 取消回调可能同步退队、重连或送达更新版本。先使旧搜索失效，再提交当前帧。
            IsSynchronized = false;
            CancelSearch();
            if (generation != m_Generation || Revision >= snapshot.Revision || PlayerId != m_Service.PlayerId) return;
            Snapshot = snapshot;
            Revision = snapshot.Revision;
            IsSynchronized = true;
            if (!member || (Kind == RosterKind.Room && snapshot.State == RoomState.Closed)) Dispose();
            if (m_Party != null) m_Party.Apply(snapshot);
            else m_Room.Apply(snapshot);
        }

        /// <summary>命令不乐观修改本地模型。离开时立即终止订阅，失败后需新建会话重新同步。</summary>
        public GameOperation<OnlineError> ExecuteAsync(RosterAction action, Guid requestId,
            string targetPlayerId = null, CancellationToken cancellationToken = default)
        {
            if (!IsSynchronized || PlayerId != m_Service.PlayerId)
                throw new InvalidOperationException("A synchronized roster is required.");
            if (requestId == Guid.Empty) throw new ArgumentException(nameof(requestId));
            if ((action == RosterAction.Remove || action == RosterAction.TransferOwnership) &&
                string.IsNullOrWhiteSpace(targetPlayerId)) throw new ArgumentException(nameof(targetPlayerId));
            if (cancellationToken.IsCancellationRequested) return GameOperation.FromResult(OnlineError.Cancelled);
            if (action == RosterAction.Leave) Dispose();
            return m_Service.ExecuteAsync(Kind, Id, action, targetPlayerId, Revision, requestId, cancellationToken);
        }

        /// <summary>将所有成员共享的本次搜索标识与队伍版本写入 MatchmakingTicketRequest.GroupAttributes。</summary>
        public CancellationToken BindMatch(IDictionary<string, string> groupAttributes, Guid searchId)
        {
            if (m_Party == null || !IsSynchronized || PlayerId != m_Service.PlayerId)
                throw new InvalidOperationException("A synchronized party is required.");
            if (searchId == Guid.Empty) throw new ArgumentException(nameof(searchId));
            groupAttributes["partyId"] = Id;
            groupAttributes["partyRevision"] = Revision.ToString(CultureInfo.InvariantCulture);
            groupAttributes["searchId"] = searchId.ToString("N");
            m_SearchLifetime ??= new CancellationTokenSource();
            return m_SearchLifetime.Token;
        }

        private void CancelSearch()
        {
            var search = m_SearchLifetime;
            m_SearchLifetime = null;
            if (search == null) return;
            using (search) search.Cancel();
        }

        public void Disconnect()
        {
            ++m_Generation;
            DisconnectSubscription();
        }

        private void DisconnectSubscription()
        {
            IsSynchronized = false;
            var old = m_Subscription;
            m_Subscription = null;
            try { CancelSearch(); }
            finally { old?.Dispose(); }
        }

        public void Dispose()
        {
            if (m_Disposed) return;
            m_Disposed = true;
            Disconnect();
        }
    }
}
