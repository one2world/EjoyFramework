using System;
using System.Diagnostics;
using EjoyFramework.Core.Benchmarking;
using EjoyFramework.GamePlay.Netcode.Transport;

internal static class UdpAllocationProbe
{
    public static int Run(int seconds, IAllocationProbe probe = null, Action<string> report = null)
    {
        report ??= Console.WriteLine;
        if (seconds < 0) throw new ArgumentOutOfRangeException(nameof(seconds));
        if (probe != null && !probe.IsAvailable) throw new InvalidOperationException("Allocation probe unavailable.");
        string unit = probe?.Unit ?? "bytes";
        long baseline = 0;
        void Begin()
        {
            if (probe != null) probe.Begin();
            else baseline = GC.GetAllocatedBytesForCurrentThread();
        }
        long End() => probe != null ? probe.End() : GC.GetAllocatedBytesForCurrentThread() - baseline;
        Begin();
        var retained = new byte[4096];
        long positive = End();
        GC.KeepAlive(retained);
        report($"positive control {unit}={positive}");
        if (positive <= 0) throw new InvalidOperationException("Missed allocation in positive control.");

        using var server = new UdpNetTransport(buffers: UdpBufferOptions.MobileClient);
        using var client = new UdpNetTransport(buffers: UdpBufferOptions.MobileClient);
        int peer = 0, received = 0, expected = 0;
        bool valid = true;
        server.OnClientConnected += id => peer = id;
        server.OnData += (_, data) =>
        {
            valid &= data.Count == expected && data.Array[data.Offset] == unchecked((byte)received)
                && data.Array[data.Offset + expected - 1] == 77;
            received++;
        };
        server.StartServer(0);
        client.Connect("127.0.0.1", server.LocalPort);
        long deadline = Stopwatch.GetTimestamp() + Stopwatch.Frequency * 5;
        while (peer == 0 || client.ClientState != NetConnectionState.Connected)
        {
            server.Poll();
            client.Poll();
            if (Stopwatch.GetTimestamp() > deadline) throw new TimeoutException("UDP handshake timed out");
        }
        var bytes = new byte[65536];
        Array.Fill(bytes, (byte)77);
        var sizes = new[] { 64, 1100, 1101, 4096, 16384, 65536 };
        void Transfer(int size, int iterations)
        {
            expected = size;
            var data = new ArraySegment<byte>(bytes, 0, size);
            var method = size >= 16384 ? NetDeliveryMethod.ReliableOrdered : NetDeliveryMethod.Unreliable;
            for (int i = 0; i < iterations; i++)
            {
                int target = received + 1;
                bytes[0] = unchecked((byte)received);
                client.Send(0, data, method);
                long limit = Stopwatch.GetTimestamp() + Stopwatch.Frequency * 2;
                do
                {
                    server.Poll();
                    client.Poll();
                    if (Stopwatch.GetTimestamp() > limit) throw new TimeoutException("UDP delivery timed out");
                } while (received < target || client.GetBufferStats().PendingReliableBytes != 0);
            }
        }

        foreach (int size in sizes) Transfer(size, 32);
        Begin();
        for (int i = 0; i < 100000; i++) { client.Poll(); server.Poll(); }
        long idle = End();
        report($"idlePollPairs=100000 {unit}={idle}");
        valid &= idle == 0;
        foreach (int size in sizes)
        {
            int count = size == 64 ? 100000 : size < 16384 ? 10000 : 1000;
            long start = Stopwatch.GetTimestamp();
            Begin();
            Transfer(size, count);
            long allocated = End();
            double us = (Stopwatch.GetTimestamp() - start) * 1e6 / Stopwatch.Frequency / count;
            report($"size={size} count={count} {unit}={allocated} meanUs={us:F2}");
            valid &= allocated == 0;
        }

        int rounds = 0;
        int startReceived = received;
        var timer = Stopwatch.StartNew();
        Begin();
        while (timer.Elapsed.TotalSeconds < seconds)
        {
            foreach (int size in sizes) Transfer(size, 1);
            rounds++;
            System.Threading.Thread.Sleep(5);
        }
        long soak = End();
        valid &= received - startReceived == rounds * sizes.Length;
        report($"soakSeconds={seconds} rounds={rounds} {unit}={soak}");
        foreach (var transport in new[] { client, server })
        {
            var stats = transport.GetBufferStats();
            report($"reserved={stats.ReservedBytes} peak={stats.PeakInUseBytes} outstanding={stats.OutstandingBuffers} misses={stats.BufferMisses}");
            valid &= stats.OutstandingBuffers == 0 && stats.BufferMisses == 0 && stats.CapacityDrops == 0
                && stats.OversizedDrops == 0 && transport.CallbackFailures == 0;
            transport.Shutdown();
            valid &= transport.GetBufferStats().ReservedBytes == 0;
        }
        return valid && soak == 0 ? 0 : 1;
    }
}
