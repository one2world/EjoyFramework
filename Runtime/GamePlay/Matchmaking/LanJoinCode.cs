//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Net;
using System.Net.Sockets;

namespace EjoyFramework.GamePlay.Matchmaking
{
    /// <summary>可手工输入的 IPv4 地址和端口。校验位仅用于识别输入错误，不代表入场权限。</summary>
    public static class LanJoinCode
    {
        private const string Alphabet = "0123456789ABCDEFGHJKMNPQRSTVWXYZ";

        public static string Encode(IPEndPoint endpoint)
        {
            if (endpoint == null) throw new ArgumentNullException(nameof(endpoint));
            if (endpoint.AddressFamily != AddressFamily.InterNetwork || endpoint.Port == 0)
                throw new ArgumentException("Expected an IPv4 endpoint with a nonzero port.", nameof(endpoint));
            ulong bits = 0;
            foreach (byte octet in endpoint.Address.GetAddressBytes()) bits = (bits << 8) | octet;
            bits = (bits << 16) | (ushort)endpoint.Port;
            var code = new char[12];
            code[5] = '-';
            code[11] = Alphabet[(int)(bits % 31)];
            for (int i = 10; i >= 0; i--)
            {
                if (i == 5) continue;
                code[i] = Alphabet[(int)(bits & 31)];
                bits >>= 5;
            }
            return new string(code);
        }

        public static bool TryDecode(string code, out IPEndPoint endpoint)
        {
            endpoint = null;
            if (code == null || (code.Length != 11 && code.Length != 12)) return false;
            if (code.Length == 12 && code[5] != '-') return false;
            ulong bits = 0;
            for (int i = 0; i < code.Length - 1; i++)
            {
                if (i == 5 && code.Length == 12) continue;
                int digit = Alphabet.IndexOf(char.ToUpperInvariant(code[i]));
                if (digit < 0) return false;
                bits = (bits << 5) | (uint)digit;
            }
            if (bits >> 48 != 0 || (bits & 65535) == 0 ||
                Alphabet[(int)(bits % 31)] != char.ToUpperInvariant(code[code.Length - 1])) return false;
            var ip = new IPAddress(new byte[] { (byte)(bits >> 40), (byte)(bits >> 32),
                (byte)(bits >> 24), (byte)(bits >> 16) });
            endpoint = new IPEndPoint(ip, (int)(bits & 65535));
            return true;
        }
    }
}
