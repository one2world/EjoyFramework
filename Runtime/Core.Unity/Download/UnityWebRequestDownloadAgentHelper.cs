//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.IO;
using EjoyFramework.Core.Download;
using UnityEngine.Networking;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 基于 <see cref="UnityWebRequest"/> + <see cref="DownloadHandlerFile"/> 的 <see cref="IDownloadAgentHelper"/> 实现。
    ///
    /// 分段下载后先校验响应范围，再合并并替换正式文件。
    /// </summary>
    public sealed class UnityWebRequestDownloadAgentHelper : IDownloadAgentHelper, IResumableDownloadAgent
    {
        internal bool DisableRedirects { get; set; }
        internal int TimeoutSeconds { get; set; }
        private UnityWebRequest m_UnityWebRequest;
        private UnityWebRequestAsyncOperation m_Operation;
        // 上一次回调时已下载的字节数，用于计算增量。
        private ulong m_LastReportedBytes;

        public event Action<IDownloadAgentHelper, long> DownloadAgentHelperUpdate;
        public event Action<IDownloadAgentHelper, long> DownloadAgentHelperComplete;
        public event Action<IDownloadAgentHelper, string> DownloadAgentHelperError;

        private string m_Path, m_Part, m_Uri;
        private long m_Offset;
        private string m_Prefix, m_Validator;
        public long ResumeOffset { get; private set; }

        public void Retry()
        {
            Begin(ResumeOffset, m_Prefix, m_Validator);
        }

        /// <summary>Optional strong entity tag or Last-Modified for the existing prefix.</summary>
        public string IfRange { get; set; }

        public void Download(string downloadUri, long fromPosition, string savePath)
        {
            Reset();
            m_Uri = downloadUri;
            m_Path = savePath;
            Begin(fromPosition, savePath, IfRange);
        }

        private void Begin(long fromPosition, string prefix, string validator)
        {
            m_Validator = validator;
            m_LastReportedBytes = 0;
            m_Part = m_Path + "." + Guid.NewGuid().ToString("N") + ".part";
            try
            {
                // Progress may include bytes discarded by an earlier failed transfer.
                m_Offset = fromPosition > 0 && File.Exists(prefix) && new FileInfo(prefix).Length == fromPosition
                    ? fromPosition : 0;
                m_UnityWebRequest = new UnityWebRequest(m_Uri, UnityWebRequest.kHttpVerbGET);
                if (DisableRedirects) m_UnityWebRequest.redirectLimit = 0;
                m_UnityWebRequest.timeout = TimeoutSeconds;
                m_UnityWebRequest.downloadHandler = new DownloadHandlerFile(m_Part) { removeFileOnAbort = false };
                if (m_Offset > 0)
                {
                    m_UnityWebRequest.SetRequestHeader("Range", "bytes=" + m_Offset + "-");
                    if (!string.IsNullOrEmpty(validator)) m_UnityWebRequest.SetRequestHeader("If-Range", validator);
                }
                m_Operation = m_UnityWebRequest.SendWebRequest();
            }
            catch (Exception ex)
            {
                DisposeRequest();
                Delete(ref m_Part);
                DownloadAgentHelperError?.Invoke(this, ex.Message);
            }
        }

        public void Update(float deltaTime, float unscaledDeltaTime)
        {
            var operation = m_Operation;
            if (operation == null) return;
            var request = m_UnityWebRequest;
            ulong now = request.downloadedBytes;
            if (now > m_LastReportedBytes)
            {
                long delta = (long)(now - m_LastReportedBytes);
                m_LastReportedBytes = now;
                DownloadAgentHelperUpdate?.Invoke(this, delta);
                if (operation != m_Operation) return;
            }
            if (!operation.isDone) return;
            long status = request.responseCode;
            if (status == 416 && m_Offset > 0)
            {
                Download(m_Uri, 0, m_Path);
                return;
            }

            string failure = request.result == UnityWebRequest.Result.Success ? null : request.error ?? request.result.ToString();
            string range = request.GetResponseHeader("Content-Range");
            string length = request.GetResponseHeader("Content-Length");
            var encoding = request.GetResponseHeader("Content-Encoding");
            string tag = request.GetResponseHeader("ETag");
            string modified = request.GetResponseHeader("Last-Modified");
            bool interrupted = request.result == UnityWebRequest.Result.ConnectionError;
            DisposeRequest();
            long total = 0;
            try
            {
                if (interrupted && status == 200 && string.IsNullOrEmpty(encoding) && File.Exists(m_Part))
                {
                    // Keep interrupted bodies private. Retry only with a server validator.
                    var validator = tag?.StartsWith("\"", StringComparison.Ordinal) == true ? tag : modified;
                    long received = new FileInfo(m_Part).Length;
                    if (!string.IsNullOrEmpty(validator) && received > 0)
                    {
                        Delete(ref m_Prefix);
                        m_Prefix = m_Part;
                        m_Part = null;
                        ResumeOffset = received;
                        m_Validator = validator;
                    }
                }
                if (failure == null)
                {
                    long bytes = new FileInfo(m_Part).Length;
                    if (string.IsNullOrEmpty(encoding) && long.TryParse(length, out long expected) && bytes != expected)
                        throw new InvalidDataException("Incomplete response body.");
                    if (status == 206)
                    {
                        if (!string.IsNullOrEmpty(m_Validator) && m_Validator.StartsWith("\"", StringComparison.Ordinal)
                            && tag != null && tag != m_Validator) throw new InvalidDataException("Entity changed.");
                        ValidateRange(range, m_Offset, bytes);
                        if (m_Offset > 0) MergePrefix();
                    }
                    else if (status != 200 && status != 0) throw new InvalidDataException("Unexpected HTTP status " + status);
                    total = new FileInfo(m_Part).Length;
                    if (File.Exists(m_Path)) File.Replace(m_Part, m_Path, null);
                    else File.Move(m_Part, m_Path);
                }
            }
            catch (Exception ex) { failure = ex.Message; }
            finally
            {
                Delete(ref m_Part);
                if (failure == null) Reset();
            }
            if (failure == null) DownloadAgentHelperComplete?.Invoke(this, total);
            else DownloadAgentHelperError?.Invoke(this, failure);
        }

        private static void ValidateRange(string range, long offset, long bytes)
        {
            long total = checked(offset + bytes);
            string expected = FormattableString.Invariant($"bytes {offset}-{total - 1}/{total}");
            if (bytes == 0 || !string.Equals(range, expected, StringComparison.OrdinalIgnoreCase))
                throw new InvalidDataException("Unexpected Content-Range: " + range);
        }

        private void MergePrefix()
        {
            string merged = m_Part + ".merged";
            try
            {
                using (var prefix = File.OpenRead(m_Prefix ?? m_Path))
                using (var tail = File.OpenRead(m_Part))
                using (var output = File.Create(merged))
                {
                    if (prefix.Length != m_Offset) throw new InvalidDataException("Resume prefix changed.");
                    prefix.CopyTo(output);
                    tail.CopyTo(output);
                }
                File.Replace(merged, m_Part, null);
            }
            finally { File.Delete(merged); }
        }

        public void Reset()
        {
            DisposeRequest();
            m_LastReportedBytes = 0;
            Delete(ref m_Part);
            Delete(ref m_Prefix);
            ResumeOffset = 0;
            m_Validator = null;
        }

        private static void Delete(ref string path)
        {
            if (path == null) return;
            try { File.Delete(path); }
            catch (Exception ex) when (ex is IOException || ex is UnauthorizedAccessException)
            { FrameworkLog.Warning("Download cleanup: {0}", ex.Message); }
            path = null;
        }

        private void DisposeRequest()
        {
            var request = m_UnityWebRequest;
            m_UnityWebRequest = null;
            m_Operation = null;
            request?.Dispose();
        }
    }
}
