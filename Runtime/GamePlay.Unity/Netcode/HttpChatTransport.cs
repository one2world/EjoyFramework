using System;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.GamePlay.Chat;
using EjoyFramework.GamePlay.Matchmaking;

namespace EjoyFramework.GamePlay.Online
{
    public enum ChatAudience { Direct, Group }

    /// <summary>Poll chat history separately from gameplay notifications. Connect and poll on the Unity thread.</summary>
    public sealed class HttpChatTransport : IChatTransport, IDisposable
    {
        private readonly OnlineSession m_Session;
        private CancellationTokenSource m_Connection;
        private readonly ChatAudience m_Audience;
        private bool m_Polling;
        public long Cursor { get; private set; }
        public bool IsConnected => m_Connection != null && !m_Session.IsDisposed;
        public event Action<ChatMessage> OnReceived;
        public event Action<OnlineError> SendFailed;

        public HttpChatTransport(OnlineSession session, ChatAudience audience, long cursor = 0)
        {
            m_Session = session ?? throw new ArgumentNullException(nameof(session));
            m_Audience = audience;
            Cursor = cursor;
        }

        public void Connect() => m_Connection ??= new CancellationTokenSource();

        public void Disconnect()
        {
            var connection = m_Connection;
            m_Connection = null;
            connection?.Cancel();
            connection?.Dispose();
        }

        public void Dispose()
        {
            Disconnect();
            OnReceived = null;
            SendFailed = null;
        }

        public void Send(string channelId, string text) =>
            SendCore(channelId, text).Forget();

        private async GameOperation SendCore(string channelId, string text)
        {
            var result = await SendAsync(channelId, text, Guid.NewGuid());
            if (result != OnlineError.None && result != OnlineError.Cancelled) SendFailed?.Invoke(result);
        }

        public async GameOperation<OnlineError> SendAsync(string channelId, string text, Guid requestId, CancellationToken token = default)
        {
            if (!IsConnected) return OnlineError.Unavailable;
            using var linked = CancellationTokenSource.CreateLinkedTokenSource(m_Connection.Token, token);
            var reply = await m_Session.CallAsync<ServiceReply>(OnlineEndpoint.Messages, new Command
                { action = "Send", target = channelId, channel = m_Audience.ToString(), text = text,
                    requestId = requestId.ToString() }, linked.Token);
            return linked.IsCancellationRequested ? OnlineError.Cancelled : reply.Error;
        }

        public async GameOperation<OnlineError> PollAsync(CancellationToken token = default)
        {
            if (!IsConnected) return OnlineError.Unavailable;
            if (m_Polling) return OnlineError.Conflict;
            using var linked = CancellationTokenSource.CreateLinkedTokenSource(m_Connection.Token, token);
            m_Polling = true;
            try
            {
                var response = await m_Session.PostAsync(OnlineEndpoint.Messages, new Command
                    { action = "History", after = Cursor, requestId = Guid.Empty.ToString() }, linked.Token);
                if (response.Error != OnlineError.None) return response.Error;
                var batch = OnlineSession.Decode<Batch>(response.Value);
                if (batch?.items == null) return OnlineError.Unavailable;
                foreach (var item in batch.items)
                {
                    if (linked.IsCancellationRequested || m_Session.IsDisposed) return OnlineError.Cancelled;
                    if (item.sequence <= Cursor) continue;
                    var msg = OnlineSession.Decode<Message>(item.value);
                    if (msg == null) return OnlineError.Unavailable;
                    if (item.channel == m_Audience.ToString())
                        OnReceived?.Invoke(new ChatMessage(msg.id, msg.channelId, msg.senderId, msg.senderName, msg.text, msg.epochMs));
                    Cursor = item.sequence;
                }
                return OnlineError.None;
            }
            finally { m_Polling = false; }
        }

        [Serializable] private sealed class Command { public string action, requestId, target, channel, text; public long after; }
#pragma warning disable CS0649
        [Serializable] private sealed class Batch { public Notice[] items; }
        [Serializable] private sealed class Notice { public string value, channel; public long sequence; }
        [Serializable] private sealed class Message { public string id, channelId, senderId, senderName, text; public long epochMs; }
#pragma warning restore CS0649
    }
}
