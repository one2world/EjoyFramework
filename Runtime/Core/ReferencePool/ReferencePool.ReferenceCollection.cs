//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Threading;

namespace EjoyFramework.Core
{
    public static partial class ReferencePool
    {
        private sealed class IdentityComparer : IEqualityComparer<IReference>
        {
            internal static readonly IdentityComparer Instance = new IdentityComparer();
            public bool Equals(IReference x, IReference y) => ReferenceEquals(x, y);
            public int GetHashCode(IReference value) => System.Runtime.CompilerServices.RuntimeHelpers.GetHashCode(value);
        }

        // Update rental counters together with the queue transition. Only the cold
        // creation/removal counters also have writers outside the queue guard.
        internal sealed class ReferenceCollection
        {
            private readonly Queue<IReference> m_References;
            private readonly Type m_ReferenceType;
            // 反射-free 工厂：首次经泛型 Acquire<T>/Add<T> 触达时捕获 () => new T()（编译期按具体类型解析、
            // IL2CPP 不裁剪），供非泛型 Type 路径复用，取代 Activator.CreateInstance(Type) 的运行时反射。
            private Func<IReference> m_Factory;
            // Strict 模式辅助集合，O(1) 防重复 Release。仅在 EnableStrictCheck 时使用（懒分配）。
            private HashSet<IReference> m_StrictSet;
            private int m_UsingReferenceCount;
            private int m_AcquireReferenceCount;
            private int m_ReleaseReferenceCount;
            private int m_AddReferenceCount;
            private int m_RemoveReferenceCount;
            // 0 表示无上限。
            private int m_MaxCapacity = 0;
            internal volatile bool Retired;
            internal bool IsOperationPool;

            // The synchronization strategy never changes after publication. Ordinary
            // reference types may call back into their pool and require a reentrant monitor.
            private readonly bool m_UseOperationGate;
            private OperationGate m_Gate;

            // One suspension typically returns its runner before the next rent.
            // Keep that entry inline under the same guard, limit and counters as the queue.
            private IReference m_First;
            private int IdleCount => m_References.Count + (m_First == null ? 0 : 1);

            private IReference TakeIdle()
            {
                var item = m_First;
                if (item != null) m_First = null;
                else item = m_References.Dequeue();
                m_StrictSet?.Remove(item);
                return item;
            }

            private readonly struct Guard : IDisposable
            {
                private readonly ReferenceCollection m_Owner;
                internal Guard(ReferenceCollection owner)
                {
                    m_Owner = owner;
                    if (owner.m_UseOperationGate) owner.m_Gate.Enter();
                    else Monitor.Enter(owner.m_References);
                }

                public void Dispose()
                {
                    if (m_Owner.m_UseOperationGate) m_Owner.m_Gate.Exit();
                    else Monitor.Exit(m_Owner.m_References);
                }
            }

            public ReferenceCollection(Type referenceType, bool operation)
            {
                m_UseOperationGate = operation;
                m_References = new Queue<IReference>();
                m_ReferenceType = referenceType;
            }

            public Type ReferenceType
            {
                get { return m_ReferenceType; }
            }

            public int UnusedReferenceCount
            {
                get
                {
                    using (new Guard(this)) { return IdleCount; }
                }
            }

            public int UsingReferenceCount { get { return Volatile.Read(ref m_UsingReferenceCount); } }
            public int AcquireReferenceCount { get { return Volatile.Read(ref m_AcquireReferenceCount); } }
            public int ReleaseReferenceCount { get { return Volatile.Read(ref m_ReleaseReferenceCount); } }
            public int AddReferenceCount { get { return Volatile.Read(ref m_AddReferenceCount); } }
            public int RemoveReferenceCount { get { return Volatile.Read(ref m_RemoveReferenceCount); } }

            public int MaxCapacity
            {
                get { return Volatile.Read(ref m_MaxCapacity); }
                set
                {
                    if (value < 0) value = 0;
                    Volatile.Write(ref m_MaxCapacity, value);
                    TrimToCapacity();
                }
            }

            public T Acquire<T>() where T : class, IReference, new()
            {
                if (typeof(T) != m_ReferenceType)
                {
                    throw new FrameworkException("Type is invalid.");
                }

                if (m_Factory == null) m_Factory = () => new T();

                return (T)Take() ?? new T();
            }

            public IReference Acquire() => Take() ?? CreateInstance();

            private IReference Take()
            {
                using (new Guard(this))
                {
                    m_UsingReferenceCount++;
                    m_AcquireReferenceCount++;
                    if (IdleCount == 0)
                    {
                        Interlocked.Increment(ref m_AddReferenceCount);
                        return null;
                    }
                    return TakeIdle();
                }
            }

            // 反射-free 创建：用泛型路径捕获的 () => new T() 工厂；非泛型 Type 路径若从未经泛型 Acquire<T>/Add<T>
            // 触达则无工厂可用——抛出明确异常（取代原 Activator.CreateInstance(Type) 的运行时反射）。
            private IReference CreateInstance()
            {
                Func<IReference> factory = m_Factory;
                if (factory == null)
                {
                    throw new FrameworkException(string.Format(
                        "ReferencePool has no factory for type '{0}'. The non-generic Type-based create path requires the " +
                        "type to be acquired via the generic ReferencePool.Acquire<T>() / Add<T>() at least once first " +
                        "(reflection-free; Activator.CreateInstance has been removed).",
                        m_ReferenceType.FullName));
                }
                return factory();
            }

