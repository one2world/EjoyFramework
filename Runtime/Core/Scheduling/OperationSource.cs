//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Runtime.ExceptionServices;
using System.Threading;

namespace EjoyFramework.Core.Scheduling
{
    // Pooled runners are safe only with framework awaiters that guarantee exactly one invocation.
    internal interface IOperationAwaiter : System.Runtime.CompilerServices.ICriticalNotifyCompletion { }

    internal readonly struct OperationContinuation
    {
        private static readonly SendOrPostCallback s_Post = InvokeOnTarget;
        private static readonly WaitCallback s_Run = InvokeOnTarget;
        [ThreadStatic] private static int s_Depth;
        [ThreadStatic] private static Queue<Action> s_Overflow;
        private readonly SynchronizationContext m_Context;
        internal readonly Action Callback;

        internal OperationContinuation(Action callback, bool capture)
        {
            Callback = callback ?? throw new ArgumentNullException(nameof(callback));
            var context = capture ? SynchronizationContext.Current : null;
            m_Context = context?.GetType() == typeof(SynchronizationContext) ? null : context;
        }

        internal void Invoke(bool defer)
        {
            try
            {
                if (m_Context != null && (defer || m_Context != SynchronizationContext.Current))
                    m_Context.Post(s_Post, Callback);
                else if (defer) ThreadPool.QueueUserWorkItem(s_Run, Callback);
                else InvokeOnTarget(Callback);
            }
            catch (Exception error)
            {
                // A disposed dispatch target must not prevent other subscribers from being notified.
                FrameworkLog.Error("Operation dispatch failed: {0}", error);
            }
        }

        // Limit nested synchronous completions without switching threads or delaying a frame.
        private static void InvokeOnTarget(object state)
        {
            var callback = (Action)state;
            if (s_Depth >= 32)
            {
                (s_Overflow ??= new Queue<Action>()).Enqueue(callback);
                return;
            }

            s_Depth++;
            try
            {
                Run(callback);
                if (s_Depth == 1 && s_Overflow != null)
                    while (s_Overflow.Count != 0) Run(s_Overflow.Dequeue());
            }
            finally { s_Depth--; }
        }

        private static void Run(Action callback)
        {
            try { callback(); }
            catch (Exception error) { FrameworkLog.Error("Operation continuation failed: {0}", error); }
        }
    }

    /// <summary>First completion wins. All observers can read the same terminal result.</summary>
    public class OperationSource<T>
    {
        private readonly bool m_Defer;
        private enum Status : byte { Pending, Succeeded, Canceled, Faulted }
        private volatile Status m_Status;
        private CancellationToken m_Cancellation;
        private T m_Result;
        private ExceptionDispatchInfo m_Error;
        private OperationContinuation m_First;
        private List<OperationContinuation> m_Others;

        public OperationSource(bool deferContinuations = false) => m_Defer = deferContinuations;
        public GameOperation<T> Operation => new GameOperation<T>(this);
        internal bool IsCompleted => m_Status != Status.Pending;
        internal bool IsCanceled => m_Status == Status.Canceled;
        internal bool IsFaulted => m_Status == Status.Faulted;

        internal T Read()
        {
            if (!IsCompleted) throw new InvalidOperationException("Operation still pending.");
            m_Error?.Throw();
            if (IsCanceled) throw new OperationCanceledException(m_Cancellation);
            return m_Result;
        }

        internal void Subscribe(Action callback, bool capture)
        {
            var next = new OperationContinuation(callback, capture);
            lock (this)
            {
                if (!IsCompleted)
                {
                    if (m_First.Callback == null) m_First = next;
                    else (m_Others ??= ListPool<OperationContinuation>.Get()).Add(next);
                    return;
                }
            }
            next.Invoke(true);
        }

        public void SetResult(T result)
        {
            if (!TrySetResult(result)) throw new InvalidOperationException("Operation already completed.");
        }

        public void SetException(Exception error)
        {
            if (!TrySetException(error)) throw new InvalidOperationException("Operation already completed.");
        }

        public void SetCanceled(CancellationToken token = default)
        {
            if (!TrySetCanceled(token)) throw new InvalidOperationException("Operation already completed.");
        }

        public bool TrySetResult(T result) => Complete(Status.Succeeded, result);
        public bool TrySetException(Exception error) =>
            Complete(error is OperationCanceledException ? Status.Canceled : Status.Faulted, default,
                ExceptionDispatchInfo.Capture(error ?? throw new ArgumentNullException(nameof(error))));
        public bool TrySetCanceled(CancellationToken token = default) => Complete(Status.Canceled, default, cancellation: token);

        private bool Complete(Status status, T result, ExceptionDispatchInfo error = null, CancellationToken cancellation = default)
        {
            OperationContinuation first;
            List<OperationContinuation> others;
            lock (this)
            {
                if (IsCompleted) return false;
                m_Result = result;
                m_Error = error;
                first = m_First;
                others = m_Others;
                m_First = default;
                m_Others = null;
                m_Cancellation = cancellation;
                m_Status = status;
            }
            if (first.Callback != null) first.Invoke(m_Defer);
            if (others != null)
            {
                try { foreach (var item in others) item.Invoke(m_Defer); }
                finally { ListPool<OperationContinuation>.Release(others); }
            }
            return true;
        }
    }
}
