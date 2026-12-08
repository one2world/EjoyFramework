//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;

namespace EjoyFramework.GamePlay.Netcode.Transport
{
    public sealed partial class UdpNetTransport
    {
        /// <summary>
        /// 查询指定连接（服务器角色传客户端 connectionId；客户端角色可传 0）的实时 RTT、抖动、丢包率与每秒收发速率。
        /// </summary>
        public bool TryGetConnectionStats(int connectionId, out NetConnectionStats stats)
        {
            Owner();
            stats = default;
            Peer peer = m_Client;
            if (IsServer)
            {
                m_Peers.TryGetValue(connectionId, out peer);
            }
            if (peer == null || !peer.Connected)
            {
                return false;
            }
            stats = peer.Telemetry.Snapshot(Now);
            return true;
        }

        private void SendPing(Peer peer, double now)
        {
            uint seq = peer.Telemetry.BeginPing(now, m_Retry);
            Packet(peer, Kind.Ping, sequence: seq);
            peer.ControlSent = now;
        }

        private sealed class PeerTelemetry
        {
            private const int ProbeRingSize = 8;
            private const int BucketCount = 10;
            private const double BucketDurationSec = 0.1;

            private struct PingProbe
            {
                public uint Sequence;
                public double SentAt;
                public bool Acked;
            }

            private readonly PingProbe[] m_Probes = new PingProbe[ProbeRingSize];
            private readonly int[] m_BytesIn = new int[BucketCount];
            private readonly int[] m_BytesOut = new int[BucketCount];
            private readonly int[] m_PacketsIn = new int[BucketCount];
            private readonly int[] m_PacketsOut = new int[BucketCount];

            private double m_StartTime;
            private long m_CurrentBucket = -1;
            private uint m_PingSequence;
            private float m_SmoothedRttMs;
            private float m_JitterMs;
            private int m_RttSampleCount;
            private ulong m_OutcomeWindow;
            private int m_OutcomeCount;
            private long m_TotalBytesIn;
            private long m_TotalBytesOut;
            private long m_TotalPacketsIn;
            private long m_TotalPacketsOut;

            public int RttSampleCount => m_RttSampleCount;

            public void Reset(double now)
            {
                Array.Clear(m_Probes, 0, m_Probes.Length);
                Array.Clear(m_BytesIn, 0, m_BytesIn.Length);
                Array.Clear(m_BytesOut, 0, m_BytesOut.Length);
                Array.Clear(m_PacketsIn, 0, m_PacketsIn.Length);
                Array.Clear(m_PacketsOut, 0, m_PacketsOut.Length);
                m_StartTime = now;
                m_CurrentBucket = (long)(now / BucketDurationSec);
                m_PingSequence = 0;
                m_SmoothedRttMs = 0f;
                m_JitterMs = 0f;
                m_RttSampleCount = 0;
                m_OutcomeWindow = 0;
                m_OutcomeCount = 0;
                m_TotalBytesIn = 0;
                m_TotalBytesOut = 0;
                m_TotalPacketsIn = 0;
                m_TotalPacketsOut = 0;
            }

            public uint BeginPing(double now, double retrySec)
            {
                uint seq = unchecked(++m_PingSequence);
                if (seq == 0) seq = unchecked(++m_PingSequence);
                int slot = (int)(seq & (ProbeRingSize - 1));
                ref PingProbe existing = ref m_Probes[slot];
                if (existing.Sequence != 0 && !existing.Acked && now - existing.SentAt >= retrySec)
                {
                    RecordOutcome(false);
                }
                existing = new PingProbe { Sequence = seq, SentAt = now, Acked = false };
                return seq;
            }

            public void AcknowledgePing(uint sequence, double now)
            {
                int slot = (int)(sequence & (ProbeRingSize - 1));
                ref PingProbe probe = ref m_Probes[slot];
                if (probe.Sequence != sequence || probe.Acked) return;
                probe.Acked = true;
                RecordOutcome(true);
                RecordRttSample((now - probe.SentAt) * 1000.0);
            }

            public void RecordRttSample(double sampleMs)
            {
                if (double.IsNaN(sampleMs) || double.IsInfinity(sampleMs)) return;
                float clamped = sampleMs < 0.0 ? 0f : (float)sampleMs;
                if (m_RttSampleCount == 0)
                {
                    m_SmoothedRttMs = clamped;
                    m_JitterMs = 0f;
                    m_RttSampleCount = 1;
                    return;
                }
                float delta = Math.Abs(clamped - m_SmoothedRttMs);
                m_JitterMs += (delta - m_JitterMs) * 0.125f;
                m_SmoothedRttMs += (clamped - m_SmoothedRttMs) * 0.125f;
                if (m_RttSampleCount < int.MaxValue) m_RttSampleCount++;
            }

