//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using System.Collections.Generic;

namespace EjoyFramework.Core.Timer
{
    /// <summary>
    /// 定时器管理器（完整实现）。
    /// 驱动：在 Update(deltaTime, unscaledDeltaTime) 中推进所有定时器——
    ///   缩放定时器用 deltaTime（受 Time.timeScale 影响），
    ///   非缩放定时器用 unscaledDeltaTime（真实时间），
    ///   帧定时器每次 Update 递减 1 帧。
    /// 重入安全：定时器回调里可能新增/移除其它定时器（甚至自己），因此遍历时先把当前条目拷进可复用的快照列表，
    ///   再遍历快照，回调对 m_Timers 字典的增删不会破坏本帧迭代——镜像 NetworkManager/EntityManager 的快照模式。
    /// </summary>
    internal sealed class TimerManager : FrameworkModule, ITimerManager, IFrameWaitScheduler
    {
        private readonly Dictionary<int, TimerEntry> m_Timers = new Dictionary<int, TimerEntry>();
        // 复用的快照缓冲：Update 遍历快照而非字典本身，允许回调里增删定时器而不抛 InvalidOperationException。
        private TimerEntry[] m_Snapshot = Array.Empty<TimerEntry>();
        private int m_LastTimerId;
        private bool m_IsUpdating;
        private bool m_ShuttingDown;
        private FrameWait m_Retired;

        // Priority 70：略低于 Coroutine（100），保证定时器在协程驱动之后、常规业务模块之前推进。
        public override int Priority { get { return 70; } }

        public int ActiveTimerCount { get { return m_Timers.Count; } }

        public override void Update(float deltaTime, float unscaledDeltaTime)
        {
            if (m_IsUpdating || m_Timers.Count == 0) return;

            int count = Snapshot();
            m_IsUpdating = true;
            try
            {
                for (int i = 0; i < count; i++)
                {
                    TimerEntry entry = m_Snapshot[i];
                    if (entry == null || entry.Removed) continue;
                    if (entry is FrameWait wait && wait.Token.IsCancellationRequested)
                    {
                        RemoveTimer(entry.Id);
                        continue;
                    }
                    if (entry.Paused) continue;

                    TickEntry(entry, deltaTime, unscaledDeltaTime);
                }
            }
            finally
            {
                m_IsUpdating = false;
                // 清空快照引用，避免悬挂持有已结束的回调委托。
                for (int i = 0; i < count; i++) m_Snapshot[i] = null;
                // A later snapshot entry may already have been canceled by an earlier callback.
                while (m_Retired != null)
                {
                    var retired = m_Retired;
                    m_Retired = retired.Next;
                    retired.Pool.Release(retired);
                }
            }
        }

        public override void Shutdown()
        {
            // 回调内关闭时，当前帧仍持有快照，直至 Update 的 finally 清空它。
            if (m_ShuttingDown) return;
            m_ShuttingDown = true;
            try
            {
                ClearTimers();
                if (!m_IsUpdating) m_Snapshot = Array.Empty<TimerEntry>();
                m_LastTimerId = 0;
            }
            finally { m_ShuttingDown = false; }
        }

        // ===== 增加定时器 =====

        public int AddTimer(float delaySeconds, Action onComplete, bool useUnscaledTime = false)
        {
            Framework.EnsureMainThread(nameof(AddTimer));
            if (m_ShuttingDown) return 0;
            if (float.IsNaN(delaySeconds) || float.IsInfinity(delaySeconds)) return 0;
            if (onComplete == null)
            {
                FrameworkLog.Warning("AddTimer: onComplete is null.");
                return 0;
            }

            int id = ++m_LastTimerId;
            m_Timers.Add(id, new TimerEntry
            {
                Id = id,
                Kind = TimerKind.OneShot,
                IntervalSeconds = delaySeconds < 0f ? 0f : delaySeconds,
                RemainingSeconds = delaySeconds < 0f ? 0f : delaySeconds,
                RemainingInvocations = 1,
                UseUnscaledTime = useUnscaledTime,
                Callback = onComplete,
            });
            return id;
        }

