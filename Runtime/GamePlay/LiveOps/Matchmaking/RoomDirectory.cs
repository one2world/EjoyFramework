//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Threading;
using EjoyFramework.Core.Scheduling;

namespace EjoyFramework.GamePlay.Matchmaking
{
    public enum OnlineError
    {
        None, NotFound, Full, AlreadyStarted, InvalidCredential, Expired,
        Forbidden, Timeout, Cancelled, Conflict, Unavailable, RateLimited
    }

    public sealed class OnlineResult<T> where T : class
    {
        public OnlineError Error { get; }
        public T Value { get; }

        public OnlineResult(T value) => Value = value ?? throw new ArgumentNullException(nameof(value));

        public OnlineResult(OnlineError error)
        {
            if (error == OnlineError.None) throw new ArgumentException(nameof(error));
            Error = error;
        }
    }

    /// <summary>公开目录仅包含展示字段，不携带成员、连接地址或加入凭证。</summary>
    public sealed class RoomSummary
    {
        public string Id { get; }
        public string Name { get; }
        public int PlayerCount { get; }
        public int Capacity { get; }
        public bool RequiresPassword { get; }
        public int SpectatorCount { get; }
        public int SpectatorCapacity { get; }

        public RoomSummary(string id, string name, int playerCount, int capacity, bool requiresPassword = false,
            int spectatorCount = 0, int spectatorCapacity = 0)
        {
            Id = id;
            Name = name;
            PlayerCount = playerCount;
            RequiresPassword = requiresPassword;
            SpectatorCount = spectatorCount;
            SpectatorCapacity = spectatorCapacity;
            Capacity = capacity;
        }
    }

    public sealed class RoomQuery
    {
        public int PageSize { get; }
        public string Cursor { get; }
        public int MinimumFreeSlots { get; }
        public RoomMemberRole Role { get; }
        public IReadOnlyDictionary<string, string> Filters { get; }

        public RoomQuery(int pageSize, string cursor = null, int minimumFreeSlots = 1,
            IReadOnlyDictionary<string, string> filters = null, RoomMemberRole role = RoomMemberRole.Player)
        {
            if (pageSize < 1) throw new ArgumentOutOfRangeException(nameof(pageSize));
            if (minimumFreeSlots < 1) throw new ArgumentOutOfRangeException(nameof(minimumFreeSlots));
            PageSize = pageSize;
            Cursor = cursor;
            MinimumFreeSlots = minimumFreeSlots;
            Role = role;
            Filters = filters;
        }
    }

    public sealed class RoomPage
    {
        public IReadOnlyList<RoomSummary> Rooms { get; }
        public string NextCursor { get; }

        public RoomPage(IReadOnlyList<RoomSummary> rooms, string nextCursor = null)
        {
            Rooms = rooms ?? throw new ArgumentNullException(nameof(rooms));
            NextCursor = nextCursor;
        }

        /// <summary>供内存目录复用。按稳定创建顺序分页，游标为上页末项 ID，要求原序列保留关闭记录。</summary>
        public static RoomPage Select(IEnumerable<Room> rooms, RoomQuery query,
            Func<Room, IReadOnlyDictionary<string, string>, bool> matches = null)
        {
            if (query.Filters?.Count > 0 && matches == null)
                throw new ArgumentException("A filter evaluator is required.", nameof(matches));
            // The in-memory backend has no spectator admission authority.
            if (query.Role == RoomMemberRole.Spectator) return new RoomPage(Array.Empty<RoomSummary>());
            var page = new List<RoomSummary>();
            bool seeking = query.Cursor != null;
            foreach (var room in rooms)
            {
                if (seeking)
                {
                    seeking = room.Id != query.Cursor;
                    continue;
                }
                if (room.IsPrivate || room.State != RoomState.Waiting ||
                    room.MaxPlayers - room.PlayerCount < query.MinimumFreeSlots ||
                    (matches != null && !matches(room, query.Filters))) continue;
                if (page.Count == query.PageSize) return new RoomPage(page, page[page.Count - 1].Id);
                page.Add(new RoomSummary(room.Id, room.Name, room.PlayerCount, room.MaxPlayers));
            }
            if (seeking) throw new ArgumentException("Unknown room cursor.", nameof(query));
            return new RoomPage(page);
        }
    }

    /// <summary>不透明的邀请凭证。仅在传输边界显式读取，禁止记录或结构化序列化请求对象。</summary>
    public sealed class InviteCredential
    {
        private readonly string m_Value;

        public InviteCredential(string value)
        {
            if (string.IsNullOrWhiteSpace(value)) throw new ArgumentException(nameof(value));
            m_Value = value;
        }

        public string GetToken() => m_Value;
        public override string ToString() => "[redacted]";
    }

    /// <summary>
    /// 已认证会话。写操作按账号和 requestId 去重，同键不同参数返回 Conflict。
    /// 事务内核验权限、有效期和余位，保存结果后应答。重试复用原键，取消不承诺回滚。
    /// </summary>
    public interface IRoomDirectory
    {
        GameOperation<OnlineResult<RoomPage>> QueryAsync(RoomQuery query, CancellationToken cancellationToken);
        GameOperation<OnlineResult<Room>> CreateAsync(string name, int capacity, bool isPrivate,
            Guid requestId, CancellationToken cancellationToken);
        GameOperation<OnlineResult<Room>> JoinAsync(string roomId, Guid requestId, CancellationToken cancellationToken);
        GameOperation<OnlineResult<Room>> JoinByInviteAsync(InviteCredential credential, Guid requestId,
            CancellationToken cancellationToken);
    }

    /// <summary>权威端串行调用。邀请校验必须由服务在同一事务内完成。</summary>
    public static class RoomAdmission
    {
        public static OnlineError TryJoin(Room room, string playerId, bool invitationVerified = false)
        {
            if (string.IsNullOrWhiteSpace(playerId)) return OnlineError.Forbidden;
            if (room == null || room.State == RoomState.Closed) return OnlineError.NotFound;
            if (room.Contains(playerId)) return OnlineError.None;
            if (room.IsPrivate && !invitationVerified) return OnlineError.Forbidden;
            if (room.State != RoomState.Waiting) return OnlineError.AlreadyStarted;
            if (room.IsFull) return OnlineError.Full;
            return room.Join(playerId) ? OnlineError.None : OnlineError.Conflict;
        }
    }
}
