using System;
using System.IO;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Patch;
using UnityEngine;
using UnityEngine.Networking;

namespace EjoyFramework.Core.Unity
{
    /// <summary>HTTPS-only adapter for signed catalogs and content-addressed files.</summary>
    public sealed class UnityContentDownload : IContentDownloadHelper
    {
        public int TimeoutSeconds { get; }

        public UnityContentDownload(int timeoutSeconds = 90)
        {
            if (timeoutSeconds <= 0) throw new ArgumentOutOfRangeException(nameof(timeoutSeconds));
            TimeoutSeconds = timeoutSeconds;
        }

        public async GameOperation<SignedContentCatalog> FetchCatalogAsync(Uri uri, CancellationToken cancellationToken = default)
        {
            if (uri == null || !uri.IsAbsoluteUri || uri.Scheme != Uri.UriSchemeHttps)
                throw new ArgumentException("An HTTPS catalog URI is required.", nameof(uri));
            cancellationToken.ThrowIfCancellationRequested();
            using var request = UnityWebRequest.Get(uri);
            request.redirectLimit = 0;
            request.timeout = TimeoutSeconds;
            var operation = request.SendWebRequest();
            while (!operation.isDone)
            {
                cancellationToken.ThrowIfCancellationRequested();
                await Awaitable.NextFrameAsync();
            }
            cancellationToken.ThrowIfCancellationRequested();
            if (request.result != UnityWebRequest.Result.Success) throw new IOException(request.error);
            return JsonUtility.FromJson<SignedContentCatalog>(request.downloadHandler.text);
        }

        public async GameOperation DownloadFileAsync(string url, string destination, long sizeBytes,
            Action<float> progress, CancellationToken cancellationToken)
        {
            if (!Uri.TryCreate(url, UriKind.Absolute, out var uri) || uri.Scheme != Uri.UriSchemeHttps)
                throw new ArgumentException("An HTTPS file URL is required.", nameof(url));
            cancellationToken.ThrowIfCancellationRequested();
            var agent = new UnityWebRequestDownloadAgentHelper { DisableRedirects = true, TimeoutSeconds = TimeoutSeconds };
            long bytes = 0;
            bool done = false;
            string error = null;
            agent.DownloadAgentHelperUpdate += (_, delta) => bytes += delta;
            agent.DownloadAgentHelperComplete += (_, total) => done = true;
            agent.DownloadAgentHelperError += (_, message) => error = message;
            try
            {
                agent.Download(url, 0, destination);
                while (!done && error == null)
                {
                    cancellationToken.ThrowIfCancellationRequested();
                    agent.Update(0, 0);
                    if (bytes > sizeBytes) throw new InvalidDataException("Download exceeds declared size.");
                    if (sizeBytes > 0) progress?.Invoke((float)bytes / sizeBytes);
                    if (!done && error == null) await Awaitable.NextFrameAsync();
                }
                if (error != null) throw new IOException(error);
            }
            finally { agent.Reset(); }
        }

        public void DownloadAsync(string url, string filePath, Action<float> onProgress,
            Action<long> onComplete, Action<string> onError) =>
            DownloadAsyncCore(url, filePath, onProgress, onComplete, onError).Forget();

        private async GameOperation DownloadAsyncCore(string url, string filePath, Action<float> onProgress,
            Action<long> onComplete, Action<string> onError)
        {
            long size;
            try
            {
                await DownloadFileAsync(url, filePath, long.MaxValue, null, CancellationToken.None);
                size = new FileInfo(filePath).Length;
            }
            catch (Exception error) { onError?.Invoke(error.Message); return; }
            onProgress?.Invoke(1);
            onComplete?.Invoke(size);
        }
    }
}
