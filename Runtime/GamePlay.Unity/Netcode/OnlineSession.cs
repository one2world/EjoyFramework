//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Http;
using EjoyFramework.GamePlay.Matchmaking;
using UnityEngine;

namespace EjoyFramework.GamePlay.Online
{
    public enum OnlineEndpoint { Roster, Social, Messages, Match, Live, Assets, Datagram }

    /// <summary>Owns one authenticated device. All endpoints share the same origin and cancellation lifetime.</summary>
    public sealed partial class OnlineSession : IDisposable
    {
        private readonly IHttpClient m_Http;
        private readonly string m_BaseUrl;
        private readonly string m_Token;
        private readonly CancellationTokenSource m_Lifetime = new CancellationTokenSource();
        public string PlayerId { get; }
        public bool IsDisposed { get; private set; }
        public string MatchEndpoint => m_BaseUrl + "/match";

        public OnlineSession(IHttpClient http, string baseUrl, string playerId, string token)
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
            m_Token = token;
            m_BaseUrl = uri.AbsoluteUri.TrimEnd('/');
        }

        public static async GameOperation<OnlineResult<OnlineSession>> LoginAsync(IHttpClient http, string baseUrl,
            string credential, string device, CancellationToken token = default)
        {
            if (string.IsNullOrWhiteSpace(device)) throw new ArgumentException(nameof(device));
            using var exchange = new OnlineSession(http, baseUrl, "login", credential);
            var result = await exchange.SendAsync("session", new SessionRequest { action = "Login", device = device }, token);
            if (result.Error != OnlineError.None) return new OnlineResult<OnlineSession>(result.Error);
            try
            {
                var reply = JsonUtility.FromJson<SessionResponse>(result.Value);
                if (reply != null && reply.error == "None")
                    return new OnlineResult<OnlineSession>(new OnlineSession(http, baseUrl, reply.playerId, reply.token));
                if (reply != null && Enum.TryParse(reply.error, out OnlineError error) && error != OnlineError.None)
                    return new OnlineResult<OnlineSession>(error);
            }
            catch (ArgumentException) { }
            return new OnlineResult<OnlineSession>(OnlineError.Unavailable);
        }

        public HttpMatchmakerTransport CreateMatchTransport(IHttpManager http)
        {
            if (IsDisposed) throw new ObjectDisposedException(nameof(OnlineSession));
            return new HttpMatchmakerTransport(http, m_Token, MatchEndpoint, m_Lifetime.Token);
        }

        /// <summary>Returns the JSON body. Inspect the domain error in the response after transport success.</summary>
        public GameOperation<OnlineResult<string>> PostAsync(OnlineEndpoint endpoint, object command,
            CancellationToken token = default)
        {
            string route = endpoint switch
            {
                OnlineEndpoint.Social => "social",
                OnlineEndpoint.Messages => "messages",
                OnlineEndpoint.Roster => "roster",
                OnlineEndpoint.Assets => "assets",
                OnlineEndpoint.Datagram => "datagram",
                OnlineEndpoint.Live => "live",
                OnlineEndpoint.Match => "match",
                _ => throw new ArgumentOutOfRangeException(nameof(endpoint))
            };
            return SendAsync(route, command, token);
        }

        private async GameOperation<OnlineResult<string>> SendAsync(string route, object command, CancellationToken token)
        {
            if (IsDisposed) throw new ObjectDisposedException(nameof(OnlineSession));
            if (command == null) throw new ArgumentNullException(nameof(command));
            var request = HttpRequest.PostJson(m_BaseUrl + "/" + route, JsonUtility.ToJson(command))
                .SetHeader("Authorization", "Bearer " + m_Token);
            request.DisableRedirects = true;
            request.TimeoutSeconds = 5;
            var operations = m_Http as IHttpOperations;
            long id = 0;
            HttpResponse response;
            var completion = SingleUseSource<HttpResponse>.Rent(deferContinuations: true);
            try
            {
                using var lifetime = m_Lifetime.Token.Register(() => completion.TrySetResult(null));
                using var caller = token.Register(() => completion.TrySetResult(null));
                if (!completion.Operation.IsCompleted)
                {
                    if (operations != null) id = operations.BeginSend(request, reply => completion.TrySetResult(reply), route);
                    else m_Http.Send(request, reply => completion.TrySetResult(reply));
                }
                response = await completion.Operation;
            }
            catch
            {
                completion.TryAbandon();
                throw;
            }
            if (response == null && id != 0) operations.Cancel(id);
            if (IsDisposed || token.IsCancellationRequested || response?.IsCancelled == true) return new OnlineResult<string>(OnlineError.Cancelled);
            if (response?.IsSuccess == true) return new OnlineResult<string>(response.Text);
            return new OnlineResult<string>(response?.IsTimeout == true ? OnlineError.Timeout :
                response?.StatusCode is 401 or 403 ? OnlineError.Forbidden : OnlineError.Unavailable);
        }

        public async GameOperation<OnlineError> LogoutAsync(bool allDevices = false, CancellationToken token = default)
        {
            try
            {
                var result = await SendAsync("session",
                    new SessionRequest { action = allDevices ? "LogoutAll" : "Logout" }, token);
                if (result.Error != OnlineError.None) return result.Error;
                var reply = JsonUtility.FromJson<SessionResponse>(result.Value);
                return reply != null && Enum.TryParse(reply.error, out OnlineError error) ? error : OnlineError.Unavailable;
            }
            catch (ArgumentException) { return OnlineError.Unavailable; }
            finally { Dispose(); }
        }

        public void Dispose()
        {
            if (IsDisposed) return;
            IsDisposed = true;
            m_Lifetime.Cancel();
            m_Lifetime.Dispose();
        }

        [Serializable] private sealed class SessionRequest { public string action, device; }
#pragma warning disable CS0649
        [Serializable] private sealed class SessionResponse { public string error, playerId, token; }
#pragma warning restore CS0649
    }
}
