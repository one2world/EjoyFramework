//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Text;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Http;

namespace EjoyFramework.GamePlay.Matchmaking
{
    public enum MatchmakingState : byte
    {
        Idle = 0,
        Requesting = 1,
        Searching = 2,
        Found = 3,
        Cancelled = 4,
        Error = 5,
    }

    public sealed class MatchmakingTicketRequest
    {
        public string PlayerId { get; set; } = string.Empty;
        public string GameMode { get; set; } = string.Empty;
        public string Map { get; set; } = string.Empty;
        public string BuildId { get; set; } = string.Empty;
        public int TeamSize { get; set; } = 1;
        public Dictionary<string, string> PlayerAttributes { get; } = new Dictionary<string, string>(StringComparer.Ordinal);
        public Dictionary<string, string> GroupAttributes { get; } = new Dictionary<string, string>(StringComparer.Ordinal);
    }

    public readonly struct MatchAssignment
    {
        public string TicketId { get; }
        public string MatchId { get; }
        public string ServerHost { get; }
        public int ServerPort { get; }

        /// <summary>检查主机名非空、端口在有效范围内，不检查票据或服务器可达性。</summary>
        public bool HasValidServerEndpoint => !string.IsNullOrEmpty(ServerHost) && ServerPort > 0 && ServerPort <= 65535;

        [Obsolete("Use HasValidServerEndpoint.")]
        public bool IsValid => HasValidServerEndpoint;

        public MatchAssignment(string ticketId, string matchId, string serverHost, int serverPort)
        {
            TicketId = ticketId ?? string.Empty;
            MatchId = matchId ?? string.Empty;
            ServerHost = serverHost ?? string.Empty;
            ServerPort = serverPort;
        }
    }

    public readonly struct MatchmakingResult
    {
        public bool IsSuccess { get; }
        public bool IsCancelled { get; }
        public MatchAssignment Assignment { get; }
        public string ErrorMessage { get; }

        private MatchmakingResult(bool success, bool cancelled, MatchAssignment assignment, string error)
        {
            IsSuccess = success;
            IsCancelled = cancelled;
            Assignment = assignment;
            ErrorMessage = error ?? string.Empty;
        }

        public static MatchmakingResult Success(MatchAssignment assignment)
            => new MatchmakingResult(true, false, assignment, string.Empty);

        public static MatchmakingResult Cancelled()
            => new MatchmakingResult(false, true, default, "Matchmaking cancelled.");

        public static MatchmakingResult Failure(string errorMessage)
            => new MatchmakingResult(false, false, default, string.IsNullOrEmpty(errorMessage) ? "Matchmaking failed." : errorMessage);
    }

    /// <summary>
    /// 可配置端点、超时与取消令牌的轻量匹配客户端抽象（对齐 NET10）。
    /// </summary>
    public interface IMatchmakerClient
    {
        /// <summary>最近一次有效请求的状态。新请求替换旧请求，旧请求的完成不会改变此状态。</summary>
        MatchmakingState State { get; }
        string Endpoint { get; set; }
        TimeSpan DefaultTimeout { get; set; }

        GameOperation<MatchmakingResult> RequestMatchAsync(
            MatchmakingTicketRequest request,
            TimeSpan? timeout = null,
            CancellationToken cancellationToken = default);

        /// <summary>取消当前请求。显式取消和调用方取消均返回 Cancelled，只有超时返回超时错误。</summary>
        void Cancel();
    }

    /// <summary>
    /// 底层匹配传输适配委托接口，允许接入框架 <see cref="IHttpManager"/>、自定义网关或本地测试桩。
    /// </summary>
    public interface IMatchmakerTransport
    {
        /// <summary>收到取消信号后应及时结束任务。客户端会等待传输结束，并丢弃过期结果。</summary>
        GameOperation<MatchmakingResult> ExchangeAsync(
            string endpoint,
            MatchmakingTicketRequest request,
            CancellationToken cancellationToken);
    }

