#if UNITY_EDITOR_WIN || (!UNITY_EDITOR && UNITY_STANDALONE_WIN)
using System;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;

namespace EjoyFramework.GamePlay.Netcode.Transport
{
    public sealed partial class UdpNetTransport
    {
        private sealed class WinsockSocket : IDatagramSocket
        {
            private const string Lib = "ws2_32.dll";
            private const uint NonBlocking = 0x8004667e; // FIONBIO
            private static readonly IntPtr Invalid = new IntPtr(-1);

            [StructLayout(LayoutKind.Sequential, Size = 16)]
            private struct Address
            {
                public ushort Family;
                public short Port;
                public uint Ip;

                public Address(DatagramEndpoint endpoint)
                {
                    Family = 2;
                    Port = IPAddress.HostToNetworkOrder(unchecked((short)endpoint.Port));
                    Ip = endpoint.Address;
                }

                public int HostPort => unchecked((ushort)IPAddress.NetworkToHostOrder(Port));
            }

            [DllImport(Lib)] private static extern int WSAStartup(ushort version, [Out] byte[] info);
            [DllImport(Lib)] private static extern int WSACleanup();
            [DllImport(Lib)] private static extern int WSAGetLastError();
            [DllImport(Lib)] private static extern IntPtr socket(int family, int type, int protocol);
            [DllImport(Lib)] private static extern int closesocket(IntPtr fd);
            [DllImport(Lib)] private static extern int ioctlsocket(IntPtr fd, uint command, ref uint value);
            [DllImport(Lib)] private static extern int bind(IntPtr fd, ref Address address, int length);
            [DllImport(Lib)] private static extern int getsockname(IntPtr fd, out Address address, ref int length);
            [DllImport(Lib)] private static extern int setsockopt(IntPtr fd, int level, int option, ref int value, int size);
            [DllImport(Lib)] private static extern int recvfrom(IntPtr fd, [Out] byte[] bytes, int count, int flags, out Address address, ref int length);
            [DllImport(Lib)] private static extern int sendto(IntPtr fd, byte[] bytes, int count, int flags, ref Address address, int length);

            private IntPtr descriptor = Invalid;
            private bool started;
            public int LocalPort { get; }

            public WinsockSocket(DatagramEndpoint local)
            {
                int result = WSAStartup(0x0202, new byte[512]);
                if (result != 0) throw new SocketException(result);
                started = true;
                var address = new Address(local);
                int length = 16, receiveBytes = 512 * 1024;
                uint enabled = 1;
                descriptor = socket(2, 2, 0);
                if (descriptor == Invalid || ioctlsocket(descriptor, NonBlocking, ref enabled) != 0 ||
                    setsockopt(descriptor, 0xffff, 0x1002, ref receiveBytes, 4) != 0 ||
                    bind(descriptor, ref address, length) != 0 || getsockname(descriptor, out address, ref length) != 0)
                {
                    int error = WSAGetLastError();
                    Dispose();
                    throw new SocketException(error);
                }
                LocalPort = address.HostPort;
            }

            ~WinsockSocket() => Close();
            public void Dispose() { Close(); GC.SuppressFinalize(this); }
            private void Close()
            {
                if (!started) return;
                if (descriptor != Invalid) closesocket(descriptor);
                WSACleanup();
                started = false;
            }

            public int Receive(byte[] buffer, out DatagramEndpoint source)
            {
                int length = 16;
                int count = recvfrom(descriptor, buffer, buffer.Length, 0, out var address, ref length);
                if (count < 0)
                {
                    int error = WSAGetLastError();
                    source = default;
                    if (error == (int)SocketError.WouldBlock) return ReceiveDrained;
                    if (IsTransient((SocketError)error)) return ReceiveSkipped;
                    throw new SocketException(error);
                }
                source = new DatagramEndpoint(address.Ip, address.HostPort);
                return count;
            }

            public bool Send(byte[] buffer, int count, DatagramEndpoint destination)
            {
                var address = new Address(destination);
                if (sendto(descriptor, buffer, count, 0, ref address, 16) == count) return true;
                int error = WSAGetLastError();
                if (IsTransient((SocketError)error)) return false;
                throw new SocketException(error);
            }
        }
    }
}
#endif
