// Drop this script into any Unity 2021.2+ / 2022.3+ / Unity 6 project (e.g. `Assets/Scripts/Profiling/UnityProfilerAgent.cs`).
// Supports BOTH:
//   1. Unity `PlayerConnection` GUID messaging (`unity-profiler capture --protocol player-connection <ip>:<profiler_port>`)
//   2. Direct TCP streaming on port 56500 (`unity-profiler capture <ip>:56500` or via `adb forward tcp:56500 tcp:56500`)

using System;
using System.Collections.Concurrent;
using System.IO;
using System.Net;
using System.Net.Sockets;
using System.Text;
using System.Threading;
using Unity.Profiling.Memory;
using UnityEngine;
using UnityEngine.Networking.PlayerConnection;

namespace UnityProfiler
{
    public sealed class UnityProfilerAgent : MonoBehaviour
    {
        public const int DefaultListenPort = 56500;
        private const int ChunkByteSize = 256 * 1024;

        public static readonly Guid GuidCaptureRequest  = new Guid("d8a1c740-5b2e-4f91-9a3c-112233445566");
        public static readonly Guid GuidCaptureChunk    = new Guid("d8a1c741-5b2e-4f91-9a3c-112233445566");
        public static readonly Guid GuidCaptureComplete = new Guid("d8a1c742-5b2e-4f91-9a3c-112233445566");
        public static readonly Guid GuidCaptureError    = new Guid("d8a1c743-5b2e-4f91-9a3c-112233445566");

        private TcpListener _listener;
        private Thread _acceptThread;
        private volatile bool _running;
        private int _captureInProgress;
        private readonly ConcurrentQueue<Action> _mainThreadQueue = new ConcurrentQueue<Action>();

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
        private static void AutoBootstrap()
        {
            var go = new GameObject("[UnityProfilerAgent]");
            DontDestroyOnLoad(go);
            go.hideFlags = HideFlags.HideAndDontSave;
            go.AddComponent<UnityProfilerAgent>();
        }

        private void OnEnable()
        {
            if (PlayerConnection.instance != null)
            {
                PlayerConnection.instance.Register(GuidCaptureRequest, OnPlayerConnectionCaptureRequest);
            }

            _running = true;
            _acceptThread = new Thread(AcceptLoop)
            {
                Name = "UMP-Agent-TCP",
                IsBackground = true
            };
            _acceptThread.Start();
        }

        private void OnDisable()
        {
            _running = false;
            try { _listener?.Stop(); } catch { /* ignore */ }
            if (PlayerConnection.instance != null)
            {
                PlayerConnection.instance.Unregister(GuidCaptureRequest, OnPlayerConnectionCaptureRequest);
            }
        }

        private void Update()
        {
            while (_mainThreadQueue.TryDequeue(out var action))
            {
                try { action(); }
                catch (Exception ex) { Debug.LogException(ex); }
            }
        }

        private void OnPlayerConnectionCaptureRequest(MessageEventArgs args)
        {
            uint rawFlags = (uint)CaptureFlags.NativeObjects | (uint)CaptureFlags.ManagedObjects | (uint)CaptureFlags.NativeAllocations;
            bool forceGc = true;
            if (args.data != null && args.data.Length >= 5)
            {
                rawFlags = BitConverter.ToUInt32(args.data, 0);
                forceGc = args.data[4] != 0;
            }

            TriggerSnapshot((CaptureFlags)rawFlags, forceGc,
                onComplete: snapPath =>
                {
                    try
                    {
                        var info = new FileInfo(snapPath);
                        ulong total = (ulong)info.Length;
                        byte[] buf = new byte[ChunkByteSize];
                        using (var fs = File.OpenRead(snapPath))
                        {
                            int read;
                            while ((read = fs.Read(buf, 0, buf.Length)) > 0)
                            {
                                byte[] packet = new byte[8 + read];
                                Buffer.BlockCopy(BitConverter.GetBytes(total), 0, packet, 0, 8);
                                Buffer.BlockCopy(buf, 0, packet, 8, read);
                                PlayerConnection.instance.Send(GuidCaptureChunk, packet);
                            }
                        }
                        PlayerConnection.instance.Send(GuidCaptureComplete, Array.Empty<byte>());
                    }
                    catch (Exception ex)
                    {
                        PlayerConnection.instance.Send(GuidCaptureError, Encoding.UTF8.GetBytes(ex.Message));
                    }
                    finally
                    {
                        TryDelete(snapPath);
                    }
                },
                onError: err =>
                {
                    PlayerConnection.instance.Send(GuidCaptureError, Encoding.UTF8.GetBytes(err));
                });
        }

        private void AcceptLoop()
        {
            try
            {
                _listener = new TcpListener(IPAddress.Any, DefaultListenPort);
                _listener.Start();
                while (_running)
                {
                    var client = _listener.AcceptTcpClient();
                    ThreadPool.QueueUserWorkItem(_ => HandleTcpClient(client));
                }
            }
            catch (SocketException)
            {
                // Listener stopped or port already bound
            }
        }