        public int AddRepeatingTimer(float intervalSeconds, Action onTick, int repeatCount = -1, bool useUnscaledTime = false)
        {
            Framework.EnsureMainThread(nameof(AddRepeatingTimer));
            if (m_ShuttingDown) return 0;
            if (onTick == null)
            {
                FrameworkLog.Warning("AddRepeatingTimer: onTick is null.");
                return 0;
            }
            if (intervalSeconds <= 0f || float.IsNaN(intervalSeconds) || float.IsInfinity(intervalSeconds))
            {
                FrameworkLog.Warning("AddRepeatingTimer: intervalSeconds must be > 0 (got {0}).", intervalSeconds);
                return 0;
            }
            if (repeatCount == 0)
            {
                FrameworkLog.Warning("AddRepeatingTimer: repeatCount of 0 never fires.");
                return 0;
            }

            int id = ++m_LastTimerId;
            m_Timers.Add(id, new TimerEntry
            {
                Id = id,
                Kind = TimerKind.Repeating,
                IntervalSeconds = intervalSeconds,
                RemainingSeconds = intervalSeconds,
                RemainingInvocations = repeatCount,
                UseUnscaledTime = useUnscaledTime,
                Callback = onTick,
            });
            return id;
        }

        public int AddFrameTimer(int frames, Action onComplete)
        {
            Framework.EnsureMainThread(nameof(AddFrameTimer));
            if (m_ShuttingDown) return 0;
            if (onComplete == null)
            {
                FrameworkLog.Warning("AddFrameTimer: onComplete is null.");
                return 0;
            }

            int id = ++m_LastTimerId;
            m_Timers.Add(id, new TimerEntry
            {
                Id = id,
                Kind = TimerKind.Frame,
                RemainingInvocations = 1,
                RemainingFrames = frames < 0 ? 0 : frames,
                Callback = onComplete,
            });
            return id;
        }

        public SingleUseOperation WaitFramesAsync(int frames = 1, CancellationToken token = default)
        {
            Framework.EnsureMainThread(nameof(WaitFramesAsync));
            var source = SingleUseSource<bool>.Rent();
            if (m_ShuttingDown || token.IsCancellationRequested) source.TrySetCanceled(token);
            else
            {
                var wait = ReferencePool.Operations<FrameWait>.Rent(out var pool);
                wait.Pool = pool;
                wait.Id = ++m_LastTimerId;
                wait.Kind = TimerKind.Frame;
                wait.RemainingFrames = Math.Max(frames, 1);
                wait.Source = source;
                wait.Token = token;
                m_Timers.Add(wait.Id, wait);
            }
            return new SingleUseOperation(source.Operation);
        }

        private void Finish(FrameWait wait, bool canceled)
        {
            var source = wait.Source;
            var token = wait.Token;
            if (m_IsUpdating)
            {
                wait.Next = m_Retired;
                m_Retired = wait;
            }
            else wait.Pool.Release(wait);

            if (canceled) source.TrySetCanceled(token);
            else source.TrySetResult(true);
        }

        // ===== 取消 / 暂停 / 查询 =====

        public bool RemoveTimer(int timerId)
        {
            Framework.EnsureMainThread(nameof(RemoveTimer));
            TimerEntry entry;
            if (!m_Timers.TryGetValue(timerId, out entry)) return false;
            // 标记 Removed 让正在进行的本帧快照遍历跳过它；同时从字典移除。
            entry.Removed = true;
            m_Timers.Remove(timerId);
            if (entry is FrameWait wait) Finish(wait, true);
            return true;
        }

        public void PauseTimer(int timerId)
        {
            Framework.EnsureMainThread(nameof(PauseTimer));
            TimerEntry entry;
            if (m_Timers.TryGetValue(timerId, out entry)) entry.Paused = true;
        }

        public void ResumeTimer(int timerId)
        {
            Framework.EnsureMainThread(nameof(ResumeTimer));
            TimerEntry entry;
            if (m_Timers.TryGetValue(timerId, out entry)) entry.Paused = false;
        }

        public bool IsTimerActive(int timerId)
        {
            return m_Timers.ContainsKey(timerId);
        }

        public void RemoveAllTimers()
        {
            Framework.EnsureMainThread(nameof(RemoveAllTimers));
            ClearTimers();
        }

