//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Runtime.CompilerServices;
using System.Threading;

namespace EjoyFramework.Core.Scheduling
{
    /// <summary>Shareable awaitable with inline synchronous results. Reading Result never blocks.</summary>
    [AsyncMethodBuilder(typeof(GameOperationBuilder<>))]
    public readonly partial struct GameOperation<T>
    {
        private readonly OperationSource<T> m_Source;
        private readonly T m_Value;

        internal GameOperation(T value) { m_Value = value; m_Source = null; }
        internal GameOperation(OperationSource<T> source) { m_Source = source; m_Value = default; }

        public bool IsCompleted => m_Source == null || m_Source.IsCompleted;
        public bool IsCanceled => m_Source?.IsCanceled == true;
        public bool IsFaulted => m_Source?.IsFaulted == true;
        public T Result => m_Source == null ? m_Value : m_Source.Read();
        public Awaiter GetAwaiter() => new Awaiter(this, true);
        public Awaiter ConfigureAwait(bool captureContext) => new Awaiter(this, captureContext);

        public readonly struct Awaiter : IOperationAwaiter
#if !UNITY_5_3_OR_NEWER
            , ISharedAwaiter
#endif
        {
            private readonly GameOperation<T> m_Operation;
            private readonly bool m_Capture;

            internal Awaiter(GameOperation<T> operation, bool capture)
            {
                m_Operation = operation;
                m_Capture = capture;
            }

            public Awaiter GetAwaiter() => this;
            public bool IsCompleted => m_Operation.IsCompleted;
            public T GetResult() => m_Operation.Result;
#if !UNITY_5_3_OR_NEWER
            void ISharedAwaiter.Subscribe(ISharedContinuation next) => Subscribe(next);
            internal void Subscribe(ISharedContinuation next)
            {
                if (m_Operation.m_Source == null) { next.Resume(); return; }
                var callback = new OperationContinuation(next, m_Capture);
                if (!m_Operation.m_Source.TrySubscribe(callback)) callback.Invoke(true);
            }
#endif
            public void OnCompleted(Action continuation) => UnsafeOnCompleted(continuation);
            public void UnsafeOnCompleted(Action continuation)
            {
                if (continuation == null) throw new ArgumentNullException(nameof(continuation));
                if (m_Operation.m_Source == null) continuation();
                else m_Operation.m_Source.Subscribe(continuation, m_Capture);
            }
        }
    }

    [AsyncMethodBuilder(typeof(GameOperationBuilder))]
    public readonly partial struct GameOperation
    {
        private readonly GameOperation<bool> m_Inner;
        private GameOperation(GameOperation<bool> inner) => m_Inner = inner;
        public static implicit operator GameOperation(GameOperation<bool> operation) => new GameOperation(operation);
        public static GameOperation Completed => default;
        public bool IsCompleted => m_Inner.IsCompleted;
        public bool IsCanceled => m_Inner.IsCanceled;
        public bool IsFaulted => m_Inner.IsFaulted;
        public Awaiter GetAwaiter() => new Awaiter(m_Inner.GetAwaiter());
        public Awaiter ConfigureAwait(bool captureContext) => new Awaiter(m_Inner.ConfigureAwait(captureContext));

        public readonly struct Awaiter : IOperationAwaiter
#if !UNITY_5_3_OR_NEWER
            , ISharedAwaiter
#endif
        {
            private readonly GameOperation<bool>.Awaiter m_Inner;
            internal Awaiter(GameOperation<bool>.Awaiter inner) => m_Inner = inner;
            public Awaiter GetAwaiter() => this;
            public bool IsCompleted => m_Inner.IsCompleted;
            public void GetResult() => m_Inner.GetResult();
#if !UNITY_5_3_OR_NEWER
            void ISharedAwaiter.Subscribe(ISharedContinuation next) => m_Inner.Subscribe(next);
#endif
            public void OnCompleted(Action continuation) => m_Inner.OnCompleted(continuation);
            public void UnsafeOnCompleted(Action continuation) => m_Inner.UnsafeOnCompleted(continuation);
        }

        /// <summary>Explicitly observe a detached operation at a void callback boundary.</summary>
        public void Forget()
        {
            if (!IsCompleted || IsFaulted) _ = ObserveAsync(this);
        }

        private static async GameOperation ObserveAsync(GameOperation operation)
        {
            try { await operation; }
            catch (OperationCanceledException) { }
            catch (Exception error) { FrameworkLog.Error("Detached operation failed: {0}", error); }
        }

        public static GameOperation<T> FromResult<T>(T value) => new GameOperation<T>(value);
        public static GameOperation<T> FromException<T>(Exception error)
        {
            var source = new OperationSource<T>();
            source.SetException(error);
            return source.Operation;
        }

        public static GameOperation<T> FromCanceled<T>(CancellationToken token)
        {
            if (!token.IsCancellationRequested) throw new ArgumentException("Expected a canceled token.", nameof(token));
            var source = new OperationSource<T>();
            source.SetCanceled(token);
            return source.Operation;
        }
    }
}