            public void RecordOutcome(bool delivered)
            {
                m_OutcomeWindow = (m_OutcomeWindow << 1) | (delivered ? 1UL : 0UL);
                if (m_OutcomeCount < 64) m_OutcomeCount++;
            }

            public void RecordLosses(int count)
            {
                int n = Math.Min(Math.Max(0, count), 64);
                for (int i = 0; i < n; i++) RecordOutcome(false);
            }

            public void RecordIn(double now, int bytes)
            {
                if (bytes < 0) return;
                int idx = AdvanceBuckets(now);
                m_BytesIn[idx] += bytes;
                m_PacketsIn[idx]++;
                m_TotalBytesIn += bytes;
                m_TotalPacketsIn++;
            }

            public void RecordOut(double now, int bytes)
            {
                if (bytes < 0) return;
                int idx = AdvanceBuckets(now);
                m_BytesOut[idx] += bytes;
                m_PacketsOut[idx]++;
                m_TotalBytesOut += bytes;
                m_TotalPacketsOut++;
            }

            public NetConnectionStats Snapshot(double now)
            {
                AdvanceBuckets(now);
                long bytesIn = 0, bytesOut = 0, pktsIn = 0, pktsOut = 0;
                for (int i = 0; i < BucketCount; i++)
                {
                    bytesIn += m_BytesIn[i];
                    bytesOut += m_BytesOut[i];
                    pktsIn += m_PacketsIn[i];
                    pktsOut += m_PacketsOut[i];
                }

                // 9 个完整 100ms 桶 + 当前活跃分桶已流逝时间，消除跨桶锯齿抖动且即时反映本帧流量
                double partialBucket = now - m_CurrentBucket * BucketDurationSec;
                if (partialBucket < 0.0) partialBucket = 0.0;
                double fullWindowSec = (BucketCount - 1) * BucketDurationSec + partialBucket;
                double aliveSec = Math.Max(0.05, now - m_StartTime);
                double denomSec = Math.Min(fullWindowSec, aliveSec);
                if (denomSec < 0.05) denomSec = 0.05;

                float lossRate = ComputePacketLossRate();
                return new NetConnectionStats(
                    m_SmoothedRttMs,
                    m_JitterMs,
                    lossRate,
                    (float)(bytesIn / denomSec),
                    (float)(bytesOut / denomSec),
                    (float)(pktsIn / denomSec),
                    (float)(pktsOut / denomSec),
                    m_TotalBytesIn,
                    m_TotalBytesOut,
                    m_TotalPacketsIn,
                    m_TotalPacketsOut);
            }

            private float ComputePacketLossRate()
            {
                if (m_OutcomeCount <= 0) return 0f;
                ulong mask = m_OutcomeCount == 64 ? ulong.MaxValue : ((1UL << m_OutcomeCount) - 1UL);
                ulong deliveredBits = m_OutcomeWindow & mask;
                int delivered = PopCount64(deliveredBits);
                int lost = m_OutcomeCount - delivered;
                if (lost <= 0) return 0f;
                if (lost >= m_OutcomeCount) return 1f;
                return lost / (float)m_OutcomeCount;
            }

            private static int PopCount64(ulong v)
            {
                v -= (v >> 1) & 0x5555555555555555UL;
                v = (v & 0x3333333333333333UL) + ((v >> 2) & 0x3333333333333333UL);
                return (int)(unchecked(((v + (v >> 4)) & 0x0F0F0F0F0F0F0F0FUL) * 0x0101010101010101UL) >> 56);
            }

            private int AdvanceBuckets(double now)
            {
                long bucket = (long)(now / BucketDurationSec);
                if (m_CurrentBucket < 0)
                {
                    m_CurrentBucket = bucket;
                    m_StartTime = now;
                    return (int)((bucket % BucketCount + BucketCount) % BucketCount);
                }
                if (bucket > m_CurrentBucket)
                {
                    long diff = bucket - m_CurrentBucket;
                    if (diff >= BucketCount)
                    {
                        Array.Clear(m_BytesIn, 0, BucketCount);
                        Array.Clear(m_BytesOut, 0, BucketCount);
                        Array.Clear(m_PacketsIn, 0, BucketCount);
                        Array.Clear(m_PacketsOut, 0, BucketCount);
                    }
                    else
                    {
                        for (long step = 1; step <= diff; step++)
                        {
                            int clearIdx = (int)(((m_CurrentBucket + step) % BucketCount + BucketCount) % BucketCount);
                            m_BytesIn[clearIdx] = 0;
                            m_BytesOut[clearIdx] = 0;
                            m_PacketsIn[clearIdx] = 0;
                            m_PacketsOut[clearIdx] = 0;
                        }
                    }
                    m_CurrentBucket = bucket;
                }
                return (int)((m_CurrentBucket % BucketCount + BucketCount) % BucketCount);
            }
        }
    }
}
