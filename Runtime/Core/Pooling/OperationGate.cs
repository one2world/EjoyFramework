//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Runtime.CompilerServices;
using System.Threading;

namespace EjoyFramework.Core
{
    // Non-reentrant gate for short internal state transitions. Never call user code
    // or wait for another operation while holding it. Store as a mutable field.
    internal struct OperationGate
    {
        private int m_Held;

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal void Enter()
        {
            if (Interlocked.CompareExchange(ref m_Held, 1, 0) != 0) EnterContended();
        }

        private void EnterContended()
        {
            var spinner = new SpinWait();
            do { spinner.SpinOnce(); }
            while (Volatile.Read(ref m_Held) != 0 || Interlocked.CompareExchange(ref m_Held, 1, 0) != 0);
        }

        [MethodImpl(MethodImplOptions.AggressiveInlining)]
        internal void Exit() => Volatile.Write(ref m_Held, 0);
    }
}
