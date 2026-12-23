//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Threading;
using System.Threading.Tasks;
using EjoyFramework.Core.Http;
using UnityEngine;

namespace EjoyFramework.GamePlay.Matchmaking
{
    /// <summary>
    /// One authenticated account, one subscription per roster kind. Call Poll on the Unity thread
    /// at a fixed interval while connected. Dispose before switching accounts.
    /// </summary>
    public sealed class HttpRosterService : IRosterService, IDisposable
    {
        private readonly IHttpClient m_Http;
        private readonly string m_BaseUrl;
        private readonly string m_Authorization;
        private readonly Subscription[] m_Subscriptions = new Subscription[2];
        private readonly CancellationTokenSource m_Lifetime = new CancellationTokenSource();
        private bool m_Disposed;
        public string PlayerId { get; }
        public event Action<RosterKind, string, OnlineError> SyncFailed;

        public HttpRosterService(IHttpClient http, string baseUrl, string playerId, string token)
        {
            m_Http = http ?? throw new ArgumentNullException(nameof(http));
            if (!Uri.TryCreate(baseUrl, UriKind.Absolute, out var uri) || uri.UserInfo.Length != 0 ||
                uri.Query.Length != 0 || uri.Fragment.Length != 0 ||
                !(uri.Scheme == "https" || (uri.Scheme == "http" && uri.IsLoopback)))
                throw new ArgumentException("Expected HTTPS or loopback HTTP.", nameof(baseUrl));
            if (string.IsNullOrWhiteSpace(playerId)) throw new ArgumentException(nameof(playerId));
            if (string.IsNullOrWhiteSpace(token) || token.Contains("\r") || token.Contains("\n"))
                throw new ArgumentException(nameof(token));
            PlayerId = playerId;
            m_Authorization = "Bearer " + token;
            m_BaseUrl = uri.AbsoluteUri.TrimEnd('/');
        }

        public IDisposable Subscribe(RosterKind kind, string id, Action<RosterSnapshot> receive)
        {
            EnsureActive();
            if (string.IsNullOrWhiteSpace(id)) throw new ArgumentException(nameof(id));
            if (receive == null) throw new ArgumentNullException(nameof(receive));
            if (m_Subscriptions[(int)kind] != null) throw new InvalidOperationException("Already subscribed.");
            var subscription = new Subscription(this, kind, id, receive);
            m_Subscriptions[(int)kind] = subscription;
            _ = subscription.PollAsync();
            return subscription;
        }

        public void Poll()
        {
            EnsureActive();
            foreach (var subscription in m_Subscriptions)
                if (subscription != null) _ = subscription.PollAsync();
        }

        public Task<OnlineResult<RosterSnapshot>> CreateAsync(RosterKind kind, int capacity, Guid requestId,
            CancellationToken token = default) => ReadAsync(new Command(kind, "Create", null, requestId)
                { capacity = capacity }, token);

        public Task<OnlineResult<RosterSnapshot>> SyncAsync(RosterKind kind, string id = null,
            CancellationToken token = default) => ReadAsync(new Command(kind, "Sync", id, Guid.Empty), token);

        private async Task<OnlineResult<RosterSnapshot>> ReadAsync(Command command, CancellationToken token)
        {
            var reply = await SendAsync(command, token);
            if (reply.Error != OnlineError.None) return new OnlineResult<RosterSnapshot>(reply.Error);
            return reply.Snapshot == null ? new OnlineResult<RosterSnapshot>(OnlineError.Unavailable)
                : new OnlineResult<RosterSnapshot>(reply.Snapshot);
        }

        public async Task<OnlineError> ExecuteAsync(RosterKind kind, string id, RosterAction action,
            string targetPlayerId, long expectedRevision, Guid requestId, CancellationToken cancellationToken)
        {
            var command = new Command(kind, action.ToString(), id, requestId)
                { target = targetPlayerId, revision = expectedRevision };
            return (await SendAsync(command, cancellationToken)).Error;
        }

        public async Task<OnlineError> MoveAsync(string roomId, int seat, long revision, Guid requestId,
            CancellationToken token = default) =>
            (await SendAsync(new Command(RosterKind.Room, "Move", roomId, requestId)
                { seat = seat, revision = revision }, token)).Error;

        private async Task<(OnlineError Error, RosterSnapshot Snapshot)> SendAsync(Command command, CancellationToken token)
        {
            EnsureActive();
            var request = HttpRequest.PostJson(m_BaseUrl + "/roster", JsonUtility.ToJson(command))
                .SetHeader("Authorization", m_Authorization);
            request.DisableRedirects = true;
            request.TimeoutSeconds = 5;
            var completion = new TaskCompletionSource<HttpResponse>(TaskCreationOptions.RunContinuationsAsynchronously);
            using var lifetime = m_Lifetime.Token.Register(() => completion.TrySetResult(null));
            using var caller = token.Register(() => completion.TrySetResult(null));
            if (!completion.Task.IsCompleted) m_Http.Send(request, response => completion.TrySetResult(response));
            var response = await completion.Task;
            if (m_Disposed || token.IsCancellationRequested) return (OnlineError.Cancelled, null);
            if (response == null || !response.IsSuccess)
                return (response?.IsTimeout == true ? OnlineError.Timeout :
                    response?.StatusCode == 401 ? OnlineError.Forbidden : OnlineError.Unavailable, null);

            try
            {
                var reply = JsonUtility.FromJson<Reply>(response.Text);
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
                return (error, new RosterSnapshot(kind, data.id, data.revision, data.ownerId, slots, state));
            }
            catch (ArgumentException) { return (OnlineError.Unavailable, null); }
        }

        private void EnsureActive()
        {
            if (m_Disposed) throw new ObjectDisposedException(nameof(HttpRosterService));
        }

        public void Dispose()
        {
            if (m_Disposed) return;
            m_Disposed = true;
            foreach (var subscription in m_Subscriptions) subscription?.Dispose();
            m_Lifetime.Cancel();
            m_Lifetime.Dispose();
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

            internal async Task PollAsync()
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
            public string kind, action, id, requestId, target;
            public long revision = -1;
            public int capacity, seat = -1;

            public Command(RosterKind kind, string action, string id, Guid requestId)
            {
                this.kind = kind.ToString();
                this.action = action;
                this.id = id;
                this.requestId = requestId.ToString();
            }
        }

#pragma warning disable CS0649 // Wire fields populated by JsonUtility.
        [Serializable] private sealed class Reply { public string error; public Snapshot snapshot; }
        [Serializable] private sealed class Snapshot
        {
            public string kind, id, ownerId, state;
            public long revision;
            public Slot[] slots;
        }
        [Serializable] private struct Slot { public int index; public string playerId; public bool isReady; }
#pragma warning restore CS0649
    }
}
