using System;

namespace EjoyFramework.Core
{
    /// <summary>Owner-thread subscriber snapshot. Allocate on subscription changes only.
    /// A handler may subscribe or unsubscribe during delivery without changing the current pass.</summary>
    public sealed class EventSubscribers<T> where T : Delegate
    {
        private T handlers;
        public ReadOnlySpan<Delegate> Snapshot => snapshot;
        private Delegate[] snapshot;

        public void Add(T handler) => Set((T)Delegate.Combine(handlers, handler));
        public void Remove(T handler) => Set((T)Delegate.Remove(handlers, handler));
        public void Clear() => Set(null);

        private void Set(T value)
        {
            handlers = value;
            snapshot = value?.GetInvocationList();
        }
    }
}
