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
        /// <summary>Drain every operation and return results in input order. Faults precede cancellation.</summary>
        public static GameOperation<T[]> WhenAll<T>(IReadOnlyList<GameOperation<T>> operations)
        {
            if (operations == null) throw new ArgumentNullException(nameof(operations));
            int count = operations.Count;
            if (count == 0) return FromResult(Array.Empty<T>());
            var snapshot = BufferPool<GameOperation<T>>.Rent(count);
            try
            {
                for (int i = 0; i < count; i++) snapshot[i] = operations[i];
            }
            catch
            {
                BufferPool<GameOperation<T>>.Return(snapshot, clearArray: true);
                throw;
            }
            return Collect(snapshot, count);
        }

        private static async GameOperation<T[]> Collect<T>(GameOperation<T>[] snapshot, int count)
        {
            try
            {
                var results = new T[count];
                Exception failure = null;
                for (int i = 0; i < count; i++)
                {
                    try { results[i] = await snapshot[i].ConfigureAwait(false); }
                    catch (Exception error)
                    {
                        if (failure == null || failure is OperationCanceledException) failure = error;
                    }
                }
                if (failure != null) ExceptionDispatchInfo.Capture(failure).Throw();
                return results;
            }
            finally { BufferPool<GameOperation<T>>.Return(snapshot, clearArray: true); }
        }

        /// <summary>Return the winning index. Await that member separately to observe its result.</summary>
        public static GameOperation<int> WhenAny(IReadOnlyList<GameOperation> operations)
        {
            if (operations == null) throw new ArgumentNullException(nameof(operations));
            int count = operations.Count;
            if (count == 0) throw new ArgumentException("At least one operation is required.", nameof(operations));
            var entries = new Contender[count];
            for (int i = 0; i < count; i++)
            {
                var input = operations[i];
                if (input.IsCompleted) return FromResult(i);
                entries[i].Source = input.m_Inner.Source;
            }
            var race = new Race(entries);
            return race.Start();
        }

        private struct Contender
        {
            internal OperationSource<bool> Source;
            internal Action Callback;
        }

        private sealed class Race : OperationSource<int>
        {
            private Contender[] m_Entries;
            internal Race(Contender[] entries) => m_Entries = entries;

            internal GameOperation<int> Start()
            {
                lock (this)
                {
                    for (int i = 0; i < m_Entries.Length; i++)
                    {
                        int index = i;
                        Action callback = () => Win(index);
                        if (!m_Entries[i].Source.TrySubscribe(new OperationContinuation(callback, false)))
                        {
                            Win(i);
                            break;
                        }
                        m_Entries[i].Callback = callback;
                    }
                }
                return Operation;
            }

            private void Win(int index)
            {
                Contender[] entries;
                lock (this)
                {
                    entries = m_Entries;
                    if (entries == null) return;
                    m_Entries = null;
                }
                foreach (var item in entries)
                    if (item.Callback != null) item.Source.Unsubscribe(item.Callback);
                SetResult(index);
            }
        }

        public GameOperation WaitAsync(CancellationToken token) => m_Inner.WaitAsync(token);
        public GameOperation WithTimeout(int milliseconds, CancellationToken token = default) =>
            m_Inner.WithTimeout(milliseconds, token);
    }

    public readonly partial struct GameOperation<T>
    {
        internal OperationSource<T> Source => m_Source;

        /// <summary>Cancel this wait only. Other consumers keep the original operation.</summary>
        public GameOperation<T> WaitAsync(CancellationToken token) => WithTimeout(Timeout.Infinite, token);

        /// <summary>Use wall-clock milliseconds. Timeout.Infinite disables the deadline.</summary>
        public GameOperation<T> WithTimeout(int milliseconds, CancellationToken token = default)
        {
            if (milliseconds < Timeout.Infinite) throw new ArgumentOutOfRangeException(nameof(milliseconds));
            if (IsCompleted || (milliseconds == Timeout.Infinite && !token.CanBeCanceled)) return this;
            if (token.IsCancellationRequested) return GameOperation.FromCanceled<T>(token);
            if (milliseconds == 0) return GameOperation.FromException<T>(new TimeoutException());
            return new WaitSource(m_Source, milliseconds, token).Operation;
        }

        private sealed class WaitSource : OperationSource<T>
        {
            private readonly Action m_Finish;
            private readonly CancellationToken m_Token;
            private OperationSource<T> m_Input;
            private CancellationTokenRegistration m_Registration;
            private readonly System.Threading.Timer m_Timer;

            internal WaitSource(OperationSource<T> input, int milliseconds, CancellationToken token)
            {
                m_Finish = Finish;
                m_Token = token;
                m_Input = input;
                if (milliseconds != Timeout.Infinite)
                    m_Timer = new System.Threading.Timer(state => ((WaitSource)state).Expire(), this,
                        Timeout.Infinite, Timeout.Infinite);
                if (!input.TrySubscribe(new OperationContinuation(m_Finish, false))) { Finish(); return; }
                // Install the registration even when cancellation fires inline; release it
                // if a concurrent completion already won during construction.
                var registration = token.CanBeCanceled
                    ? token.Register(state => ((WaitSource)state).Cancel(), this) : default;
                lock (this)
                {
                    if (m_Input != null)
                    {
                        m_Registration = registration;
                        m_Timer?.Change(milliseconds, Timeout.Infinite);
                        return;
                    }
                }
                registration.Dispose();
            }

            private OperationSource<T> Take()
            {
                OperationSource<T> input;
                lock (this)
                {
                    input = m_Input;
                    if (input == null) return null;
                    m_Input = null;
                }
                input.Unsubscribe(m_Finish);
                m_Timer?.Dispose();
                m_Registration.Dispose();
                return input;
            }

            private void Finish()
            {
                var input = Take();
                if (input == null) return;
                try { SetResult(input.Read()); }
                catch (Exception error) { TrySetException(error); }
            }

            private void Cancel() { if (Take() != null) SetCanceled(m_Token); }
            private void Expire() { if (Take() != null) SetException(new TimeoutException()); }
        }
    }
}
