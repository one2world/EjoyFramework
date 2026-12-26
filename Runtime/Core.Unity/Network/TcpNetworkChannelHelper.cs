//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Concurrent;
using EjoyFramework.Core.Network;
#if !UNITY_WEBGL || UNITY_EDITOR
using System.Net.Sockets;
using System.Threading;
#endif

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 基于 TcpClient 的 INetworkChannelHelper 样板实现。
    /// 协议：4字节小端 BodyLength + 4字节小端 PacketId + Body 字节流；序列化由派生类重写 SerializeBody/DeserializeBody。
    /// 收发线程后台跑；接收到的整帧通过 ConcurrentQueue&lt;Packet&gt; 在主线程 Update 派发（无 per-packet 闭包分配）。
    /// 这是样板：业务通常派生此类并实现 SerializeBody/CreatePacket/CreateHeartBeatPacket。
    ///
    /// 每次 Connect 拥有独立会话。一个接收线程串行拨号与重连，一个发送线程独占帧缓冲的归还权。
    /// 主线程按会话内的入队顺序派发事件，替换会话即废弃旧回调。
    ///
    /// 平台说明：System.Threading.Thread / ThreadPool / Socket 在 WebGL 上不受支持，
    ///   因此线程化 socket 实现以 #if !UNITY_WEBGL || UNITY_EDITOR 包裹；WebGL 路径显式抛出
    ///   FrameworkException 使失败可见，而非运行时神秘崩溃。PC/移动端行为不变。
    /// </summary>
    public abstract class TcpNetworkChannelHelper : INetworkChannelHelper, IReconnectableChannelHelper, IDisposable
    {
        private INetworkChannel m_Channel;

        public void Initialize(INetworkChannel channel)
        {
            m_Channel = channel ?? throw new ArgumentNullException(nameof(channel));
        }

#if !UNITY_WEBGL || UNITY_EDITOR
        private const int MaxBodyBytes = 16 * 1024 * 1024;
        private const int MaxQueuedPackets = 1024;
        private readonly object m_PolicyLock = new object();
        private ReconnectPolicy m_Policy = ReconnectPolicy.Default;
        private volatile Session m_Session;
        private bool m_ClosePending;

        // One logical Connect owns its callbacks, frames and retries. Replacing the session
        // detaches old callbacks even if a socket is still unwinding on a worker.
        private sealed class Session
        {
            internal readonly ConcurrentQueue<(Action Callback, Packet Packet)> Events =
                new ConcurrentQueue<(Action, Packet)>();
            internal readonly System.Collections.Generic.Queue<(byte[] Buffer, int Length)> Frames =
                new System.Collections.Generic.Queue<(byte[], int)>();
            internal TcpClient Client;
            internal NetworkStream Stream;
            internal volatile bool Stopped;
            internal long QueuedBytes;

            internal void Post(Action callback) => Events.Enqueue((callback, null));

            internal void Disconnect(bool stop)
            {
                TcpClient client;
                lock (Frames)
                {
                    if (stop) Stopped = true;
                    client = Client;
                    Client = null;
                    Stream = null;
                    Monitor.PulseAll(Frames);
                }
                if (stop) lock (this) Monitor.PulseAll(this);
                client?.Close();
            }
        }

        public void SetReconnectPolicy(ReconnectPolicy policy)
        {
            lock (m_PolicyLock) m_Policy = policy;
        }

        public void DropForReconnect() => m_Session?.Disconnect(false);

        public void Connect(string ipAddress, int port, object userData)
        {
            if (m_Channel == null) throw new InvalidOperationException("Helper not initialized.");
            Dispose();
            var session = new Session();
            m_Session = session;
            new Thread(() => WriteFrames(session)) { IsBackground = true, Name = "EjoyTcpSend" }.Start();
            new Thread(() => Run(session, ipAddress, port, userData)) { IsBackground = true, Name = "EjoyTcpRecv" }.Start();
        }

        public void Close()
        {
            Dispose();
            m_ClosePending = true;
        }

        public void Shutdown() => Dispose();

        public void Dispose()
        {
            m_ClosePending = false;
            var session = m_Session;
            m_Session = null;
            session?.Disconnect(true);
        }

        public bool Send<T>(T packet) where T : Packet
        {
            var session = m_Session;
            if (session == null || session.Stopped) return false;
            byte[] body;
            int packetId;
            try
            {
                body = SerializeBody(packet);
                packetId = GetPacketId(packet);
            }
            catch (Exception ex)
            {
                m_Channel.NotifyError(-110, "SerializeBody threw: " + ex.Message);
                return false;
            }
            int length = body?.Length ?? 0;
            lock (session.Frames)
            {
                if (session.Stopped) return false;
                if (length <= MaxBodyBytes && session.Frames.Count < MaxQueuedPackets &&
                    session.QueuedBytes + length + 8 <= 64 * 1024 * 1024)
                {
                    var buffer = BufferPool<byte>.Rent(length + 8);
                    WriteLittleEndian(buffer, 0, length);
                    WriteLittleEndian(buffer, 4, packetId);
                    if (length != 0) Buffer.BlockCopy(body, 0, buffer, 8, length);
                    session.Frames.Enqueue((buffer, length + 8));
                    session.QueuedBytes += length + 8;
                    Monitor.PulseAll(session.Frames);
                    return true;
                }
            }
            m_Channel.NotifyError(-112, "Send budget exceeded.");
            return false;
        }

        public void Update(float deltaTime, float unscaledDeltaTime)
        {
            if (m_ClosePending)
            {
                m_ClosePending = false;
                m_Channel?.NotifyClosed();
            }
            var session = m_Session;
            while (session != null && session == m_Session && session.Events.TryDequeue(out var evt))
            {
                try
                {
                    if (evt.Callback != null) evt.Callback();
                    else m_Channel.NotifyReceived(evt.Packet);
                }
                catch (Exception ex) { m_Channel.NotifyError(-120, "Dispatch failed: " + ex.Message); }
            }
        }

        private static void WriteFrames(Session session)
        {
            var frames = session.Frames;
            try
            {
                while (true)
                {
                    NetworkStream stream;
                    (byte[] Buffer, int Length) frame;
                    lock (frames)
                    {
                        while (!session.Stopped && (frames.Count == 0 || session.Stream == null)) Monitor.Wait(frames);
                        if (session.Stopped) return;
                        stream = session.Stream;
                        frame = frames.Peek();
                    }
                    try { stream.Write(frame.Buffer, 0, frame.Length); }
                    catch (Exception ex) when (ex is System.IO.IOException || ex is ObjectDisposedException || ex is SocketException)
                    {
                        lock (frames)
                        {
                            if (session.Stream == stream) session.Stream = null;
                        }
                        stream.Close(); // Wake reader. Keep the frame for this session's next attempt.
                        continue;
                    }
                    lock (frames)
                    {
                        frames.Dequeue();
                        session.QueuedBytes -= frame.Length;
                    }
                    BufferPool<byte>.Return(frame.Buffer);
                }
            }
            finally
            {
                // Only the writer returns buffers, including a frame that was in flight at Close.
                lock (frames)
                    while (frames.Count != 0) BufferPool<byte>.Return(frames.Dequeue().Buffer);
            }
        }

        private void Run(Session session, string host, int port, object userData)
        {
            int attempt = 0;
            bool retry = false;
            try
            {
                while (!session.Stopped)
                {
                    if (retry)
                    {
                        ReconnectPolicy policy;
                        lock (m_PolicyLock) policy = m_Policy;
                        if (!policy.Enabled) return;
                        int index = attempt;
                        if (policy.MaxAttempts > 0 && index >= policy.MaxAttempts)
                        {
                            session.Post(() => m_Channel.NotifyReconnect(NetworkReconnectPhase.Failed, index, 0f));
                            return;
                        }
                        float delay = ReconnectBackoff.NextDelaySeconds(index, policy.BaseDelaySeconds, policy.MaxDelaySeconds);
                        session.Post(() => m_Channel.NotifyReconnect(NetworkReconnectPhase.Reconnecting, index, delay));
                        lock (session)
                        {
                            if (!session.Stopped) Monitor.Wait(session, TimeSpan.FromSeconds(delay));
                        }
                        attempt++;
                    }
                    bool connected = false;
                    try
                    {
                        using (var client = new TcpClient { NoDelay = true, SendTimeout = 5000 })
                        {
                            lock (session.Frames)
                            {
                                if (session.Stopped) return;
                                session.Client = client;
                            }
                            client.Connect(host, port);
                            var stream = client.GetStream();
                            lock (session.Frames)
                            {
                                if (session.Client != client) continue;
                                session.Stream = stream;
                                Monitor.PulseAll(session.Frames);
                            }
                            connected = true;
                            session.Post(() => m_Channel.NotifyConnected(userData));
                            if (retry)
                            {
                                int index = attempt - 1;
                                session.Post(() => m_Channel.NotifyReconnect(NetworkReconnectPhase.Reconnected, index, 0f));
                            }
                            Receive(session, stream);
                        }
                    }
                    catch (Exception ex)
                    {
                        if (!retry && !connected) session.Post(() => m_Channel.NotifyError(-100, ex.Message));
                    }
                    finally { session.Disconnect(false); }
                    if (connected)
                    {
                        session.Post(() => m_Channel.NotifyClosed());
                        retry = true;
                        attempt = 0;
                    }
                    else if (!retry) return;
                }
            }
            finally { session.Disconnect(true); }
        }

        private void Receive(Session session, NetworkStream stream)
        {
            var header = new byte[8];
            while (!session.Stopped && ReadFully(stream, header, header.Length))
            {
                int length = ReadLittleEndian(header, 0);
                int id = ReadLittleEndian(header, 4);
                if (length < 0 || length > MaxBodyBytes)
                {
                    session.Post(() => m_Channel.NotifyError(-130, "Bad body length: " + length));
                    break;
                }
                var body = length == 0 ? Array.Empty<byte>() : new byte[length];
                if (!ReadFully(stream, body, length)) break;
                try
                {
                    var packet = CreatePacket(id, body);
                    if (packet != null) session.Events.Enqueue((null, packet));
                }
                catch (Exception ex) { session.Post(() => m_Channel.NotifyError(-131, ex.Message)); }
            }
        }

        private static bool ReadFully(NetworkStream stream, byte[] buffer, int count)
        {
            int offset = 0;
            while (offset < count)
            {
                int n = stream.Read(buffer, offset, count - offset);
                if (n == 0) return false;
                offset += n;
            }
            return true;
        }
#else
        public void SetReconnectPolicy(ReconnectPolicy policy) { }
        public void DropForReconnect() { }

        private const string WebGlUnsupported = "TCP networking is not supported on WebGL.";

        public void Connect(string ipAddress, int port, object userData)
        {
            throw new FrameworkException(WebGlUnsupported);
        }

        public void Close() { }

        public bool Send<T>(T packet) where T : Packet
        {
            throw new FrameworkException(WebGlUnsupported);
        }

        public void Update(float deltaTime, float unscaledDeltaTime) { }

        public void Shutdown() { Dispose(); }

        public void Dispose() { }

#endif

        public abstract Packet CreateHeartBeatPacket();

        // ---- 派生类实现序列化/反序列化 ----
        protected virtual int GetPacketId(Packet packet)
        {
            if (packet == null) throw new FrameworkException("packet is null.");
            return packet.Id;
        }

        protected abstract byte[] SerializeBody(Packet packet);
        protected abstract Packet CreatePacket(int packetId, byte[] body);

        // ===== 内部 =====

        private static void WriteLittleEndian(byte[] dst, int offset, int v)
        {
            dst[offset] = (byte)(v & 0xff);
            dst[offset + 1] = (byte)((v >> 8) & 0xff);
            dst[offset + 2] = (byte)((v >> 16) & 0xff);
            dst[offset + 3] = (byte)((v >> 24) & 0xff);
        }

        private static int ReadLittleEndian(byte[] src, int offset)
        {
            return src[offset] | (src[offset + 1] << 8) | (src[offset + 2] << 16) | (src[offset + 3] << 24);
        }
    }
}
