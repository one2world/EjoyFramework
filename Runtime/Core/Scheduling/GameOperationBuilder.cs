//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Runtime.CompilerServices;
using System.Threading;

namespace EjoyFramework.Core.Scheduling
{
    // Capture and restore ambient state at both boundaries. The initial call must copy
    // the builder back because the compiler reads its result immediately after Start.
    internal static class OperationExecution<TMachine> where TMachine : IAsyncStateMachine
    {
        private sealed class Frame
        {
            internal TMachine Machine;
            internal SynchronizationContext Scheduler;
        }

        [ThreadStatic] private static Frame s_Spare;
        private static readonly ContextCallback s_Move = Move;

        private static void Move(object state)
        {
            var frame = (Frame)state;
            // ExecutionContext on Mono may include the original SynchronizationContext.
            // ConfigureAwait(false) must still use the scheduler on the completing thread.
            if (SynchronizationContext.Current != frame.Scheduler)
                SynchronizationContext.SetSynchronizationContext(frame.Scheduler);
            frame.Machine.MoveNext();
        }

        internal static void Start(ref TMachine machine) => Run(ref machine, OperationContext.Capture());

        internal static void Run(ref TMachine machine, ExecutionContext context)
        {
            if (context == null)
            {
                machine.MoveNext();
                return;
            }
            var frame = s_Spare ?? new Frame();
            s_Spare = null;
            frame.Machine = machine;
            frame.Scheduler = SynchronizationContext.Current;
            bool previous = OperationContext.Flow;
            OperationContext.Flow = true;
            try { ExecutionContext.Run(context, s_Move, frame); }
            finally
            {
                OperationContext.Flow = previous;
                machine = frame.Machine;
                frame.Machine = default;
                frame.Scheduler = null;
                s_Spare = frame;
            }
        }
    }

    public static class OperationContext
    {
        // Mono copies the execution context on each capture. Keep frame-driven methods
        // allocation-free; opt into logical context at the root of a Unity request.
        [ThreadStatic] internal static bool Flow;

        internal static ExecutionContext Capture()
        {
#if UNITY_5_3_OR_NEWER
            if (!Flow) return null;
#endif
            return ExecutionContext.Capture();
        }

        /// <summary>Start an async method with isolated AsyncLocal state, including its resumptions.</summary>
        public static TResult RunIsolated<TResult>(Func<TResult> start)
        {
            if (start == null) throw new ArgumentNullException(nameof(start));
            bool previous = Flow;
            Flow = true;
            try { return start(); }
            finally { Flow = previous; }
        }
    }

    // Only the suspended state is pooled. Shared results remain valid after every observer resumes.
    internal sealed class OperationRunner<TMachine> : IReference, IDispatchFailure where TMachine : IAsyncStateMachine
    {
        private readonly Action ResumeAction;
        private TMachine m_Machine;

        private int m_ForeignState;
        private ExecutionContext m_Context;
        private IDispatchFailure m_Result;
        private ReferencePool.ReferenceCollection m_Pool;

        public OperationRunner() => ResumeAction = Resume;

        private static OperationRunner<TMachine> Capture<TAwaiter>(ref TMachine machine, IDispatchFailure result)
        {
            // Foreign awaiters can retain a callback after throwing during registration.
            // Never expose a reusable runner to them.
            OperationRunner<TMachine> runner;
            if (AwaiterTraits<TAwaiter>.Trusted)
            {
                runner = ReferencePool.Operations<OperationRunner<TMachine>>.Rent(out var pool);
                runner.m_Pool = pool;
            }
            else runner = new OperationRunner<TMachine> { m_ForeignState = 1 };
            runner.m_Result = result;
            runner.m_Context = OperationContext.Capture();
            runner.m_Machine = machine;
            return runner;
        }

        internal static void Await<TAwaiter>(ref TAwaiter awaiter, ref TMachine machine, IDispatchFailure result)
            where TAwaiter : INotifyCompletion
        {
            var runner = Capture<TAwaiter>(ref machine, result);
            try { awaiter.OnCompleted(runner.ResumeAction); }
            catch { runner.RegistrationFailed(); throw; }
        }

        internal static void AwaitUnsafe<TAwaiter>(ref TAwaiter awaiter, ref TMachine machine, IDispatchFailure result)
            where TAwaiter : ICriticalNotifyCompletion
        {
            var runner = Capture<TAwaiter>(ref machine, result);
            try { awaiter.UnsafeOnCompleted(runner.ResumeAction); }
            catch { runner.RegistrationFailed(); throw; }
        }

        private void Resume()
        {
            // Copy before returning the runner. MoveNext may synchronously suspend or reenter.
            bool pooled = m_ForeignState == 0;
            if (!pooled && Interlocked.Exchange(ref m_ForeignState, 2) != 1) return;
            var machine = m_Machine;
            var context = m_Context;
            if (pooled) m_Pool.Release(this);
            else Clear();
            OperationExecution<TMachine>.Run(ref machine, context);
        }

        void IDispatchFailure.Reject(Exception error)
        {
            var result = m_Result;
            m_Pool.Release(this);
            result.Reject(error);
        }

        private void RegistrationFailed()
        {
            if (m_Pool != null) m_Pool.Release(this);
            else if (Interlocked.CompareExchange(ref m_ForeignState, 2, 1) == 1) Clear();
        }

        public void Clear()
        {
            m_Machine = default;
            m_Result = null;
            m_Context = null;
            m_Pool = null;
        }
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
        public void Start<TMachine>(ref TMachine machine) where TMachine : IAsyncStateMachine => OperationExecution<TMachine>.Start(ref machine);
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
            OperationRunner<TMachine>.Await(ref awaiter, ref machine, m_Source);
        }

        public void AwaitUnsafeOnCompleted<TAwaiter, TMachine>(ref TAwaiter awaiter, ref TMachine machine)
            where TAwaiter : ICriticalNotifyCompletion where TMachine : IAsyncStateMachine
        {
            m_Source ??= new OperationSource<T>();
            OperationRunner<TMachine>.AwaitUnsafe(ref awaiter, ref machine, m_Source);
        }
    }

    public struct GameOperationBuilder
    {
        private GameOperationBuilder<bool> m_Inner;
        public static GameOperationBuilder Create() => default;
        public GameOperation Task => m_Inner.Task;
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
