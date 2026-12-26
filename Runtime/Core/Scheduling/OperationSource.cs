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
    /// <summary>First completion wins. All observers can read the same terminal result.</summary>
    public class OperationSource<T>
    {
        private readonly bool m_Defer;
        private enum Status : byte { Pending, Succeeded, Canceled, Faulted }
        private volatile Status m_Status;
        private CancellationToken m_Cancellation;
        private T m_Result;
        private ExceptionDispatchInfo m_Error;
        private Continuation m_First;
        private List<Continuation> m_Others;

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

        private readonly struct Continuation
        {
            private static readonly SendOrPostCallback s_Post = state => ((Action)state)();
            private static readonly WaitCallback s_Run = state => ((Action)state)();
            private readonly SynchronizationContext m_Context;
            internal readonly Action Callback;

            internal Continuation(Action callback, bool capture)
            {
                Callback = callback;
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
                    else Callback();
                }
                catch (Exception error)
                {
                    // A manually registered observer must not suppress the remaining observers.
                    FrameworkLog.Error("Operation continuation failed: {0}", error);
                }
            }
        }

        internal void Subscribe(Action callback, bool capture)
        {
            var next = new Continuation(callback, capture);
            lock (this)
            {
                if (!IsCompleted)
                {
                    if (m_First.Callback == null) m_First = next;
                    else (m_Others ??= new List<Continuation>()).Add(next);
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
            Continuation first;
            List<Continuation> others;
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
                foreach (var item in others) item.Invoke(m_Defer);
            return true;
        }
    }
}