            public void Release(IReference reference)
            {
                try
                {
                    reference.Clear();
                }
                catch (Exception ex)
                {
                    using (new Guard(this))
                    {
                        m_ReleaseReferenceCount++;
                        m_UsingReferenceCount--;
                        Interlocked.Increment(ref m_RemoveReferenceCount);
                    }
                    FrameworkLog.Error("Reference.Clear() threw on type '{0}': {1}", m_ReferenceType.FullName, ex);
                    return;
                }

                ReturnCleared(reference);
            }

            // Internal runners can clear their typed state directly before returning.
            // Keep strict checks, accounting and retirement identical for both paths.
            internal void ReturnCleared(IReference reference)
            {
                using (new Guard(this))
                {
                    int max = m_MaxCapacity;
                    if (EnableStrictCheck)
                    {
                        if (m_StrictSet == null) m_StrictSet = new HashSet<IReference>(IdentityComparer.Instance);
                        if (!m_StrictSet.Add(reference))
                        {
                            // 重复释放：该对象上一次 Release 已经把 UsingReferenceCount 减过一次了，
                            // 这次属于被拒绝的非法重复释放——绝不能再次 Decrement，否则 using-count 会偏负。
                            // 同理也不计入 ReleaseReferenceCount（本次没有发生有效释放），直接抛异常。
                            throw new FrameworkException(string.Format("Reference '{0}' has been released already.", m_ReferenceType.FullName));
                        }
                    }

                    m_ReleaseReferenceCount++;
                    m_UsingReferenceCount--;
                    if (Retired || (max > 0 && IdleCount >= max))
                    {
                        m_StrictSet?.Remove(reference);
                        Interlocked.Increment(ref m_RemoveReferenceCount);
                        return;
                    }
                    if (m_UseOperationGate && m_First == null) m_First = reference;
                    else m_References.Enqueue(reference);
                }
            }

            public void Add<T>(int count) where T : class, IReference, new()
            {
                if (typeof(T) != m_ReferenceType)
                {
                    throw new FrameworkException("Type is invalid.");
                }
                if (m_Factory == null) m_Factory = () => new T();
                if (count <= 0) return;

                using (new Guard(this))
                {
                    int max = m_MaxCapacity;
                    int actual = count;
                    if (max > 0)
                    {
                        int room = max - IdleCount;
                        if (room <= 0) return;
                        if (actual > room) actual = room;
                    }
                    Interlocked.Add(ref m_AddReferenceCount, actual);
                    while (actual-- > 0)
                    {
                        m_References.Enqueue(new T());
                    }
                }
            }

            public void Add(int count)
            {
                if (count <= 0) return;
                using (new Guard(this))
                {
                    int max = m_MaxCapacity;
                    int actual = count;
                    if (max > 0)
                    {
                        int room = max - IdleCount;
                        if (room <= 0) return;
                        if (actual > room) actual = room;
                    }
                    Interlocked.Add(ref m_AddReferenceCount, actual);
                    while (actual-- > 0)
                    {
                        m_References.Enqueue(CreateInstance());
                    }
                }
            }

            public void Remove(int count)
            {
                if (count <= 0) return;
                using (new Guard(this))
                {
                    if (count > IdleCount) count = IdleCount;
                    Interlocked.Add(ref m_RemoveReferenceCount, count);
                    while (count-- > 0)
                    {
                        TakeIdle();
                        // 已经 Clear 过了
                    }
                }
            }

            /// <summary>
            /// 移除所有未使用引用。对每个引用调一次 Clear 以释放成员资源（Variable&lt;T&gt; 等）。
            /// </summary>
            public void RemoveAll()
            {
                IReference[] toClear;
                using (new Guard(this))
                {
                    int n = IdleCount;
                    toClear = new IReference[n];
                    Interlocked.Add(ref m_RemoveReferenceCount, n);
                    int offset = 0;
                    if (m_First != null)
                    {
                        toClear[offset++] = m_First;
                        m_First = null;
                    }
                    m_References.CopyTo(toClear, offset);
                    m_References.Clear();
                    if (m_StrictSet != null) m_StrictSet.Clear();
                    if (IsOperationPool)
                    {
                        m_References.TrimExcess();
                        m_StrictSet?.TrimExcess();
                    }
                }

                for (int i = 0; i < toClear.Length; i++)
                {
                    try { toClear[i].Clear(); }
                    catch (Exception ex)
                    {
                        FrameworkLog.Error("Reference.Clear during RemoveAll threw on type '{0}': {1}", m_ReferenceType.FullName, ex);
                    }
                }
            }

            private void TrimToCapacity()
            {
                int max = Volatile.Read(ref m_MaxCapacity);
                if (max <= 0) return;
                using (new Guard(this))
                {
                    while (IdleCount > max)
                    {
                        TakeIdle();
                        Interlocked.Increment(ref m_RemoveReferenceCount);
                    }
                }
            }
        }
    }
}
