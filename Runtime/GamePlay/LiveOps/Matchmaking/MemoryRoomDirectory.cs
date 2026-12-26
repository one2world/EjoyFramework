//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Security.Cryptography;
using System.Text;
using System.Threading;
using EjoyFramework.Core.Scheduling;

namespace EjoyFramework.GamePlay.Matchmaking
{
    /// <summary>
    /// 单线程、单账号的本地目录适配器。多个客户端共享 MemoryMatchmakingBackend。
    /// 请求记录仅在该实例生命周期内有效，房间对象沿用内存后端的共享引用语义。
    /// </summary>
    public sealed class MemoryRoomDirectory : IRoomDirectory
    {
        private readonly MemoryMatchmakingBackend m_Backend;
        private readonly string m_PlayerId;
        private readonly Func<InviteCredential, string, OnlineResult<string>> m_Resolve;
        private readonly Func<Room, IReadOnlyDictionary<string, string>, bool> m_Matches;
        private readonly Dictionary<Guid, (object Key, OnlineResult<Room> Result)> m_Requests = new();

        public MemoryRoomDirectory(MemoryMatchmakingBackend backend, string playerId,
            Func<InviteCredential, string, OnlineResult<string>> resolveInvitation = null,
            Func<Room, IReadOnlyDictionary<string, string>, bool> matches = null)
        {
            m_Backend = backend ?? throw new ArgumentNullException(nameof(backend));
            if (string.IsNullOrWhiteSpace(playerId)) throw new ArgumentException(nameof(playerId));
            m_PlayerId = playerId;
            m_Resolve = resolveInvitation;
            m_Matches = matches;
        }

        public GameOperation<OnlineResult<RoomPage>> QueryAsync(RoomQuery query, CancellationToken cancellationToken)
            => GameOperation.FromResult(cancellationToken.IsCancellationRequested
                ? new OnlineResult<RoomPage>(OnlineError.Cancelled)
                : new OnlineResult<RoomPage>(RoomPage.Select(m_Backend.AllRooms, query, m_Matches)));

        public GameOperation<OnlineResult<Room>> CreateAsync(string name, int capacity, bool isPrivate,
            Guid requestId, CancellationToken cancellationToken)
            => Execute(requestId, (name, capacity, isPrivate), cancellationToken, () =>
            {
                Room created = null;
                m_Backend.CreateRoom(name, capacity, m_PlayerId, isPrivate, room => created = room);
                return new OnlineResult<Room>(created);
            });

        public GameOperation<OnlineResult<Room>> JoinAsync(string roomId, Guid requestId, CancellationToken cancellationToken)
            => Execute(requestId, roomId, cancellationToken, () => Join(roomId, false));

        public GameOperation<OnlineResult<Room>> JoinByInviteAsync(InviteCredential credential, Guid requestId,
            CancellationToken cancellationToken)
            => Execute(requestId, GetInviteKey(credential), cancellationToken, () =>
            {
                if (m_Resolve == null) return new OnlineResult<Room>(OnlineError.InvalidCredential);
                var resolved = m_Resolve(credential, m_PlayerId);
                return resolved.Error == OnlineError.None
                    ? Join(resolved.Value, true) : new OnlineResult<Room>(resolved.Error);
            });

        private static (string, string) GetInviteKey(InviteCredential credential)
        {
            if (credential == null) throw new ArgumentNullException(nameof(credential));
            using var hash = SHA256.Create();
            return ("invite", Convert.ToBase64String(hash.ComputeHash(Encoding.UTF8.GetBytes(credential.GetToken()))));
        }

        private OnlineResult<Room> Join(string id, bool invited)
        {
            foreach (var room in m_Backend.AllRooms)
            {
                if (room.Id != id) continue;
                var error = RoomAdmission.TryJoin(room, m_PlayerId, invited);
                return error == OnlineError.None ? new OnlineResult<Room>(room) : new OnlineResult<Room>(error);
            }
            return new OnlineResult<Room>(OnlineError.NotFound);
        }

        private GameOperation<OnlineResult<Room>> Execute(Guid id, object key, CancellationToken token,
            Func<OnlineResult<Room>> execute)
        {
            if (id == Guid.Empty) throw new ArgumentException(nameof(id));
            if (token.IsCancellationRequested) return GameOperation.FromResult(new OnlineResult<Room>(OnlineError.Cancelled));
            if (m_Requests.TryGetValue(id, out var prior))
                return GameOperation.FromResult(Equals(prior.Key, key) ? prior.Result : new OnlineResult<Room>(OnlineError.Conflict));

            // Room.OnChanged 可以同步重入，执行前先占用请求键。
            m_Requests.Add(id, (key, new OnlineResult<Room>(OnlineError.Conflict)));
            try
            {
                var result = execute();
                if (result.Error == OnlineError.Timeout || result.Error == OnlineError.Unavailable ||
                    result.Error == OnlineError.Cancelled) m_Requests.Remove(id);
                else m_Requests[id] = (key, result);
                return GameOperation.FromResult(result);
            }
            catch
            {
                m_Requests.Remove(id);
                throw;
            }
        }
    }
}