        private void HandleTcpClient(TcpClient client)
        {
            using (client)
            using (var stream = client.GetStream())
            {
                byte[] header = new byte[13];
                if (ReadExact(stream, header, 13) != 13) return;
                if (header[0] != 'U' || header[1] != 'M' || header[2] != 'P' || header[3] != '1') return;

                byte cmd = header[4];
                uint flags = BitConverter.ToUInt32(header, 5);
                uint metaLen = BitConverter.ToUInt32(header, 9);
                if (metaLen > 65536) return;
                if (metaLen > 0)
                {
                    byte[] meta = new byte[metaLen];
                    if (ReadExact(stream, meta, (int)metaLen) != (int)metaLen) return;
                }

                if (cmd == 1) // Ping
                {
                    WriteFrame(stream, 3, Encoding.UTF8.GetBytes("PONG"));
                    return;
                }

                bool forceGc = (cmd == 3);
                using var doneEvent = new ManualResetEventSlim(false);
                string capturedPath = null;
                string errorMsg = null;

                SendProgress(stream, 0, "Scheduling MemoryProfiler.TakeSnapshot on Unity main thread...");
                _mainThreadQueue.Enqueue(() =>
                {
                    TriggerSnapshot((CaptureFlags)flags, forceGc,
                        path => { capturedPath = path; doneEvent.Set(); },
                        err => { errorMsg = err; doneEvent.Set(); });
                });

                doneEvent.Wait(TimeSpan.FromMinutes(3));
                if (errorMsg != null || string.IsNullOrEmpty(capturedPath) || !File.Exists(capturedPath))
                {
                    WriteFrame(stream, 0xFF, Encoding.UTF8.GetBytes(errorMsg ?? "Snapshot timed out"));
                    return;
                }

                try
                {
                    var info = new FileInfo(capturedPath);
                    SendProgress(stream, (ulong)info.Length, "Streaming .snap file to Rust profiler...");
                    byte[] buf = new byte[ChunkByteSize];
                    using (var fs = File.OpenRead(capturedPath))
                    {
                        int read;
                        while ((read = fs.Read(buf, 0, buf.Length)) > 0)
                        {
                            WriteFrameSlice(stream, 1, buf, read);
                        }
                    }
                    WriteFrame(stream, 2, Array.Empty<byte>());
                }
                finally
                {
                    TryDelete(capturedPath);
                }
            }
        }

        private void TriggerSnapshot(CaptureFlags flags, bool forceGc, Action<string> onComplete, Action<string> onError)
        {
            if (Interlocked.CompareExchange(ref _captureInProgress, 1, 0) != 0)
            {
                onError("Snapshot capture is already in progress");
                return;
            }
            try
            {
                if (forceGc)
                {
                    GC.Collect();
                    GC.WaitForPendingFinalizers();
                    GC.Collect();
                }

                string tempPath = Path.Combine(Application.temporaryCachePath, $"ump_live_{DateTime.UtcNow:yyyyMMdd_HHmmss}.snap");
                MemoryProfiler.TakeSnapshot(tempPath, (path, success) =>
                {
                    Interlocked.Exchange(ref _captureInProgress, 0);
                    if (success) onComplete(path);
                    else onError("MemoryProfiler.TakeSnapshot returned false");
                }, flags);
            }
            catch (Exception ex)
            {
                Interlocked.Exchange(ref _captureInProgress, 0);
                onError(ex.Message);
            }
        }

        private static void SendProgress(NetworkStream stream, ulong totalBytes, string message)
        {
            byte[] msgBytes = Encoding.UTF8.GetBytes(message);
            byte[] payload = new byte[8 + msgBytes.Length];
            Buffer.BlockCopy(BitConverter.GetBytes(totalBytes), 0, payload, 0, 8);
            Buffer.BlockCopy(msgBytes, 0, payload, 8, msgBytes.Length);
            WriteFrame(stream, 0, payload);
        }

        private static void WriteFrame(NetworkStream stream, byte status, byte[] payload)
        {
            WriteFrameSlice(stream, status, payload, payload.Length);
        }

        private static void WriteFrameSlice(NetworkStream stream, byte status, byte[] buf, int len)
        {
            byte[] hdr = new byte[9];
            hdr[0] = (byte)'U'; hdr[1] = (byte)'M'; hdr[2] = (byte)'P'; hdr[3] = (byte)'1';
            hdr[4] = status;
            Buffer.BlockCopy(BitConverter.GetBytes((uint)len), 0, hdr, 5, 4);
            stream.Write(hdr, 0, 9);
            if (len > 0) stream.Write(buf, 0, len);
            stream.Flush();
        }

        private static int ReadExact(Stream stream, byte[] buf, int count)
        {
            int offset = 0;
            while (offset < count)
            {
                int r = stream.Read(buf, offset, count - offset);
                if (r <= 0) break;
                offset += r;
            }
            return offset;
        }

        private static void TryDelete(string path)
        {
            try { if (!string.IsNullOrEmpty(path) && File.Exists(path)) File.Delete(path); }
            catch { /* ignore */ }
        }
    }
}
