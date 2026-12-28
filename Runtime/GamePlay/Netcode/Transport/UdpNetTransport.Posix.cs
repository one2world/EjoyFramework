#if UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX || (!UNITY_EDITOR && (UNITY_STANDALONE_OSX || UNITY_STANDALONE_LINUX || UNITY_ANDROID || UNITY_IOS))
#if UNITY_EDITOR_OSX || (!UNITY_EDITOR && (UNITY_STANDALONE_OSX || UNITY_IOS))
#define EJOY_BSD_SOCKADDR
#endif
using System;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;

namespace EjoyFramework.GamePlay.Netcode.Transport
{
    public sealed partial class UdpNetTransport
    {
        // Unity's legacy ReceiveFrom creates managed endpoints. Keep the descriptor entirely
        // in libc: a Mono Socket.Handle is not necessarily a POSIX descriptor.
        private sealed class PosixSocket : IDatagramSocket
        {
#if EJOY_BSD_SOCKADDR
#if UNITY_IOS && !UNITY_EDITOR
            private const string Lib = "__Internal";
#else
            private const string Lib = "libSystem.B.dylib";
#endif
            private const int NonBlocking = 0x80, Again = 35, Reset = 54, Refused = 61, NoBuffers = 55;
            private const int MessageSize = 40, NetworkDown = 50, NetworkUnreachable = 51, HostDown = 64, HostUnreachable = 65;
            private const ushort Family = 0x0210; // sin_len = 16, sin_family = AF_INET
#else
            private const string Lib = "libc";
            private const int NonBlocking = 0x40, Again = 11, Reset = 104, Refused = 111, NoBuffers = 105;
            private const int MessageSize = 90, NetworkDown = 100, NetworkUnreachable = 101, HostDown = 112, HostUnreachable = 113;
            private const ushort Family = 2;
#endif
            [StructLayout(LayoutKind.Sequential, Size = 16)]
            private struct Address
            {
                public ushort FamilyCode;
                public short Port;
                public uint Ip;

                public Address(DatagramEndpoint endpoint)
                {
                    FamilyCode = Family;
                    Port = IPAddress.HostToNetworkOrder(unchecked((short)endpoint.Port));
                    Ip = endpoint.Address;
                }

                public int HostPort => unchecked((ushort)IPAddress.NetworkToHostOrder(Port));
            }

            [DllImport(Lib, SetLastError = true)] private static extern int socket(int family, int type, int protocol);
            [DllImport(Lib, SetLastError = true)] private static extern int bind(int fd, ref Address local, int size);
            [DllImport(Lib, SetLastError = true)] private static extern int getsockname(int fd, out Address address, ref int size);
            [DllImport(Lib)] private static extern int close(int fd);

            // Out-only arrays make IL2CPP clear and copy a full temporary buffer on every poll.
            // Pass the existing blittable array directly. Only the returned prefix is valid.
            [DllImport(Lib, SetLastError = true)] private static extern IntPtr recvfrom(int fd, [In, Out] byte[] bytes,
                IntPtr size, int flags, out Address source, ref int length);
            [DllImport(Lib, SetLastError = true)] private static extern IntPtr sendto(int fd, byte[] bytes,
                IntPtr size, int flags, ref Address target, int length);

            private int descriptor = -1;
            public int LocalPort { get; }
            public PosixSocket(DatagramEndpoint local)
            {
                var address = new Address(local);
                descriptor = socket(2, 2, 0);
                if (descriptor < 0) throw new SocketException(Marshal.GetLastWin32Error());
                int length = 16;
                if (bind(descriptor, ref address, length) != 0 || getsockname(descriptor, out address, ref length) != 0)
                {
                    int error = Marshal.GetLastWin32Error();
                    Dispose();
                    throw new SocketException(error);
                }
                LocalPort = address.HostPort;
            }

            ~PosixSocket() => Close();
            private void Close()
            {
                if (descriptor < 0) return;
                close(descriptor);
                descriptor = -1;
            }
            public void Dispose() { Close(); GC.SuppressFinalize(this); }

            // errno values must be interpreted before crossing into SocketError (Winsock).
            private static bool TransientErrno(int error) =>
                error == 4 /* EINTR */ || error == Reset || error == Refused || error == NoBuffers ||
                error == MessageSize || error == NetworkDown || error == NetworkUnreachable ||
                error == HostDown || error == HostUnreachable;

            public int Receive(byte[] buffer, out DatagramEndpoint source)
            {
                int length = 16;
                int count = recvfrom(descriptor, buffer, (IntPtr)buffer.Length, NonBlocking, out var address, ref length).ToInt32();
                if (count < 0)
                {
                    int error = Marshal.GetLastWin32Error();
                    source = default;
                    if (error == Again) return ReceiveDrained;
                    if (TransientErrno(error)) return ReceiveSkipped;
                    throw new SocketException(error);
                }
                source = new DatagramEndpoint(address.Ip, address.HostPort);
                return count;
            }

            public bool Send(byte[] buffer, int count, DatagramEndpoint destination)
            {
                var address = new Address(destination);
                if (sendto(descriptor, buffer, (IntPtr)count, NonBlocking, ref address, 16).ToInt32() == count) return true;
                int error = Marshal.GetLastWin32Error();
                if (error == Again || TransientErrno(error)) return false;
                throw new SocketException(error);
            }
        }
    }
}
#endif
