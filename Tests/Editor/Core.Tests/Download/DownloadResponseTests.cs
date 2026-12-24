using System;
using System.Collections;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Threading.Tasks;
using EjoyFramework.Core.Unity;
using NUnit.Framework;
using UnityEngine.TestTools;

namespace EjoyFramework.Tests
{
    // Run in the isolated test player/project with development HTTP enabled.
    public sealed class DownloadResponseTests
    {
        [UnityTest] public IEnumerator InterruptedDownloadUsesValidatedPrefix() => Transfer(0);
        [UnityTest] public IEnumerator FullResponseReplacesPrefix() => Transfer(200);
        [UnityTest] public IEnumerator PartialResponseMergesOnce() => Transfer(206);
        [UnityTest] public IEnumerator WrongRangeKeepsPrefix() => Transfer(206, invalid: true);
        [UnityTest] public IEnumerator UnsatisfiableRangeRestarts() => Transfer(416);
        [UnityTest] public IEnumerator ResetFromProgressIsTerminal() => Transfer(200, cancel: true);

        private static IEnumerator Transfer(int status, bool invalid = false, bool cancel = false)
        {
            if (UnityEditor.PlayerSettings.insecureHttpOption == UnityEditor.InsecureHttpOption.NotAllowed)
                Assert.Ignore("Loopback test requires HTTP enabled in an isolated Unity project.");
            string path = Path.GetTempFileName();
            File.WriteAllText(path, "abc");
            var listener = new TcpListener(IPAddress.Loopback, 0);
            var agent = new UnityWebRequestDownloadAgentHelper();
            listener.Start();
            try
            {
                var serving = Serve(listener, status, invalid);
                bool done = false;
                long size = 0;
                string error = null;
                agent.DownloadAgentHelperComplete += (_, count) => { done = true; size = count; };
                int retries = 0;
                agent.DownloadAgentHelperError += (_, reason) =>
                {
                    if (status == 0 && retries++ == 0) agent.Retry();
                    else { done = true; error = reason; }
                };
                if (cancel) agent.DownloadAgentHelperUpdate += (_, __) => { agent.Reset(); done = true; };
                agent.Download("http://" + listener.LocalEndpoint + "/", status == 0 ? 0 : 3, path);
                var timer = System.Diagnostics.Stopwatch.StartNew();
                while ((!done || !serving.IsCompleted) && timer.Elapsed.TotalSeconds < 10)
                {
                    yield return null;
                    agent.Update(0, 0);
                }
                Assert.IsTrue(serving.IsCompleted);
                serving.GetAwaiter().GetResult();
                Assert.IsTrue(done);
                Assert.AreEqual(invalid, error != null, error);
                Assert.AreEqual(cancel || invalid ? "abc" : "abcdef", File.ReadAllText(path));
                Assert.AreEqual(cancel || invalid ? 0 : 6, size);
            }
            finally { listener.Stop(); agent.Reset(); File.Delete(path); }
        }

        private static async Task Serve(TcpListener listener, int status, bool invalid)
        {
            bool interrupted = status == 0;
            for (int attempt = 0; ; attempt++)
            {
                using var socket = await listener.AcceptTcpClientAsync().ConfigureAwait(false);
                using var stream = socket.GetStream();
                using var reader = new StreamReader(stream);
                bool range = false, validator = false;
                string line;
                while (!string.IsNullOrEmpty(line = await reader.ReadLineAsync().ConfigureAwait(false)))
                {
                    range |= line.Equals("Range: bytes=3-", StringComparison.OrdinalIgnoreCase);
                    validator |= line.Equals("If-Range: \"test\"", StringComparison.OrdinalIgnoreCase);
                }
                if (status == 0)
                {
                    var truncated = Encoding.ASCII.GetBytes("HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"test\"\r\nConnection: close\r\n\r\nabc");
                    await stream.WriteAsync(truncated, 0, truncated.Length).ConfigureAwait(false);
                    status = 206;
                    continue;
                }
                Assert.AreEqual(interrupted || attempt == 0, range);
                Assert.AreEqual(interrupted, validator);
                string body = status == 206 ? "def" : "abcdef";
                string header = status == 206 ? $"Content-Range: bytes {(invalid ? 2 : 3)}-5/6\r\n" : "";
                var bytes = Encoding.ASCII.GetBytes($"HTTP/1.1 {status} Test\r\n{header}Content-Length: {body.Length}\r\nConnection: close\r\n\r\n{body}");
                await stream.WriteAsync(bytes, 0, bytes.Length).ConfigureAwait(false);
                if (status != 416) return;
                status = 200;
            }
        }
    }
}
