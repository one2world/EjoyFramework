using System;
using System.Buffers.Binary;
using System.Net;
using System.Net.Sockets;

namespace EjoyFramework.GamePlay.Netcode.Transport
{
    public sealed partial class UdpNetTransport
    {
        // IPv4 bytes in wire order, port in host order. Never store the reusable socket address.
        private readonly struct DatagramEndpoint : IEquatable<DatagramEndpoint>
        {
            public readonly uint Address;
            public readonly int Port;

            public DatagramEndpoint(uint address, int port) { Address = address; Port = port; }
            public DatagramEndpoint(IPAddress address, int port)
            {
                Span<byte> ip = stackalloc byte[4];
                address.TryWriteBytes(ip, out _);
                Address = BinaryPrimitives.ReadUInt32LittleEndian(ip);
                Port = port;
            }

            public bool Equals(DatagramEndpoint other) => Address == other.Address && Port == other.Port;
            public override bool Equals(object obj) => obj is DatagramEndpoint other && Equals(other);
            public override int GetHashCode() => unchecked((int)Address * 397 ^ Port);
        }

        // No immediate retries. Reliable peers already have a retry budget and deadline.
        internal static bool IsTransient(SocketError error) =>
            error == SocketError.WouldBlock || error == SocketError.Interrupted ||
            error == SocketError.NoBufferSpaceAvailable || error == SocketError.MessageSize ||
            error == SocketError.ConnectionRefused || error == SocketError.ConnectionReset ||
            error == SocketError.NetworkDown || error == SocketError.NetworkUnreachable ||
            error == SocketError.HostDown || error == SocketError.HostUnreachable;

        private const int ReceiveDrained = -1;
        private const int ReceiveSkipped = -2;

        private interface IDatagramSocket : IDisposable
        {
            int LocalPort { get; }
            bool Send(byte[] buffer, int count, DatagramEndpoint destination);
            // ReceiveSkipped consumes one poll slot. ReceiveDrained ends this poll. A zero-length datagram is a real receive.
            int Receive(byte[] buffer, out DatagramEndpoint source);
        }

        private static IDatagramSocket OpenDatagramSocket(IPAddress address, int port)
        {
#if UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX || (!UNITY_EDITOR && (UNITY_STANDALONE_OSX || UNITY_STANDALONE_LINUX || UNITY_ANDROID || UNITY_IOS))
            return new PosixSocket(new DatagramEndpoint(address, port));
#elif UNITY_EDITOR_WIN || (!UNITY_EDITOR && UNITY_STANDALONE_WIN)
            return new WinsockSocket(new DatagramEndpoint(address, port));
#else
            return new ManagedSocket(address, port);
#endif
        }

        private sealed class ManagedSocket : IDatagramSocket
        {
            private readonly Socket socket;
#if NET8_0_OR_GREATER
            private readonly SocketAddress remote = new SocketAddress(AddressFamily.InterNetwork, 16);
#endif
            public int LocalPort { get; }

            public ManagedSocket(IPAddress address, int port)
            {
                socket = new Socket(AddressFamily.InterNetwork, SocketType.Dgram, ProtocolType.Udp);
                try
                {
                    socket.Bind(new IPEndPoint(address, port));
                    socket.Blocking = false;
                    socket.ReceiveBufferSize = 512 * 1024;
                    LocalPort = ((IPEndPoint)socket.LocalEndPoint).Port;
                }
                catch { socket.Dispose(); throw; }
            }

            public void Dispose() => socket.Dispose();

            public int Receive(byte[] buffer, out DatagramEndpoint source)
            {
                source = default;
                if (!socket.Poll(0, SelectMode.SelectRead)) return -1;
#if NET8_0_OR_GREATER
                int length = socket.ReceiveFrom(buffer.AsSpan(), SocketFlags.None, remote);
                var bytes = remote.Buffer.Span;
                source = new DatagramEndpoint(BinaryPrimitives.ReadUInt32LittleEndian(bytes.Slice(4)),
                    BinaryPrimitives.ReadUInt16BigEndian(bytes.Slice(2)));
#else
                EndPoint sender = new IPEndPoint(IPAddress.Any, 0);
                int length = socket.ReceiveFrom(buffer, ref sender);
                var endpoint = (IPEndPoint)sender;
                source = new DatagramEndpoint(endpoint.Address, endpoint.Port);
#endif
                return length;
            }

            public bool Send(byte[] buffer, int count, DatagramEndpoint destination)
            {
#if NET8_0_OR_GREATER
                var bytes = remote.Buffer.Span;
                BinaryPrimitives.WriteUInt16BigEndian(bytes.Slice(2), (ushort)destination.Port);
                BinaryPrimitives.WriteUInt32LittleEndian(bytes.Slice(4), destination.Address);
                return socket.SendTo(buffer.AsSpan(0, count), SocketFlags.None, remote) == count;
#else
                return socket.SendTo(buffer, 0, count, SocketFlags.None,
                    new IPEndPoint(destination.Address, destination.Port)) == count;
#endif
            }
        }
    }
}
