//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;

namespace EjoyFramework.Core.Security
{
    /// <summary>
    /// 网络消息重放攻击检测：基于 sequence number + sliding window。
    ///
    /// 算法：维护 [base, base+windowSize) 滑动窗口 + 环形序号表，标记已收过的 sequence。
    /// 收到 seq < base → 太旧 拒绝；
    /// seq >= base+windowSize → 推进窗口；
    /// seq 在窗口内且已收过 → 重放 拒绝。
    /// </summary>
    public sealed class MessageReplayDetector
    {
        private readonly int m_WindowSize;
        private long m_Base;
        private readonly long[] m_Seen;
        private int m_RejectedReplays;
        private int m_RejectedTooOld;

        public MessageReplayDetector(int windowSize = 512)
        {
            if (windowSize < 8) throw new FrameworkException("windowSize must be >= 8.");
            m_WindowSize = windowSize;
            m_Seen = new long[windowSize];
        }

        public int RejectedReplayCount => m_RejectedReplays;
        public int RejectedTooOldCount => m_RejectedTooOld;

        /// <summary>检查 sequence；返回 true 表示新消息接受、false 表示拒绝（重放或太旧）。</summary>
        public bool Accept(long sequence)
        {
            if (sequence < m_Base) { m_RejectedTooOld++; return false; }
            if (sequence - m_Base >= m_WindowSize) m_Base = sequence - m_WindowSize + 1;
            // A slot has one possible occupant inside the current window. Reserve zero for empty.
            int index = (int)(sequence % m_WindowSize);
            long marker = ~sequence;
            if (m_Seen[index] == marker) { m_RejectedReplays++; return false; }
            m_Seen[index] = marker;
            return true;
        }

        public void Reset()
        {
            m_Base = 0;
            Array.Clear(m_Seen, 0, m_Seen.Length);
            m_RejectedReplays = 0;
            m_RejectedTooOld = 0;
        }
    }
}
