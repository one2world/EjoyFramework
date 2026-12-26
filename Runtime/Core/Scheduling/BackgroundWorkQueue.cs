//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Threading;

namespace EjoyFramework.Core.Scheduling
{
    /// <summary>Bounded admission for synchronous worker jobs. Higher priorities start first, FIFO within a priority.</summary>
    public sealed class BackgroundWorkQueue : IDisposable
    {
        private sealed class Ticket : OperationSource<bool>
        {
            internal readonly int Priority;
            internal Ticket(int priority) : base(deferContinuations: true) => Priority = priority;
        }

        private readonly LinkedList<Ticket> m_Waiting = new LinkedList<Ticket>();
        private readonly int m_Concurrency, m_Capacity;
        private int m_Running;
        private bool m_Closed;

        public BackgroundWorkQueue(int concurrency, int capacity)
        {
            if (concurrency < 1) throw new ArgumentOutOfRangeException(nameof(concurrency));
            if (capacity < 0) throw new ArgumentOutOfRangeException(nameof(capacity));
            m_Concurrency = concurrency;
            m_Capacity = capacity;
        }

        public int RunningCount { get { lock (m_Waiting) return m_Running; } }
        public int PendingCount { get { lock (m_Waiting) return m_Waiting.Count; } }

        public GameOperation Run(Action work, CancellationToken token = default, int priority = 0)
        {
            if (work == null) throw new ArgumentNullException(nameof(work));
            return Run(() => { work(); return true; }, token, priority);
        }

        public async GameOperation<T> Run<T>(Func<T> work, CancellationToken token = default, int priority = 0)
        {
            if (work == null) throw new ArgumentNullException(nameof(work));
            token.ThrowIfCancellationRequested();
            LinkedListNode<Ticket> node = null;
            lock (m_Waiting)
            {
                if (m_Closed) throw new ObjectDisposedException(nameof(BackgroundWorkQueue));
                if (m_Running < m_Concurrency) m_Running++;
                else
                {
                    if (m_Waiting.Count == m_Capacity) throw new InvalidOperationException("Background queue full.");
                    var after = m_Waiting.Last;
                    while (after != null && after.Value.Priority < priority) after = after.Previous;
                    var ticket = new Ticket(priority);
                    node = after == null ? m_Waiting.AddFirst(ticket) : m_Waiting.AddAfter(after, ticket);
                }
            }
            if (node != null) await Wait(node, token).ConfigureAwait(false);
            try { return await GameOperation.Run(work, token).ConfigureAwait(false); }
            finally { Release(); }
        }

        private async GameOperation Wait(LinkedListNode<Ticket> node, CancellationToken token)
        {
            using (token.Register(() =>
            {
                lock (m_Waiting)
                {
                    if (node.List == null) return;
                    m_Waiting.Remove(node);
                }
                node.Value.SetCanceled(token);
            }))
                await node.Value.Operation.ConfigureAwait(false);
        }

        private void Release()
        {
            Ticket next;
            lock (m_Waiting)
            {
                if (m_Waiting.Count == 0) { m_Running--; return; }
                next = m_Waiting.First.Value;
                m_Waiting.RemoveFirst();
            }
            next.SetResult(true);
        }

        /// <summary>Cancel pending admissions. Running work retains its slot until it returns.</summary>
        public void Dispose()
        {
            lock (m_Waiting)
            {
                m_Closed = true;
                while (m_Waiting.Count != 0)
                {
                    var ticket = m_Waiting.First.Value;
                    m_Waiting.RemoveFirst();
                    ticket.SetCanceled();
                }
            }
        }
    }
}