    /// <summary>
    /// 通用可配置匹配客户端实现：统一管理状态机、请求互斥、超时与取消令牌合并。
    /// </summary>
    public sealed class MatchmakerClient : IMatchmakerClient, IDisposable
    {
        private readonly IMatchmakerTransport m_Transport;
        private readonly object m_StateLock = new object();
        private PendingRequest m_ActiveRequest;
        private MatchmakingState m_State = MatchmakingState.Idle;
        private string m_Endpoint;
        private TimeSpan m_DefaultTimeout;

        private enum RequestCancellationReason { Explicit, Caller, Timeout, Superseded }

        private sealed class PendingRequest : IDisposable
        {
            private readonly CancellationTokenSource m_TransportCancellation = new CancellationTokenSource();
            private int m_ReferenceCount = 1;
            public CancellationToken Token => m_TransportCancellation.Token;
            public RequestCancellationReason Reason { get; private set; }

            // 在锁内确定唯一的取消原因。锁外通知 transport，允许回调同步完成请求或发起新请求。
            public void BeginCancellation(RequestCancellationReason reason)
            {
                Reason = reason;
                Interlocked.Increment(ref m_ReferenceCount);
            }

            public void SignalCancellation()
            {
                try { m_TransportCancellation.Cancel(); }
                catch (AggregateException ex)
                {
                    EjoyFramework.Core.FrameworkLog.Error("Matchmaker cancellation callback failed: {0}", ex);
                }
                finally { Release(); }
            }

            // 请求和取消通知都结束后才能释放 CTS，避免 Cancel 与 Dispose 并发。
            public void Dispose() => Release();

            private void Release()
            {
                if (Interlocked.Decrement(ref m_ReferenceCount) == 0) m_TransportCancellation.Dispose();
            }
        }

        public MatchmakingState State { get { lock (m_StateLock) return m_State; } }

        public string Endpoint
        {
            get => m_Endpoint;
            set => m_Endpoint = value?.Trim() ?? string.Empty;
        }

        public TimeSpan DefaultTimeout
        {
            get => m_DefaultTimeout;
            set
            {
                if (value <= TimeSpan.Zero) throw new ArgumentOutOfRangeException(nameof(value));
                m_DefaultTimeout = value;
            }
        }

        public MatchmakerClient(string endpoint, IMatchmakerTransport transport, TimeSpan? defaultTimeout = null)
        {
            m_Transport = transport ?? throw new ArgumentNullException(nameof(transport));
            Endpoint = endpoint;
            DefaultTimeout = defaultTimeout ?? TimeSpan.FromSeconds(15);
        }

        public async GameOperation<MatchmakingResult> RequestMatchAsync(
            MatchmakingTicketRequest request,
            TimeSpan? timeout = null,
            CancellationToken cancellationToken = default)
        {
            if (request == null) throw new ArgumentNullException(nameof(request));
            string endpoint = Endpoint;
            if (string.IsNullOrEmpty(endpoint)) return Reject("Matchmaker endpoint is not configured.");
            if (string.IsNullOrEmpty(request.PlayerId)) return Reject("PlayerId is required.");

            TimeSpan effectiveTimeout = timeout ?? DefaultTimeout;
            if (effectiveTimeout <= TimeSpan.Zero) throw new ArgumentOutOfRangeException(nameof(timeout));

            using var deadline = new CancellationTokenSource(effectiveTimeout);
            using var current = new PendingRequest();
            PendingRequest previous;
            lock (m_StateLock)
            {
                previous = m_ActiveRequest;
                previous?.BeginCancellation(RequestCancellationReason.Superseded);
                m_ActiveRequest = current;
                m_State = MatchmakingState.Requesting;
            }

            using var callerRegistration = cancellationToken.Register(() => CancelRequest(current, RequestCancellationReason.Caller));
            using var timeoutRegistration = deadline.Token.Register(() => CancelRequest(current, RequestCancellationReason.Timeout));
            previous?.SignalCancellation();

            lock (m_StateLock)
            {
                if (m_ActiveRequest != current) return CreateCancellationResult(current);
                m_State = MatchmakingState.Searching;
            }

            MatchmakingResult result;
            try
            {
                result = await m_Transport.ExchangeAsync(endpoint, request, current.Token).ConfigureAwait(false);
                if (result.IsSuccess && !result.Assignment.HasValidServerEndpoint)
                    result = MatchmakingResult.Failure("Matchmaker returned an invalid server assignment.");
            }
            catch (OperationCanceledException)
            {
                result = MatchmakingResult.Cancelled();
            }
            catch (Exception ex)
            {
                result = MatchmakingResult.Failure(ex.Message);
            }

            // 结果、异常和取消共用同一个提交点，身份检查和状态提交不可分割。
            lock (m_StateLock)
            {
                if (m_ActiveRequest != current) return CreateCancellationResult(current);
                m_ActiveRequest = null;
                m_State = result.IsSuccess ? MatchmakingState.Found
                    : result.IsCancelled ? MatchmakingState.Cancelled : MatchmakingState.Error;
                return result;
            }
        }

