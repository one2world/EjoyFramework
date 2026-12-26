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
    public readonly partial struct GameOperation
    {
        /// <summary>Wait for all started operations. Failures take priority over cancellation.</summary>
        public static GameOperation WhenAll(IReadOnlyList<GameOperation> operations)
        {
            if (operations == null) throw new ArgumentNullException(nameof(operations));
            if (operations.Count == 0) return Completed;
            if (operations.Count == 1) return operations[0];
            int count = operations.Count;
            if (count == 2)
            {
                var first = operations[0];
                var second = operations[1];
                if (first.IsCompleted && !first.IsFaulted && !first.IsCanceled) return second;
                if (second.IsCompleted && !second.IsFaulted && !second.IsCanceled) return first;
                return Join(first, second);
            }
            var snapshot = BufferPool<GameOperation>.Rent(count);
            try
            {
                for (int i = 0; i < count; i++) snapshot[i] = operations[i];
            }
            catch
            {
                BufferPool<GameOperation>.Return(snapshot, clearArray: true);
                throw;
            }
            return Drain(snapshot, count, snapshot);
        }

        private static async GameOperation Join(GameOperation first, GameOperation second)
        {
            Exception failure = null;
            try { await first.ConfigureAwait(false); }
            catch (Exception error) { failure = error; }
            try { await second.ConfigureAwait(false); }
            catch (Exception error)
            {
                if (failure == null || failure is OperationCanceledException) failure = error;
            }
            if (failure != null) ExceptionDispatchInfo.Capture(failure).Throw();
        }

        internal static GameOperation Drain(IReadOnlyList<GameOperation> operations) =>
            Drain(operations, operations.Count, null);

        private static async GameOperation Drain(IReadOnlyList<GameOperation> operations, int count, GameOperation[] rented)
        {
            try
            {
                Exception first = null;
                for (int i = 0; i < count; i++)
                {
                    try { await operations[i].ConfigureAwait(false); }
                    catch (Exception error)
                    {
                        if (first == null || first is OperationCanceledException) first = error;
                    }
                }
                if (first != null) ExceptionDispatchInfo.Capture(first).Throw();
            }
            finally
            {
                if (rented != null) BufferPool<GameOperation>.Return(rented, clearArray: true);
            }
        }

        public static GameOperation Run(Action work, CancellationToken token = default)
        {
            if (work == null) throw new ArgumentNullException(nameof(work));
            return Run(() => { work(); return true; }, token);
        }

        public static GameOperation<T> Run<T>(Func<T> work, CancellationToken token = default)
        {
            if (work == null) throw new ArgumentNullException(nameof(work));
            if (token.IsCancellationRequested) return FromCanceled<T>(token);
            var source = new OperationSource<T>();
            if (!ThreadPool.QueueUserWorkItem(_ =>
            {
                T result;
                try
                {
                    token.ThrowIfCancellationRequested();
                    result = work();
                }
                catch (Exception error) { source.SetException(error); return; }
                source.SetResult(result);
            })) source.SetException(new InvalidOperationException("Thread pool rejected work."));
            return source.Operation;
        }

        /// <summary>Wall-clock wait for service polling, independent of game time.</summary>
        public static GameOperation Delay(int milliseconds, CancellationToken token = default)
        {
            if (milliseconds < 0) throw new ArgumentOutOfRangeException(nameof(milliseconds));
            if (token.IsCancellationRequested) return FromCanceled<bool>(token);
            if (milliseconds == 0) return Completed;
            return new DelaySource(milliseconds, token).Operation;
        }

        private sealed class DelaySource : OperationSource<bool>
        {
            private readonly System.Threading.Timer m_Timer;
            private readonly CancellationToken m_Token;
            private CancellationTokenRegistration m_Registration;

            internal DelaySource(int milliseconds, CancellationToken token)
            {
                m_Token = token;
                m_Timer = new System.Threading.Timer(Elapsed, null, Timeout.Infinite, Timeout.Infinite);
                // Registration may run synchronously. Arm only after publishing the registration.
                lock (m_Timer)
                {
                    if (token.CanBeCanceled) m_Registration = token.Register(Cancel);
                    if (!IsCompleted) m_Timer.Change(milliseconds, Timeout.Infinite);
                }
            }

            private void Cancel()
            {
                lock (m_Timer) m_Timer.Dispose();
                TrySetCanceled(m_Token);
            }

            private void Elapsed(object state)
            {
                m_Timer.Dispose();
                m_Registration.Dispose();
                TrySetResult(true);
            }
        }
    }
}
