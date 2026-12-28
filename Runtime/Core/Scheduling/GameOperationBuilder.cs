//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Runtime.CompilerServices;
using System.Threading;

namespace EjoyFramework.Core.Scheduling
{
    internal static class OperationExecution<TMachine> where TMachine : IAsyncStateMachine
    {
#if !UNITY_5_3_OR_NEWER
        // Use only the BCL's synchronous, by-ref state-machine entry point. It
        // restores ambient state on exit. Our own builders still own all results,
        // suspensions and completions. No iterator or task is created.
        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal static void Start(ref TMachine machine) =>
            AsyncIteratorMethodBuilder.Create().MoveNext(ref machine);
#else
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
                frame.Scheduler = null;
                machine = frame.Machine;
                frame.Machine = default;
                s_Spare = frame;
            }
        }
#endif
    }

    public static class OperationContext
    {
        // Mono copies the execution context on each capture. Keep frame-driven methods
        // allocation-free; opt into logical context at the root of a Unity request.
#if UNITY_5_3_OR_NEWER
        [ThreadStatic] internal static bool Flow;
#endif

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
#if UNITY_5_3_OR_NEWER
            bool previous = Flow;
            Flow = true;
            try { return start(); }
            finally { Flow = previous; }
#else
            return start();
#endif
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

#if !UNITY_5_3_OR_NEWER
        private static readonly ContextCallback s_Resume = state => ((OperationRunner<TMachine>)state).MoveNext();
#endif

        private void Resume()
        {
            if (m_ForeignState != 0 && Interlocked.Exchange(ref m_ForeignState, 2) != 1) return;
#if !UNITY_5_3_OR_NEWER
            // Pass the existing runner to Run. A second frame and copy-back
            // would be redundant once the compiler has read the builder result.
            if (m_Context != null)
            {
                ExecutionContext.Run(m_Context, s_Resume, this);
                return;
            }
#endif
            MoveNext();
        }

        private void MoveNext()
        {
            var machine = m_Machine;
            var context = m_Context;
            // Do not touch this runner after release. MoveNext can immediately rent it again.
            Recycle();
#if UNITY_5_3_OR_NEWER
            if (context != null)
            {
                OperationExecution<TMachine>.Run(ref machine, context);
                return;
            }
#else
            // Suppression prevents capture, but a continuation must still restore
            // the producer's ambient state when it returns.
            if (context == null)
            {
                OperationExecution<TMachine>.Start(ref machine);
                return;
            }
#endif
            machine.MoveNext();
        }

        void IDispatchFailure.Reject(Exception error)
        {
            var result = m_Result;
            Recycle();
            result.Reject(error);
        }

        private void RegistrationFailed()
        {
            if (m_Pool != null) Recycle();
            else if (Interlocked.CompareExchange(ref m_ForeignState, 2, 1) == 1) Clear();
        }

        private void Recycle()
        {
            var pool = m_Pool;
            Clear();
            pool?.ReturnCleared(this);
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

#if !UNITY_5_3_OR_NEWER
    internal interface ISharedAwaiter
    {
        void Subscribe(ISharedContinuation next);
    }

    internal interface ISharedContinuation : IDispatchFailure
    {
        void Resume();
    }

    // A shared result already has a unique lifetime. Keep its suspended machine
    // with that result, without a delegate allocation or another trip to the pool.
    internal sealed class SharedOperation<T, TMachine> : OperationSource<T>, ISharedContinuation
        where TMachine : IAsyncStateMachine
    {
        private static readonly ContextCallback s_Run = state => ((SharedOperation<T, TMachine>)state).Run();
        private TMachine m_Machine;
        private ExecutionContext m_Context;

        internal void Suspend(ref TMachine machine)
        {
            m_Machine = machine;
            m_Context = ExecutionContext.Capture();
        }

        public void Resume()
        {
            if (m_Context == null) Run();
            else ExecutionContext.Run(m_Context, s_Run, this);
        }

        private void Run()
        {
            // Clear before MoveNext: a nested suspension can publish new state
            // immediately, including from another completion thread.
            var machine = m_Machine;
            bool suppressed = m_Context == null;
            m_Machine = default;
            m_Context = null;
            if (suppressed) OperationExecution<TMachine>.Start(ref machine);
            else machine.MoveNext();
        }

        void IDispatchFailure.Reject(Exception error)
        {
            m_Machine = default;
            m_Context = null;
            TrySetException(error);
        }
    }
#endif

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
#if !UNITY_5_3_OR_NEWER
            if (awaiter is ISharedAwaiter)
            {
                if (m_Source == null) m_Source = new SharedOperation<T, TMachine>();
                if (m_Source is SharedOperation<T, TMachine> source)
                {
                    source.Suspend(ref machine);
                    // Keep the constrained value at the call site so the JIT can
                    // eliminate boxing. Passing it through an interface local boxes it.
                    ((ISharedAwaiter)(object)awaiter).Subscribe(source);
                    return;
                }
            }
#endif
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