        private MatchmakingResult Reject(string error)
        {
            lock (m_StateLock)
            {
                if (m_ActiveRequest == null) m_State = MatchmakingState.Error;
            }
            return MatchmakingResult.Failure(error);
        }

        private static MatchmakingResult CreateCancellationResult(PendingRequest request)
            => request.Reason == RequestCancellationReason.Timeout
                ? MatchmakingResult.Failure("Matchmaking timed out.")
                : MatchmakingResult.Cancelled();

        public void Cancel() => CancelRequest(null, RequestCancellationReason.Explicit);

        private void CancelRequest(PendingRequest expected, RequestCancellationReason reason)
        {
            PendingRequest current;
            lock (m_StateLock)
            {
                current = m_ActiveRequest;
                if (current == null || (expected != null && current != expected)) return;
                current.BeginCancellation(reason);
                m_ActiveRequest = null;
                m_State = reason == RequestCancellationReason.Timeout ? MatchmakingState.Error : MatchmakingState.Cancelled;
            }
            current.SignalCancellation();
        }

        public void Dispose() => Cancel();
    }

    /// <summary>
    /// 基于框架 <see cref="IHttpManager"/> 的零反射 JSON 匹配传输实现（兼容 IL2CPP / WebGL）。
    /// 期望服务端返回包含 <c>"host"</c>（或 <c>"serverHost"</c>）与 <c>"port"</c>（或 <c>"serverPort"</c>）字段的 JSON 响应。
    /// </summary>
    public sealed class HttpMatchmakerTransport : IMatchmakerTransport
    {
        private readonly IHttpManager m_Http;
        private readonly string m_Token;
        private readonly string m_Endpoint;
        private readonly CancellationToken m_Session;

        public HttpMatchmakerTransport(IHttpManager http)
        {
            m_Http = http ?? throw new ArgumentNullException(nameof(http));
        }

        /// <summary>Enable the Framework queue protocol. Use a dedicated transport per signed-in session.</summary>
        public HttpMatchmakerTransport(IHttpManager http, string sessionToken, string endpoint, CancellationToken session = default) : this(http)
        {
            if (string.IsNullOrWhiteSpace(sessionToken) || sessionToken.Contains("\r") || sessionToken.Contains("\n"))
                throw new ArgumentException(nameof(sessionToken));
            if (string.IsNullOrWhiteSpace(endpoint)) throw new ArgumentException(nameof(endpoint));
            m_Token = sessionToken;
            m_Endpoint = endpoint;
            m_Session = session;
        }