        private void ClearTimers()
        {
            FrameWait pending = null;
            foreach (var entry in m_Timers.Values)
            {
                entry.Removed = true;
                if (!(entry is FrameWait wait)) continue;
                wait.Next = pending;
                pending = wait;
            }
            m_Timers.Clear();
            // Detach the entire generation before resuming callers that may add new timers.
            while (pending != null)
            {
                var wait = pending;
                pending = wait.Next;
                Finish(wait, true);
            }
        }

        // ===== 内部推进 =====

        private void TickEntry(TimerEntry entry, float deltaTime, float unscaledDeltaTime)
        {
            if (entry.Kind == TimerKind.Frame)
            {
                entry.RemainingFrames -= 1;
                if (entry.RemainingFrames > 0) return;
                if (entry is FrameWait wait)
                {
                    entry.Removed = true;
                    m_Timers.Remove(entry.Id);
                    Finish(wait, false);
                    return;
                }
                FireAndAdvance(entry);
                return;
            }

            float delta = entry.UseUnscaledTime ? unscaledDeltaTime : deltaTime;
            if (delta < 0 || float.IsNaN(delta) || float.IsInfinity(delta)) return;
            entry.RemainingSeconds -= delta;
            // 限制每帧补发量，未处理的时间差留给后续帧。
            const int maxTicksPerUpdate = 1024;
            for (int tick = 0; entry.RemainingSeconds <= 0f && tick < maxTicksPerUpdate; tick++)
            {
                FireAndAdvance(entry);
                // 回调可能移除了自己，或它已结束（OneShot / 次数用尽）。
                if (entry.Removed) return;
                if (entry.Paused)
                {
                    entry.RemainingSeconds = entry.IntervalSeconds;
                    return;
                }
                entry.RemainingSeconds += entry.IntervalSeconds;
            }
        }

        // 触发回调并推进剩余次数；次数用尽时从字典移除。
        private void FireAndAdvance(TimerEntry entry)
        {
            Action cb = entry.Callback;
            if (cb != null)
            {
                try { cb(); }
                catch (Exception ex) { FrameworkLog.Error("Timer {0} callback threw: {1}", entry.Id, ex); }
            }

            // 回调内可能已移除该定时器（RemoveTimer/RemoveAllTimers），不要再推进或重复移除。
            if (entry.Removed) return;

            if (entry.RemainingInvocations > 0)
            {
                entry.RemainingInvocations -= 1;
                if (entry.RemainingInvocations <= 0)
                {
                    entry.Removed = true;
                    m_Timers.Remove(entry.Id);
                }
            }
            // RemainingInvocations < 0 表示无限重复，不递减、不移除。
        }

        // 把当前定时器拷进复用缓冲；返回数量。遍历快照避免迭代期字典被回调改动。
        private int Snapshot()
        {
            int n = m_Timers.Count;
            if (m_Snapshot.Length < n) m_Snapshot = new TimerEntry[Math.Max(8, n * 2)];
            int i = 0;
            foreach (var kv in m_Timers) m_Snapshot[i++] = kv.Value;
            return i;
        }

        // ===== 内部数据 =====

        private enum TimerKind
        {
            OneShot,
            Repeating,
            Frame,
        }

        private sealed class FrameWait : TimerEntry, IReference
        {
            internal SingleUseSource<bool> Source;
            internal CancellationToken Token;
            internal FrameWait Next;
            internal ReferencePool.ReferenceCollection Pool;

            public void Clear()
            {
                Pool = null;
                Source = default;
                Token = default;
                Next = null;
                Paused = Removed = false;
            }
        }

        private class TimerEntry
        {
            public int Id;
            public TimerKind Kind;
            public float IntervalSeconds;          // 缩放/非缩放定时器的触发间隔。
            public float RemainingSeconds;         // 距下次触发的剩余秒数。
            public int RemainingFrames;     // 帧定时器：距触发的剩余帧数。
            public int RemainingInvocations;         // 剩余触发次数（<0 = 无限）。
            public bool UseUnscaledTime;    // true 用真实时间推进。
            public bool Paused;             // 暂停态不推进、不触发。
            public bool Removed;            // 已取消标记，供本帧快照遍历跳过。
            public Action Callback;
        }
    }
}
