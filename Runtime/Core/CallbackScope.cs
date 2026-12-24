using System;
using System.Threading;

namespace EjoyFramework.Core
{
    /// <summary>Owns callbacks for a single backend binding. Invalidate before replacing the binding.
    /// Start, deliver and invalidate on the module's owning thread. Each wrapper accepts one result.</summary>
    public sealed class CallbackScope
    {
        private object binding = new object();

        internal object Binding => binding;

        public void Invalidate() => binding = new object();

        public Action<T> Once<T>(Action<T> deliver)
        {
            if (deliver == null) throw new ArgumentNullException(nameof(deliver));
            object current = binding;
            return value =>
            {
                var callback = Interlocked.Exchange(ref deliver, null);
                if (callback != null && ReferenceEquals(current, binding)) callback(value);
            };
        }
    }
}