        public async GameOperation<MatchmakingResult> ExchangeAsync(
            string endpoint,
            MatchmakingTicketRequest request,
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            using var linked = m_Session.CanBeCanceled
                ? CancellationTokenSource.CreateLinkedTokenSource(cancellationToken, m_Session) : null;
            if (linked != null) cancellationToken = linked.Token;
            string body = BuildJsonPayload(request);
            Guid search = default;
            if (m_Token != null && (!request.GroupAttributes.TryGetValue("searchId", out string value) ||
                !Guid.TryParse(value, out search) || search == Guid.Empty))
                return MatchmakingResult.Failure("A non-empty searchId is required.");

            while (true)
            {
                var response = await PostAsync(endpoint, body, cancellationToken);
                cancellationToken.ThrowIfCancellationRequested();
                if (response == null || !response.IsSuccess)
                    return MatchmakingResult.Failure(response == null ? "Empty HTTP response." :
                        string.IsNullOrEmpty(response.Error) ? "HTTP " + response.StatusCode : response.Error);

                string text = response.Text;
                if (m_Token != null)
                {
                    string error = ExtractJsonString(text, "error");
                    if (error != "None") return MatchmakingResult.Failure(error ?? "Missing match status.");
                    if (ExtractJsonString(text, "searchId") != search.ToString("N"))
                        return MatchmakingResult.Failure("Unexpected search identifier.");
                    string status = ExtractJsonString(text, "status");
                    if (status == "Queued")
                    {
                        body = Control("Current", search);
                        await GameOperation.Delay(500, cancellationToken);
                        continue;
                    }
                    if (status == "Cancelled") return MatchmakingResult.Cancelled();
                    if (status != "Assigned" && status != "Playing")
                        return MatchmakingResult.Failure(status ?? "Invalid match status.");
                }
                string host = ExtractJsonString(text, "serverHost") ?? ExtractJsonString(text, "host");
                int port = ExtractJsonInt(text, "serverPort", ExtractJsonInt(text, "port", 0));
                string ticketId = ExtractJsonString(text, "ticketId") ?? string.Empty;
                string matchId = ExtractJsonString(text, "matchId") ?? string.Empty;
                if (string.IsNullOrEmpty(host) || port <= 0 || port > 65535 ||
                    (m_Token != null && (ticketId.Length == 0 || matchId.Length == 0)))
                    return MatchmakingResult.Failure("Invalid assignment payload from matchmaker.");
                return MatchmakingResult.Success(new MatchAssignment(ticketId, matchId, host, port));
            }
        }

        /// <summary>Explicit leader operation. Cancelling a local wait never cancels other participants.</summary>
        public async GameOperation<bool> CancelSearchAsync(string endpoint, Guid searchId, CancellationToken token = default)
        {
            if (m_Token == null || searchId == Guid.Empty) throw new InvalidOperationException("Missing session or search.");
            using var linked = CancellationTokenSource.CreateLinkedTokenSource(token, m_Session);
            var response = await PostAsync(endpoint, Control("Cancel", searchId), linked.Token);
            return response?.IsSuccess == true && ExtractJsonString(response.Text, "status") == "Cancelled"
                && ExtractJsonString(response.Text, "searchId") == searchId.ToString("N");
        }

        private static string Control(string action, Guid id) =>
            "{\"action\":\"" + action + "\",\"searchId\":\"" + id.ToString("N") + "\"}";

        private async SingleUseOperation<HttpResponse> PostAsync(string endpoint, string body, CancellationToken token)
        {
            token.ThrowIfCancellationRequested();
            var request = HttpRequest.PostJson(endpoint, body);
            if (m_Token != null)
            {
                if (endpoint != m_Endpoint || !Uri.TryCreate(endpoint, UriKind.Absolute, out var uri) || uri.UserInfo.Length != 0 ||
                    !(uri.Scheme == "https" || (uri.Scheme == "http" && uri.IsLoopback)))
                    throw new ArgumentException("Expected HTTPS or loopback HTTP.", nameof(endpoint));
                request.DisableRedirects = true;
                request.SetHeader("Authorization", "Bearer " + m_Token);
            }
            var completion = SingleUseSource<HttpResponse>.Rent(deferContinuations: true);
            try
            {
                using var registration = token.Register(() => completion.TrySetCanceled(token));
                if (!completion.Operation.IsCompleted)
                    m_Http.Send(request, response => completion.TrySetResult(response));
                return await completion.Operation;
            }
            catch
            {
                completion.TryAbandon();
                throw;
            }
        }

