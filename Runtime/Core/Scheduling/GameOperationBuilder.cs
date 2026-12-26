//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Runtime.CompilerServices;
using System.Threading;

namespace EjoyFramework.Core.Scheduling
{
    // Only the suspended state is pooled. Shared results remain valid after every observer resumes.
    internal sealed class OperationRunner<TMachine> : IReference where TMachine : IAsyncStateMachine
    {
        private readonly Action ResumeAction;
        private TMachine m_Machine;

        private int m_ForeignState;

        public OperationRunner() => ResumeAction = Resume;

        private static OperationRunner<TMachine> Capture<TAwaiter>(ref TMachine machine)
        {
            // Foreign awaiters can retain a callback after throwing during registration.
            // Never expose a reusable runner to them.
            var runner = AwaiterTraits<TAwaiter>.Trusted
                ? ReferencePool.Acquire<OperationRunner<TMachine>>()
                : new OperationRunner<TMachine> { m_ForeignState = 1 };
            runner.m_Machine = machine;
            return runner;
        }

        internal static void Await<TAwaiter>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : INotifyCompletion
        {
            var runner = Capture<TAwaiter>(ref machine);
            try { awaiter.OnCompleted(runner.ResumeAction); }
            catch { runner.RegistrationFailed(); throw; }
        }

        internal static void AwaitUnsafe<TAwaiter>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : ICriticalNotifyCompletion
        {
            var runner = Capture<TAwaiter>(ref machine);
            try { awaiter.UnsafeOnCompleted(runner.ResumeAction); }
            catch { runner.RegistrationFailed(); throw; }
        }

        private void Resume()
        {
            // Copy before returning the runner. MoveNext may synchronously suspend or reenter.
            bool pooled = m_ForeignState == 0;
            if (!pooled && Interlocked.Exchange(ref m_ForeignState, 2) != 1) return;
            var machine = m_Machine;
            if (pooled) ReferencePool.Release(this);
            else Clear();
            machine.MoveNext();
        }

        private void RegistrationFailed()
        {
            if (Interlocked.CompareExchange(ref m_ForeignState, 2, 1) == 1) Clear();
        }

        public void Clear() => m_Machine = default;
    }

    internal static class AwaiterTraits<TAwaiter>
    {
        internal static readonly bool Trusted = typeof(IOperationAwaiter).IsAssignableFrom(typeof(TAwaiter));
    }

    public struct GameOperationBuilder<T>
    {
        private OperationSource<T> m_Source;
        private T m_Result;

        public static GameOperationBuilder<T> Create() => default;
        public GameOperation<T> Task => m_Source == null ? GameOperation.FromResult(m_Result) : m_Source.Operation;
        public void Start<TMachine>(ref TMachine machine) where TMachine : IAsyncStateMachine => machine.MoveNext();
        public void SetStateMachine(IAsyncStateMachine machine) { }

        public void SetResult(T value)
        {
            if (m_Source == null) m_Result = value;
            else m_Source.SetResult(value);
        }

        public void SetException(Exception error) => (m_Source ??= new OperationSource<T>()).SetException(error);

        public void AwaitOnCompleted<TAwaiter, TMachine>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : INotifyCompletion where TMachine : IAsyncStateMachine
        {
            m_Source ??= new OperationSource<T>();
            OperationRunner<TMachine>.Await(ref awaiter, ref machine);
        }

        public void AwaitUnsafeOnCompleted<TAwaiter, TMachine>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : ICriticalNotifyCompletion where TMachine : IAsyncStateMachine
        {
            m_Source ??= new OperationSource<T>();
            OperationRunner<TMachine>.AwaitUnsafe(ref awaiter, ref machine);
        }
    }

    public struct GameOperationBuilder
    {
        private GameOperationBuilder<bool> m_Inner;
        public static GameOperationBuilder Create() => default;
        public GameOperation Task => m_Inner.Task;
        public void Start<TMachine>(ref TMachine machine) where TMachine : IAsyncStateMachine => machine.MoveNext();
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
