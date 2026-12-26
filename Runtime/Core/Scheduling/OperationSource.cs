//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Runtime.ExceptionServices;
using System.Threading;
#if UNITY_5_3_OR_NEWER
using ContinuationTarget = System.Action;
#else
using ContinuationTarget = System.Object;
#endif

namespace EjoyFramework.Core.Scheduling
{
    // Pooled runners are safe only with framework awaiters that guarantee exactly one invocation.
    internal interface IOperationAwaiter : System.Runtime.CompilerServices.ICriticalNotifyCompletion { }

    internal interface IRejectedRental { void Retire(long version); }

    internal interface IDispatchFailure
    {
        void Reject(Exception error);
    }

    internal readonly struct OperationContinuation
    {
        private static readonly SendOrPostCallback s_Post = state => ((Posted)state).Deliver();
        private static readonly WaitCallback s_Run = InvokeOnTarget;
        [ThreadStatic] private static int s_Depth;
        [ThreadStatic] private static Queue<ContinuationTarget> s_Overflow;
        private static readonly HashSet<Posted> s_Posted = new HashSet<Posted>();
        private static int s_Epoch;
        private readonly int m_Epoch;
        private readonly SynchronizationContext m_Context;
        internal readonly ContinuationTarget Callback;

#if !UNITY_5_3_OR_NEWER
        internal OperationContinuation(Action callback, bool capture) : this((object)callback, capture) { }
        internal OperationContinuation(ISharedContinuation callback, bool capture) : this((object)callback, capture) { }

        private OperationContinuation(object callback, bool capture)
#else
        internal OperationContinuation(Action callback, bool capture)
#endif
        {
            Callback = callback ?? throw new ArgumentNullException(nameof(callback));
            m_Epoch = Volatile.Read(ref s_Epoch);
            var context = capture ? SynchronizationContext.Current : null;
            m_Context = context?.GetType() == typeof(SynchronizationContext) ? null : context;
        }

        // A context can enqueue and then throw. The posted object, never a recycled
        // state machine, arbitrates delivery versus rejection.
        private sealed class Posted
        {
            private ContinuationTarget m_Callback;
            private IRejectedRental m_Rental;
            private readonly long m_Version;

            internal Posted(ContinuationTarget callback, IRejectedRental rental, long version)
            {
                m_Callback = callback;
                m_Rental = rental;
                m_Version = version;
            }

            internal void Deliver()
            {
                lock (s_Posted)
                    if (!s_Posted.Remove(this)) return;
                var callback = m_Callback;
                m_Callback = null;
                m_Rental = null;
                InvokeOnTarget(callback);
            }

            internal void Reject(Exception error)
            {
                var callback = m_Callback;
                var rental = m_Rental;
                m_Callback = null;
                m_Rental = null;
                RejectCallback(callback, rental, m_Version, error);
            }
        }

        internal static void EndSession()
        {
            Posted[] pending;
            lock (s_Posted)
            {
                Interlocked.Increment(ref s_Epoch);
                if (s_Posted.Count == 0) return;
                pending = new Posted[s_Posted.Count];
                s_Posted.CopyTo(pending);
                s_Posted.Clear();
            }
            foreach (var item in pending) item.Reject(new OperationCanceledException("Framework shut down."));
        }

        private static void RejectCallback(ContinuationTarget callback, IRejectedRental rental, long version, Exception error)
        {
#if UNITY_5_3_OR_NEWER
            var target = callback.Target;
#else
            var target = callback is Action action ? action.Target : callback;
#endif
            if (target is IDispatchFailure runner)
            {
                rental?.Retire(version);
                runner.Reject(error);
            }
            else if (!(error is OperationCanceledException)) FrameworkLog.Error("Operation dispatch failed: {0}", error);
        }

        internal void Invoke(bool defer, IRejectedRental rental = null, long version = 0)
        {
            if (m_Context != null && m_Epoch != Volatile.Read(ref s_Epoch))
            {
                RejectCallback(Callback, rental, version, new OperationCanceledException("Framework session ended."));
                return;
            }
            if (m_Context != null && (defer || m_Context != SynchronizationContext.Current))
            {
                var posted = new Posted(Callback, rental, version);
                bool current;
                lock (s_Posted)
                {
                    current = m_Epoch == s_Epoch;
                    if (current) s_Posted.Add(posted);
                }
                if (!current) { posted.Reject(new OperationCanceledException("Framework session ended.")); return; }
                try { m_Context.Post(s_Post, posted); }
                catch (Exception error)
                {
                    lock (s_Posted)
                        if (!s_Posted.Remove(posted)) return;
                    posted.Reject(error);
                }
            }
            else if (defer)
            {
                try
                {
                    if (!ThreadPool.QueueUserWorkItem(s_Run, Callback))
                        throw new InvalidOperationException("Thread pool rejected continuation.");
                }
                catch (Exception error) { RejectCallback(Callback, rental, version, error); }
            }
            else InvokeOnTarget(Callback);
        }

        // Limit nested synchronous completions without switching threads or delaying a frame.
        private static void InvokeOnTarget(object state)
        {
            var callback = (ContinuationTarget)state;
            if (s_Depth >= 32)
            {
                (s_Overflow ??= new Queue<ContinuationTarget>()).Enqueue(callback);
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

        private static void Run(ContinuationTarget callback)
        {
            try
            {
#if UNITY_5_3_OR_NEWER
                callback();
#else
                if (callback is Action action) action();
                else ((ISharedContinuation)callback).Resume();
#endif
            }
            catch (Exception error) { FrameworkLog.Error("Operation continuation failed: {0}", error); }
        }
    }

    /// <summary>First completion wins. All observers can read the same terminal result.</summary>
    public class OperationSource<T> : IDispatchFailure
    {
        private OperationGate m_Gate;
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
            if (!TrySubscribe(next)) next.Invoke(true);
        }

        internal bool TrySubscribe(OperationContinuation next)
        {
            m_Gate.Enter();
            try
            {
                if (IsCompleted) return false;
                if (m_First.Callback == null) m_First = next;
                else (m_Others ??= ListPool<OperationContinuation>.Get()).Add(next);
                return true;
            }
            finally { m_Gate.Exit(); }
        }

        // Race combinators detach only their own listener. Completion may already own
        // a snapshot, in which case its callback arbitrates via the same winner flag.
        internal void Unsubscribe(Action callback)
        {
            m_Gate.Enter();
            try
            {
                if (ReferenceEquals(m_First.Callback, callback))
                {
                    if (m_Others == null) { m_First = default; return; }
                    m_First = m_Others[0];
                    m_Others.RemoveAt(0);
                }
                else if (m_Others != null)
                {
                    for (int i = 0; i < m_Others.Count; i++)
                    {
                        if (!ReferenceEquals(m_Others[i].Callback, callback)) continue;
                        m_Others.RemoveAt(i);
                        break;
                    }
                }
                if (m_Others != null && m_Others.Count == 0)
                {
                    ListPool<OperationContinuation>.Release(m_Others);
                    m_Others = null;
                }
            }
            finally { m_Gate.Exit(); }
        }

        void IDispatchFailure.Reject(Exception error) => TrySetException(error);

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
            m_Gate.Enter();
            try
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
            finally { m_Gate.Exit(); }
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
