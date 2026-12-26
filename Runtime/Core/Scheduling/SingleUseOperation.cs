//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Runtime.CompilerServices;
using System.Runtime.ExceptionServices;
using System.Threading;

namespace EjoyFramework.Core.Scheduling
{
    /// <summary>A pooled signal with one consumer. Await it once or preserve it for sharing.</summary>
    [AsyncMethodBuilder(typeof(SingleUseOperationBuilder))]
    public readonly struct SingleUseOperation
    {
        private readonly SingleUseOperation<bool> m_Inner;
        internal SingleUseOperation(SingleUseOperation<bool> inner) => m_Inner = inner;
        public bool IsCompleted => m_Inner.IsCompleted;
        public static SingleUseOperation Completed => new SingleUseOperation(SingleUseOperation<bool>.FromResult(true));

        /// <summary>Consume both started operations, even on failure. Faults take precedence over cancellation.</summary>
        public static async SingleUseOperation WhenAll(SingleUseOperation first, SingleUseOperation second)
        {
            Exception failure = null;
            try { await first; }
            catch (Exception error) { failure = error; }
            try { await second; }
            catch (Exception error)
            {
                if (failure == null || failure is OperationCanceledException) failure = error;
            }
            if (failure != null) ExceptionDispatchInfo.Capture(failure).Throw();
        }

        public GameOperation Preserve() => m_Inner.Preserve();
        public Awaiter GetAwaiter() => new Awaiter(m_Inner.GetAwaiter());

        public readonly struct Awaiter : IOperationAwaiter
        {
            private readonly SingleUseOperation<bool>.Awaiter m_Inner;
            internal Awaiter(SingleUseOperation<bool>.Awaiter inner) => m_Inner = inner;
            public bool IsCompleted => m_Inner.IsCompleted;
            public void GetResult() => m_Inner.GetResult();
            public void OnCompleted(Action continuation) => m_Inner.OnCompleted(continuation);
            public void UnsafeOnCompleted(Action continuation) => m_Inner.UnsafeOnCompleted(continuation);
        }
    }

    /// <summary>
    /// A single consumer owns the result until GetResult returns it to the pool.
    /// Use Preserve before sharing. Copies do not grant additional consumers.
    /// </summary>
    [AsyncMethodBuilder(typeof(SingleUseOperationBuilder<>))]
    public readonly struct SingleUseOperation<T>
    {
        private readonly SingleUseSource<T> m_Source;
        private readonly T m_Value;
        private readonly bool m_Inline;

        internal SingleUseOperation(SingleUseSource<T> source)
        {
            m_Source = source;
            m_Value = default;
            m_Inline = false;
        }

        private SingleUseOperation(T value)
        {
            m_Source = default;
            m_Value = value;
            m_Inline = true;
        }

        public static SingleUseOperation<T> FromResult(T value) => new SingleUseOperation<T>(value);
        public bool IsCompleted => m_Inline || m_Source.IsCompleted;
        public async GameOperation<T> Preserve() => await this;

        public Awaiter GetAwaiter()
        {
            if (!m_Inline) m_Source.Claim();
            return new Awaiter(this);
        }

        public readonly struct Awaiter : IOperationAwaiter
        {
            private readonly SingleUseOperation<T> m_Operation;
            internal Awaiter(SingleUseOperation<T> operation) => m_Operation = operation;
            public bool IsCompleted => m_Operation.IsCompleted;
            public T GetResult() => m_Operation.m_Inline ? m_Operation.m_Value : m_Operation.m_Source.Consume();
            public void OnCompleted(Action continuation) => UnsafeOnCompleted(continuation);
            public void UnsafeOnCompleted(Action continuation)
            {
                var next = new OperationContinuation(continuation, true);
                if (m_Operation.m_Inline) next.Invoke(false);
                else m_Operation.m_Source.Subscribe(next);
            }
        }
    }