        private static string BuildJsonPayload(MatchmakingTicketRequest req)
        {
            var sb = new StringBuilder(256);
            sb.Append("{\"playerId\":\""); AppendEscaped(sb, req.PlayerId);
            sb.Append("\",\"gameMode\":\""); AppendEscaped(sb, req.GameMode);
            sb.Append("\",\"map\":\""); AppendEscaped(sb, req.Map);
            sb.Append("\",\"buildId\":\""); AppendEscaped(sb, req.BuildId);
            sb.Append("\",\"teamSize\":"); sb.Append(req.TeamSize);
            sb.Append(",\"playerAttributes\":"); AppendMap(sb, req.PlayerAttributes);
            sb.Append(",\"groupAttributes\":"); AppendMap(sb, req.GroupAttributes);
            sb.Append('}');
            return sb.ToString();
        }

        private static void AppendMap(StringBuilder sb, Dictionary<string, string> map)
        {
            sb.Append('{');
            bool first = true;
            foreach (var kv in map)
            {
                if (string.IsNullOrEmpty(kv.Key)) continue;
                if (!first) sb.Append(',');
                first = false;
                sb.Append('"'); AppendEscaped(sb, kv.Key); sb.Append("\":\"");
                AppendEscaped(sb, kv.Value ?? string.Empty); sb.Append('"');
            }
            sb.Append('}');
        }

        private static void AppendEscaped(StringBuilder sb, string s)
        {
            if (string.IsNullOrEmpty(s)) return;
            for (int i = 0; i < s.Length; i++)
            {
                char c = s[i];
                switch (c)
                {
                    case '"': sb.Append("\\\""); break;
                    case '\\': sb.Append("\\\\"); break;
                    case '\b': sb.Append("\\b"); break;
                    case '\f': sb.Append("\\f"); break;
                    case '\n': sb.Append("\\n"); break;
                    case '\r': sb.Append("\\r"); break;
                    case '\t': sb.Append("\\t"); break;
                    default:
                        if (c < 0x20) sb.Append("\\u").Append(((int)c).ToString("X4"));
                        else sb.Append(c);
                        break;
                }
            }
        }

        internal static string ExtractJsonString(string json, string key)
        {
            if (string.IsNullOrEmpty(json)) return null;
            string token = "\"" + key + "\"";
            int idx = json.IndexOf(token, StringComparison.OrdinalIgnoreCase);
            if (idx < 0) return null;
            int colon = json.IndexOf(':', idx + token.Length);
            if (colon < 0) return null;
            int q1 = colon + 1;
            while (q1 < json.Length && char.IsWhiteSpace(json[q1])) q1++;
            if (q1 >= json.Length || json[q1] != '"') return null;
            var sb = new StringBuilder();
            for (int i = q1 + 1; i < json.Length; i++)
            {
                char c = json[i];
                if (c == '\\' && i + 1 < json.Length)
                {
                    sb.Append(json[++i]);
                    continue;
                }
                if (c == '"') return sb.ToString();
                sb.Append(c);
            }
            return null;
        }

        internal static int ExtractJsonInt(string json, string key, int fallback)
        {
            if (string.IsNullOrEmpty(json)) return fallback;
            string token = "\"" + key + "\"";
            int idx = json.IndexOf(token, StringComparison.OrdinalIgnoreCase);
            if (idx < 0) return fallback;
            int colon = json.IndexOf(':', idx + token.Length);
            if (colon < 0) return fallback;
            int pos = colon + 1;
            while (pos < json.Length && (json[pos] == ' ' || json[pos] == '\t' || json[pos] == '"')) pos++;
            int start = pos;
            while (pos < json.Length && char.IsDigit(json[pos])) pos++;
            if (pos > start && int.TryParse(json.AsSpan(start, pos - start), out int val))
            {
                return val;
            }
            return fallback;
        }
    }
}
