//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Text;
using System.Threading;
using System.Threading.Tasks;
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

        public bool IsValid => !string.IsNullOrEmpty(ServerHost) && ServerPort > 0 && ServerPort <= 65535;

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
        MatchmakingState State { get; }
        string Endpoint { get; set; }
        TimeSpan DefaultTimeout { get; set; }

        Task<MatchmakingResult> RequestMatchAsync(
            MatchmakingTicketRequest request,
            TimeSpan? timeout = null,
            CancellationToken cancellationToken = default);

        void Cancel();
    }

    /// <summary>
    /// 底层匹配传输适配委托接口，允许接入框架 <see cref="IHttpManager"/>、自定义网关或本地测试桩。
    /// </summary>
    public interface IMatchmakerTransport
    {
        Task<MatchmakingResult> ExchangeAsync(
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
        private CancellationTokenSource m_ActiveCts;
        private string m_Endpoint;
        private TimeSpan m_DefaultTimeout;

        public MatchmakingState State { get; private set; } = MatchmakingState.Idle;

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

        public async Task<MatchmakingResult> RequestMatchAsync(
            MatchmakingTicketRequest request,
            TimeSpan? timeout = null,
            CancellationToken cancellationToken = default)
        {
            if (request == null) throw new ArgumentNullException(nameof(request));
            if (string.IsNullOrEmpty(m_Endpoint))
            {
                State = MatchmakingState.Error;
                return MatchmakingResult.Failure("Matchmaker endpoint is not configured.");
            }
            if (string.IsNullOrEmpty(request.PlayerId))
            {
                State = MatchmakingState.Error;
                return MatchmakingResult.Failure("PlayerId is required.");
            }

            TimeSpan effectiveTimeout = timeout ?? m_DefaultTimeout;
            if (effectiveTimeout <= TimeSpan.Zero)
                throw new ArgumentOutOfRangeException(nameof(timeout));

            Cancel();
            using var linkedCts = CancellationTokenSource.CreateLinkedTokenSource(cancellationToken);
            linkedCts.CancelAfter(effectiveTimeout);
            m_ActiveCts = linkedCts;

            State = MatchmakingState.Requesting;
            try
            {
                State = MatchmakingState.Searching;
                MatchmakingResult result = await m_Transport.ExchangeAsync(m_Endpoint, request, linkedCts.Token).ConfigureAwait(false);
                if (result.IsCancelled || linkedCts.IsCancellationRequested)
                {
                    if (!cancellationToken.IsCancellationRequested && linkedCts.IsCancellationRequested)
                    {
                        State = MatchmakingState.Error;
                        return MatchmakingResult.Failure("Matchmaking timed out.");
                    }
                    State = MatchmakingState.Cancelled;
                    return MatchmakingResult.Cancelled();
                }

                if (result.IsSuccess && result.Assignment.IsValid)
                {
                    State = MatchmakingState.Found;
                    return result;
                }

                State = MatchmakingState.Error;
                return result.IsSuccess
                    ? MatchmakingResult.Failure("Matchmaker returned an invalid server assignment.")
                    : result;
            }
            catch (OperationCanceledException)
            {
                if (!cancellationToken.IsCancellationRequested && linkedCts.IsCancellationRequested)
                {
                    State = MatchmakingState.Error;
                    return MatchmakingResult.Failure("Matchmaking timed out.");
                }
                State = MatchmakingState.Cancelled;
                return MatchmakingResult.Cancelled();
            }
            catch (Exception ex)
            {
                State = MatchmakingState.Error;
                return MatchmakingResult.Failure(ex.Message);
            }
            finally
            {
                if (ReferenceEquals(m_ActiveCts, linkedCts))
                {
                    m_ActiveCts = null;
                }
            }
        }

        public void Cancel()
        {
            var cts = m_ActiveCts;
            m_ActiveCts = null;
            if (cts != null)
            {
                try { cts.Cancel(); }
                catch (ObjectDisposedException) { }
            }
            if (State == MatchmakingState.Requesting || State == MatchmakingState.Searching)
            {
                State = MatchmakingState.Cancelled;
            }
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

        public HttpMatchmakerTransport(IHttpManager http)
        {
            m_Http = http ?? throw new ArgumentNullException(nameof(http));
        }

        public async Task<MatchmakingResult> ExchangeAsync(
            string endpoint,
            MatchmakingTicketRequest request,
            CancellationToken cancellationToken)
        {
            cancellationToken.ThrowIfCancellationRequested();
            string body = BuildJsonPayload(request);
            var httpReq = HttpRequest.PostJson(endpoint, body);
            var tcs = new TaskCompletionSource<HttpResponse>(TaskCreationOptions.RunContinuationsAsynchronously);
            using (cancellationToken.Register(static state => ((TaskCompletionSource<HttpResponse>)state).TrySetCanceled(), tcs))
            {
                m_Http.Send(httpReq, response => tcs.TrySetResult(response));
                HttpResponse resp = await tcs.Task.ConfigureAwait(false);
                if (resp == null || !resp.IsSuccess)
                {
                    return MatchmakingResult.Failure(
                        resp == null ? "Empty HTTP response." : (string.IsNullOrEmpty(resp.Error) ? ("HTTP " + resp.StatusCode) : resp.Error));
                }

                string text = resp.Text ?? string.Empty;
                string host = ExtractJsonString(text, "serverHost") ?? ExtractJsonString(text, "host");
                int port = ExtractJsonInt(text, "serverPort", ExtractJsonInt(text, "port", 0));
                string ticketId = ExtractJsonString(text, "ticketId") ?? string.Empty;
                string matchId = ExtractJsonString(text, "matchId") ?? string.Empty;

                if (string.IsNullOrEmpty(host) || port <= 0 || port > 65535)
                {
                    return MatchmakingResult.Failure("Invalid assignment payload from matchmaker.");
                }
                return MatchmakingResult.Success(new MatchAssignment(ticketId, matchId, host, port));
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