    /// <summary>Copy the versioned producer into callbacks. A late completion returns false.</summary>
    public readonly struct SingleUseSource<T>
    {
        private sealed class Slot : IReference, IDispatchFailure, IRejectedRental
        {
            internal ReferencePool.ReferenceCollection Pool;
            internal OperationGate Gate;
            internal long Version;
            void IDispatchFailure.Reject(Exception error) =>
                new SingleUseSource<T>(this, Volatile.Read(ref Version) & ~ClaimBit).TrySetException(error);

            public void Retire(long version)
            {
                Gate.Enter();
                try
                {
                    if (Version != (version | ClaimBit)) return;
                    Invalidate();
                }
                finally { Gate.Exit(); }
                Pool.Release(this);
            }
            // Low bits: 00 retired, 01 open, 11 claimed. Claim competes atomically
            // with abandonment without taking a monitor on every GetAwaiter.
            internal void Invalidate() => Volatile.Write(ref Version, unchecked((Version | ClaimBit) + 1));
            internal bool Deferred, Canceled;
            internal volatile bool Completed;
            internal T Value;
            internal CancellationToken Token;
            internal ExceptionDispatchInfo Error;
            internal OperationContinuation Next;

            public void Clear()
            {
                Pool = null;
                Value = default;
                Token = default;
                Error = null;
                Next = default;
                Completed = Canceled = false;
            }
        }

        private const long ClaimBit = 2;
        private readonly Slot m_Slot;
        private readonly long m_Version;

        private SingleUseSource(Slot slot, long version)
        {
            m_Slot = slot;
            m_Version = version;
        }

        public static SingleUseSource<T> Rent(bool deferContinuations = false)
        {
            var slot = ReferencePool.Operations<Slot>.Rent(out var pool);
            slot.Pool = pool;
            slot.Deferred = deferContinuations;
            long version = unchecked(slot.Version + 1);
            Volatile.Write(ref slot.Version, version);
            return new SingleUseSource<T>(slot, version);
        }

        internal IDispatchFailure FailureTarget => m_Slot;
        internal bool Initialized => m_Slot != null;
        private bool Current => (Volatile.Read(ref m_Slot.Version) & ~ClaimBit) == m_Version;
        private Slot Storage => m_Slot ?? throw new InvalidOperationException("Uninitialized operation.");
        public SingleUseOperation<T> Operation => new SingleUseOperation<T>(this);

        internal bool IsCompleted
        {
            get
            {
                bool ready = Storage.Completed;
                Validate();
                return ready;
            }
        }

        private void Validate()
        {
            if (!Current) throw new InvalidOperationException("The operation has already been consumed or abandoned.");
        }

        internal void Claim()
        {
            if (Interlocked.CompareExchange(ref Storage.Version, m_Version | ClaimBit, m_Version) != m_Version)
                throw new InvalidOperationException("Only one await is allowed. Use Preserve before sharing.");
        }

        internal void Subscribe(OperationContinuation next)
        {
            Storage.Gate.Enter();
            try
            {
                Validate();
                if (m_Slot.Next.Callback != null) throw new InvalidOperationException("Continuation already registered.");
                m_Slot.Next = next;
                if (!m_Slot.Completed) return;
            }
            finally { m_Slot.Gate.Exit(); }
            next.Invoke(true, m_Slot, m_Version);
        }

        public bool TrySetResult(T value) => Complete(value, null, false, default);
        public bool TrySetCanceled(CancellationToken token = default) => Complete(default, null, true, token);
        public bool TrySetException(Exception error) =>
            Complete(default, error ?? throw new ArgumentNullException(nameof(error)), false, default);

        private bool Complete(T value, Exception error, bool canceled, CancellationToken token)
        {
            OperationContinuation next;
            bool defer;
            Storage.Gate.Enter();
            try
            {
                if (!Current || m_Slot.Completed) return false;
                m_Slot.Value = value;
                m_Slot.Error = error == null ? null : ExceptionDispatchInfo.Capture(error);
                m_Slot.Canceled = canceled;
                m_Slot.Token = token;
                m_Slot.Completed = true;
                next = m_Slot.Next;
                defer = m_Slot.Deferred;
            }
            finally { m_Slot.Gate.Exit(); }
            // GetResult can return the slot to the pool from inside this call.
            if (next.Callback != null) next.Invoke(defer, m_Slot, m_Version);
            return true;
        }

        /// <summary>Release an unpublished operation when producer setup throws before await.</summary>
        public bool TryAbandon()
        {
            Storage.Gate.Enter();
            try
            {
                if (Interlocked.CompareExchange(ref m_Slot.Version, unchecked(m_Version + 3), m_Version) != m_Version)
                    return false;
            }
            finally { m_Slot.Gate.Exit(); }
            m_Slot.Pool.Release(m_Slot);
            return true;
        }

        internal T Consume()
        {
            Storage.Gate.Enter();
            try
            {
                Validate();
                if (!m_Slot.Completed) throw new InvalidOperationException("Operation still pending.");
                m_Slot.Invalidate();
            }
            finally { m_Slot.Gate.Exit(); }
            try
            {
                m_Slot.Error?.Throw();
                if (m_Slot.Canceled) throw new OperationCanceledException(m_Slot.Token);
                return m_Slot.Value;
            }
            finally { m_Slot.Pool.Release(m_Slot); }
        }
    }

