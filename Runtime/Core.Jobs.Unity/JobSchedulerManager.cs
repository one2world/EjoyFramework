//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Collections;
using System.Collections.Generic;
using Unity.Collections;
using Unity.Jobs;

using EjoyFramework.Core;
namespace EjoyFramework.Core.Jobs.Unity
{
    /// <summary>
    /// Job 调度管理器。封装 Unity C# Job System 的常见样板（见 <see cref="IJobSchedulerManager"/>）。
    /// 作为 FrameworkModule 接入：每帧 <see cref="LateUpdate"/> 统一完成本帧登记的延迟句柄，实现"早调度、晚完成"。
    /// </summary>
    public sealed class JobSchedulerManager : FrameworkModule, IJobSchedulerManager
    {
        // 本帧登记、待 LateUpdate 完成的句柄。每帧末清空。
        private readonly List<JobHandle> m_Pending = new List<JobHandle>(32);
        // 正在经由 WaitFor / WaitForAsync 跨帧等待的句柄，Shutdown 时兜底完成。
        private readonly List<JobHandle> m_ActiveWaits = new List<JobHandle>(8);

        /// <summary>构造管理器。</summary>
        public JobSchedulerManager()
        {
        }

        /// <summary>最低优先级：Update 末尾统一刷出本帧调度的批处理 Job，LateUpdate 末尾统一收口。</summary>
        public override int Priority
        {
            get { return int.MinValue; }
        }

        /// <inheritdoc />
        public int PendingCount
        {
            get { return m_Pending.Count; }
        }

        /// <summary>刷出本帧调度的批处理 Job，让 Worker 线程尽早开始执行。</summary>
        public override void Update(float elapseSeconds, float realElapseSeconds)
        {
            if (m_Pending.Count > 0 || m_ActiveWaits.Count > 0)
            {
                JobHandle.ScheduleBatchedJobs();
            }
        }

        /// <summary>帧末统一完成所有登记的延迟句柄。</summary>
        public override void LateUpdate(float elapseSeconds, float realElapseSeconds)
        {
            CompleteAll();
        }

        /// <summary>关闭模块：完成并清空所有登记句柄与跨帧等待句柄，避免遗留未完成的 Job。</summary>
        public override void Shutdown()
        {
            CompleteAll();
            int waitCount = m_ActiveWaits.Count;
            for (int i = 0; i < waitCount; i++)
            {
                try
                {
                    m_ActiveWaits[i].Complete();
                }
                catch (System.Exception ex)
                {
                    FrameworkLog.Error("JobSchedulerManager: Shutdown active wait Complete threw: {0}", ex);
                }
            }
            m_ActiveWaits.Clear();
        }

        /// <inheritdoc />
        public void CompleteInLateUpdate(JobHandle handle)
        {
            RequireMainThread(nameof(CompleteInLateUpdate));
            // default(JobHandle) 视为已完成，无需登记。
            if (handle.Equals(default(JobHandle)))
            {
                return;
            }
            m_Pending.Add(handle);
        }

        /// <inheritdoc />
        public void CompleteAll()
        {
            RequireMainThread(nameof(CompleteAll));
            int count = m_Pending.Count;
            if (count == 0)
            {
                return;
            }

            // 按当前快照数量逐个 Complete 再移除已处理前缀，避免异常或重入误删新登记句柄。
            for (int i = 0; i < count; i++)
            {
                try
                {
                    m_Pending[i].Complete();
                }
                catch (System.Exception ex)
                {
                    FrameworkLog.Error("JobSchedulerManager: JobHandle.Complete threw: {0}", ex);
                }
            }
            m_Pending.RemoveRange(0, count);
        }

        /// <inheritdoc />
        public JobHandle Combine(JobHandle a, JobHandle b)
        {
            RequireMainThread(nameof(Combine));
            return JobHandle.CombineDependencies(a, b);
        }

        /// <inheritdoc />
        public JobHandle Combine(JobHandle a, JobHandle b, JobHandle c)
        {
            RequireMainThread(nameof(Combine));
            return JobHandle.CombineDependencies(a, b, c);
        }

        /// <inheritdoc />
        public JobHandle Combine(params JobHandle[] handles)
        {
            RequireMainThread(nameof(Combine));
            if (handles == null || handles.Length == 0)
            {
                return default;
            }
            if (handles.Length == 1)
            {
                return handles[0];
            }
            if (handles.Length == 2)
            {
                return JobHandle.CombineDependencies(handles[0], handles[1]);
            }

            var array = new NativeArray<JobHandle>(handles.Length, Allocator.Temp);
            try
            {
                for (int i = 0; i < handles.Length; i++)
                {
                    array[i] = handles[i];
                }
                return JobHandle.CombineDependencies(array);
            }
            finally
            {
                array.Dispose();
            }
        }

        /// <inheritdoc />
        public IEnumerator WaitFor(JobHandle handle)
        {
            RequireMainThread(nameof(WaitFor));
            return WaitForRoutine(handle);
        }

        private IEnumerator WaitForRoutine(JobHandle handle)
        {
            m_ActiveWaits.Add(handle);
            try
            {
                JobHandle.ScheduleBatchedJobs();
                while (!handle.IsCompleted)
                {
                    yield return null;
                }
            }
            finally
            {
                RemoveActiveWait(handle);
                // 即使协程被提前中止或 Dispose，也必须在主线程 Complete 以释放安全系统锁。
                if (Framework.IsMainThread())
                {
                    handle.Complete();
                }
            }
        }

#if UNITY_2023_1_OR_NEWER
        /// <inheritdoc />
        public async UnityEngine.Awaitable WaitForAsync(JobHandle handle, System.Threading.CancellationToken cancellationToken = default)
        {
            RequireMainThread(nameof(WaitForAsync));
            m_ActiveWaits.Add(handle);
            try
            {
                JobHandle.ScheduleBatchedJobs();
                while (!handle.IsCompleted)
                {
                    cancellationToken.ThrowIfCancellationRequested();
                    await UnityEngine.Awaitable.NextFrameAsync(cancellationToken);
                }
            }
            finally
            {
                RemoveActiveWait(handle);
                // 保证取消/异常展开时安全完成句柄，使调用方 finally 中释放 NativeArray 不会触发 UAF。
                if (Framework.IsMainThread())
                {
                    handle.Complete();
                }
            }
        }
#endif

        private void RemoveActiveWait(JobHandle handle)
        {
            for (int i = m_ActiveWaits.Count - 1; i >= 0; i--)
            {
                if (m_ActiveWaits[i].Equals(handle))
                {
                    m_ActiveWaits.RemoveAt(i);
                    return;
                }
            }
        }

        // 常编译主线程守卫（不受 DEVELOPMENT_BUILD / DEBUG 裁剪），防止 Release 下跨线程污染 m_Pending 或吞掉 UnityException。
        private static void RequireMainThread(string apiName)
        {
            if (!Framework.IsMainThread())
            {
                throw new FrameworkException(string.Format(
                    "JobSchedulerManager.{0} must be called from main thread (main={1}, current={2}).",
                    apiName, Framework.MainThreadId, System.Threading.Thread.CurrentThread.ManagedThreadId));
            }
        }
    }
}
