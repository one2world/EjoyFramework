using System;
using System.Collections.Generic;
using System.Net;
using System.Net.Sockets;
using System.Runtime.InteropServices;
using System.Text;

namespace EjoyFramework.GamePlay.Netcode
{
    /// <summary>One DNS-SD browser or publisher. Use on the Unity main thread and dispose on screen exit.</summary>
    public sealed class LanDiscovery : IDisposable
    {
#if UNITY_IOS && !UNITY_EDITOR
        [DllImport("__Internal")] private static extern IntPtr EjoyLanStart(string type, string name, int port);
        [DllImport("__Internal")] private static extern void EjoyLanStop(IntPtr handle);
        [DllImport("__Internal")] private static extern string EjoyLanSnapshot(IntPtr handle);
        private IntPtr m_Handle;
#elif UNITY_ANDROID && !UNITY_EDITOR
        private readonly UnityEngine.AndroidJavaObject m_Service;
#endif
        private bool m_Disposed;

        public static LanDiscovery Browse(string type) => new LanDiscovery(type, "", 0);

        public static LanDiscovery Advertise(string type, string name, int port)
        {
            if (port < 1 || port > ushort.MaxValue) throw new ArgumentOutOfRangeException(nameof(port));
            if (string.IsNullOrWhiteSpace(name) || Encoding.UTF8.GetByteCount(name) > 63 ||
                Array.Exists(name.ToCharArray(), char.IsControl)) throw new ArgumentException(nameof(name));
            return new LanDiscovery(type, name, port);
        }

        private LanDiscovery(string type, string name, int port)
        {
            if (string.IsNullOrEmpty(type) || !System.Text.RegularExpressions.Regex.IsMatch(type,
                @"\A_[a-zA-Z0-9][a-zA-Z0-9-]{0,14}\._(tcp|udp)\.\z")) throw new ArgumentException(nameof(type));
#if UNITY_IOS && !UNITY_EDITOR
            m_Handle = EjoyLanStart(type, name, port);
#elif UNITY_ANDROID && !UNITY_EDITOR
            using var player = new UnityEngine.AndroidJavaClass("com.unity3d.player.UnityPlayer");
            using var activity = player.GetStatic<UnityEngine.AndroidJavaObject>("currentActivity");
            m_Service = new UnityEngine.AndroidJavaObject("com.ejoy.framework.LanDiscovery", activity, type, name, port);
#else
            throw new PlatformNotSupportedException("Native DNS-SD requires an iOS or Android player.");
#endif
        }

        /// <summary>Copy currently resolved IPv4 candidates. Verify reachability with the game's probe before display.</summary>
        public bool TryRead(List<(string Name, IPEndPoint Endpoint)> results)
        {
            if (m_Disposed) throw new ObjectDisposedException(nameof(LanDiscovery));
            results.Clear();
#if UNITY_IOS && !UNITY_EDITOR
            string snapshot = EjoyLanSnapshot(m_Handle);
#elif UNITY_ANDROID && !UNITY_EDITOR
            string snapshot = m_Service.Call<string>("snapshot");
#else
            string snapshot = null;
#endif
            if (snapshot == null || snapshot == "!") return false;
            foreach (string line in snapshot.Split('\n'))
            {
                int separator = line.IndexOf('\t');
                int colon = line.LastIndexOf(':');
                if (separator <= 0 || colon <= separator || !int.TryParse(line.Substring(colon + 1), out int port)
                    || port <= 0 || port > ushort.MaxValue ||
                    !IPAddress.TryParse(line.Substring(separator + 1, colon - separator - 1), out var address)
                    || address.AddressFamily != AddressFamily.InterNetwork) continue;
                results.Add((line.Substring(0, separator), new IPEndPoint(address, port)));
            }
            return true;
        }

        public void Dispose()
        {
            if (m_Disposed) return;
            m_Disposed = true;
#if UNITY_IOS && !UNITY_EDITOR
            EjoyLanStop(m_Handle);
            m_Handle = IntPtr.Zero;
#elif UNITY_ANDROID && !UNITY_EDITOR
            try { m_Service.Call("stop"); }
            finally { m_Service.Dispose(); }
#endif
        }
    }
}