    public struct SingleUseOperationBuilder<T>
    {
        private SingleUseSource<T> m_Source;
        private T m_Value;

        public static SingleUseOperationBuilder<T> Create() => default;
        public SingleUseOperation<T> Task => m_Source.Initialized ? m_Source.Operation : SingleUseOperation<T>.FromResult(m_Value);
        public void Start<TMachine>(ref TMachine machine) where TMachine : IAsyncStateMachine => OperationExecution<TMachine>.Start(ref machine);
        public void SetStateMachine(IAsyncStateMachine machine) { }

        public void SetResult(T result)
        {
            if (m_Source.Initialized) m_Source.TrySetResult(result);
            else m_Value = result;
        }

        public void SetException(Exception error)
        {
            EnsureSource();
            m_Source.TrySetException(error);
        }

        private void EnsureSource()
        {
            if (!m_Source.Initialized) m_Source = SingleUseSource<T>.Rent();
        }

        public void AwaitOnCompleted<TAwaiter, TMachine>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : INotifyCompletion where TMachine : IAsyncStateMachine
        {
            EnsureSource();
            OperationRunner<TMachine>.Await(ref awaiter, ref machine, m_Source.FailureTarget);
        }

        public void AwaitUnsafeOnCompleted<TAwaiter, TMachine>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : ICriticalNotifyCompletion where TMachine : IAsyncStateMachine
        {
            EnsureSource();
            OperationRunner<TMachine>.AwaitUnsafe(ref awaiter, ref machine, m_Source.FailureTarget);
        }
    }

    public struct SingleUseOperationBuilder
    {
        private SingleUseOperationBuilder<bool> m_Inner;
        public static SingleUseOperationBuilder Create() => default;
        public SingleUseOperation Task => new SingleUseOperation(m_Inner.Task);
        public void Start<TMachine>(ref TMachine machine) where TMachine : IAsyncStateMachine => OperationExecution<TMachine>.Start(ref machine);
        public void SetStateMachine(IAsyncStateMachine machine) { }
        public void SetResult() => m_Inner.SetResult(true);
        public void SetException(Exception error) => m_Inner.SetException(error);

        public void AwaitOnCompleted<TAwaiter, TMachine>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : INotifyCompletion where TMachine : IAsyncStateMachine =>
            m_Inner.AwaitOnCompleted(ref awaiter, ref machine);

        public void AwaitUnsafeOnCompleted<TAwaiter, TMachine>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : ICriticalNotifyCompletion where TMachine : IAsyncStateMachine =>
            m_Inner.AwaitUnsafeOnCompleted(ref awaiter, ref machine);
    }
}
