//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;

namespace EjoyFramework.Core.Http
{
    /// <summary>
    /// HTTP 管理器（FrameworkModule 实现）。
    ///
    /// 职责：
    ///   1) 拼接 BaseUrl（相对 URL 前置；绝对 URL 原样）；
    ///   2) 合并默认请求头（请求自带的同名头优先）；
    ///   3) 调 <see cref="IHttpClient.Send"/> 发送；
    ///   4) 失败时按 <see cref="HttpRetryPolicy"/> 自动重发，重试决策完全委托给纯函数 <see cref="HttpRetryPolicy.ShouldRetry"/>（可单测）。
    ///
    /// 重试时序说明：失败请求进入待重试队列，由 <see cref="Update"/> 消费
    /// <see cref="HttpRetryPolicy.NextDelaySeconds"/> 计算出的真实时间退避；回调内不递归重发。
    /// POST 等非幂等方法默认不重试，业务确认请求可安全重复时需显式设置
    /// <see cref="HttpRequest.RetryNonIdempotent"/>。
    /// </summary>
    internal sealed class HttpManager : FrameworkModule, IHttpManager, IHttpOperations
    {
        private IHttpClient m_Client;
        private string m_BaseUrl = string.Empty;
        private HttpRetryPolicy m_RetryPolicy = HttpRetryPolicy.Default;
        private readonly Dictionary<string, string> m_DefaultHeaders =
            new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        private readonly List<Operation> m_PendingRetries = new List<Operation>();
        private readonly Dictionary<long, Operation> m_Active = new Dictionary<long, Operation>();
        private readonly CallbackScope m_Callbacks = new CallbackScope();
        private long m_NextId;

        public HttpManager()
        {
        }

        /// <summary>测试用构造：直接注入 IHttpClient。</summary>
        internal HttpManager(IHttpClient client)
        {
            m_Client = client;
        }

        // Priority 0：业务模块，不参与依赖图排序。
        public override int Priority { get { return 0; } }

        public override void Update(float deltaTime, float unscaledDeltaTime)
        {
            float delta = unscaledDeltaTime > 0f ? unscaledDeltaTime : 0f;
            // Move due requests out first. Callbacks may cancel siblings or replace the client.
            Operation due = null;
            for (int i = m_PendingRetries.Count - 1; i >= 0; i--)
            {
                var pending = m_PendingRetries[i];
                pending.RemainingSeconds -= delta;
                if (pending.RemainingSeconds > 0f) continue;
                m_PendingRetries.RemoveAt(i);
                pending.Next = due;
                due = pending;
            }
            while (due != null)
            {
                var operation = due;
                due = due.Next;
                operation.Next = null;
                if (m_Active.ContainsKey(operation.Id)) Dispatch(operation);
            }
        }

        public override void Shutdown()
        {
            m_DefaultHeaders.Clear();
            Bind(null);
        }

        private void Bind(IHttpClient client)
        {
            m_Client = client;
            m_Callbacks.Invalidate();
            m_PendingRetries.Clear();
            if (m_Active.Count == 0) return;
            var retiring = new List<Operation>(m_Active.Values);
            m_Active.Clear();
            foreach (var operation in retiring) operation.Cancel("Transport retired");
        }

        public bool Cancel(long id)
        {
            Framework.EnsureMainThread(nameof(Cancel));
            if (!m_Active.TryGetValue(id, out var operation)) return false;
            m_Active.Remove(id);
            m_PendingRetries.Remove(operation);
            operation.Cancel("Cancelled");
            return true;
        }

        public void GetPending(List<HttpOperationInfo> results)
        {
            Framework.EnsureMainThread(nameof(GetPending));
            results.Clear();
            long now = System.Diagnostics.Stopwatch.GetTimestamp();
            foreach (var op in m_Active.Values)
                results.Add(new HttpOperationInfo(op.Id, op.Source, op.Attempt,
                    (now - op.Started) / (double)System.Diagnostics.Stopwatch.Frequency));
        }

        public string BaseUrl
        {
            get { return m_BaseUrl; }
            set { m_BaseUrl = value ?? string.Empty; }
        }

        public HttpRetryPolicy RetryPolicy
        {
            get { return m_RetryPolicy; }
            set { m_RetryPolicy = value; }
        }

        public void SetClient(IHttpClient client)
        {
            Framework.EnsureMainThread(nameof(SetClient));
            if (!ReferenceEquals(m_Client, client)) Bind(client);
        }

        public void SetDefaultHeader(string key, string value)
        {
            Framework.EnsureMainThread(nameof(SetDefaultHeader));
            if (string.IsNullOrEmpty(key)) return;
            if (value == null) m_DefaultHeaders.Remove(key);
            else m_DefaultHeaders[key] = value;
        }

