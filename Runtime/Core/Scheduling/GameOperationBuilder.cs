//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Runtime.CompilerServices;

namespace EjoyFramework.Core.Scheduling
{
    // Only the suspended state is pooled. Shared results remain valid after every observer resumes.
    internal sealed class OperationRunner<TMachine> : IReference where TMachine : IAsyncStateMachine
    {
        private readonly Action m_Resume;
        private TMachine m_Machine;

        public OperationRunner() => m_Resume = Resume;

        internal static Action Capture(ref TMachine machine)
        {
            var runner = ReferencePool.Acquire<OperationRunner<TMachine>>();
            runner.m_Machine = machine;
            return runner.m_Resume;
        }

        private void Resume()
        {
            // Copy before returning the runner. MoveNext may synchronously suspend or reenter.
            var machine = m_Machine;
            ReferencePool.Release(this);
            machine.MoveNext();
        }

        public void Clear() => m_Machine = default;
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

        private Action Suspend<TMachine>(ref TMachine machine) where TMachine : IAsyncStateMachine
        {
            // Install the shared result before copying the state machine, including its builder.
            m_Source ??= new OperationSource<T>();
            return OperationRunner<TMachine>.Capture(ref machine);
        }

        public void AwaitOnCompleted<TAwaiter, TMachine>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : INotifyCompletion where TMachine : IAsyncStateMachine =>
            awaiter.OnCompleted(Suspend(ref machine));

        public void AwaitUnsafeOnCompleted<TAwaiter, TMachine>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : ICriticalNotifyCompletion where TMachine : IAsyncStateMachine =>
            awaiter.UnsafeOnCompleted(Suspend(ref machine));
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