        public void Send(HttpRequest request, Action<HttpResponse> onComplete)
        {
            BeginSend(request, onComplete);
        }

        public long BeginSend(HttpRequest request, Action<HttpResponse> onComplete, string source = null)
        {
            Framework.EnsureMainThread(nameof(Send));
            if (request == null || m_Client == null)
            {
                onComplete?.Invoke(HttpResponse.NetworkError(request == null ? "HttpRequest is null." : "No IHttpClient set."));
                return 0;
            }
            var operation = new Operation
            {
                Id = checked(++m_NextId), Request = request.Snapshot(), Source = source,
                Started = System.Diagnostics.Stopwatch.GetTimestamp(), OnComplete = onComplete, Policy = m_RetryPolicy
            };
            PrepareRequest(operation.Request);
            m_Active.Add(operation.Id, operation);
            Dispatch(operation);
            return operation.Id;
        }

        public void Get(string url, Action<HttpResponse> onComplete)
        {
            Send(HttpRequest.Get(url), onComplete);
        }

        public void PostJson(string url, string json, Action<HttpResponse> onComplete)
        {
            Send(HttpRequest.PostJson(url, json), onComplete);
        }

        // ===== 内部 =====

        // 一次性地把 BaseUrl 拼接进 URL 并合并默认头（请求自带的同名头不被覆盖）。
        // 仅在首发前调用一次；重试沿用同一个已处理的 request。
        private void PrepareRequest(HttpRequest request)
        {
            request.Url = CombineUrl(m_BaseUrl, request.Url);

            if (m_DefaultHeaders.Count > 0)
            {
                request.Headers ??= new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
                foreach (var kv in m_DefaultHeaders)
                {
                    // 请求自带的同名头优先：仅在缺失时填入默认头。
                    if (!request.Headers.ContainsKey(kv.Key))
                    {
                        request.Headers[kv.Key] = kv.Value;
                    }
                }
            }
        }

        private void Dispatch(Operation op)
        {
            var received = m_Callbacks.Once<HttpResponse>(response =>
            {
                if (!m_Active.ContainsKey(op.Id)) return;
                response ??= HttpResponse.NetworkError("IHttpClient returned a null response.");
                if (!response.IsCancelled && op.Policy.ShouldRetry(op.Attempt, response) && CanRetryRequest(op.Request))
                {
                    op.RemainingSeconds = op.Policy.NextDelaySeconds(op.Attempt++);
                    m_PendingRetries.Add(op);
                    return;
                }
                m_Active.Remove(op.Id);
                op.Finish(response);
            });
            try { m_Client.Send(op.Request, received); }
            catch (Exception ex) { received(HttpResponse.NetworkError(ex.Message)); }
        }

        private static bool CanRetryRequest(HttpRequest request)
        {
            if (request.RetryNonIdempotent) return true;
            string method = request.Method ?? HttpMethods.Get;
            return string.Equals(method, HttpMethods.Get, StringComparison.OrdinalIgnoreCase)
                || string.Equals(method, HttpMethods.Put, StringComparison.OrdinalIgnoreCase)
                || string.Equals(method, HttpMethods.Delete, StringComparison.OrdinalIgnoreCase);
        }

        private sealed class Operation
        {
            public long Id, Started;
            public string Source;
            public HttpRetryPolicy Policy;
            public Operation Next;
            public void Cancel(string reason) => Finish(new HttpResponse { IsCancelled = true, Error = reason });

            public void Finish(HttpResponse response)
            {
                var callback = OnComplete;
                OnComplete = null;
                try { callback?.Invoke(response); }
                catch (Exception ex) { FrameworkLog.Error("HTTP completion handler threw: {0}", ex); }
            }

            public HttpRequest Request;
            public int Attempt;
            public float RemainingSeconds;
            public Action<HttpResponse> OnComplete;
        }

        // 拼接 baseUrl 与 url：url 为绝对（含 "://"）或 baseUrl 为空时原样返回 url；否则规整斜杠后拼接。
        internal static string CombineUrl(string baseUrl, string url)
        {
            if (string.IsNullOrEmpty(url)) return baseUrl ?? string.Empty;
            if (string.IsNullOrEmpty(baseUrl)) return url;
            if (url.IndexOf("://", StringComparison.Ordinal) >= 0) return url;

            bool baseEndsSlash = baseUrl[baseUrl.Length - 1] == '/';
            bool urlStartsSlash = url[0] == '/';

            if (baseEndsSlash && urlStartsSlash) return baseUrl + url.Substring(1);
            if (!baseEndsSlash && !urlStartsSlash) return baseUrl + "/" + url;
            return baseUrl + url;
        }
    }
}
