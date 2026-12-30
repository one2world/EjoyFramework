using System;
using System.Collections.Generic;

namespace UnityProfiler.AssetLifetime
{
    /// <summary>
    /// Immutable causal context frame carried across synchronous load calls or explicitly copied to bounded workers.
    /// Never uses a process-global mutable `currentOwner`!
    /// </summary>
    public readonly struct LoadContextFrame
    {
        public readonly RequestId RootRequest;
        public readonly OwnerId RootOwner;
        public readonly OpId Operation;
        public readonly OpId ParentOperation;
        public readonly SiteId Site;

        public bool IsValid => RootRequest.Value != 0;

        public LoadContextFrame(
            RequestId rootRequest,
            OwnerId rootOwner,
            OpId operation,
            OpId parentOperation,
            SiteId site)
        {
            RootRequest = rootRequest;
            RootOwner = rootOwner;
            Operation = operation;
            ParentOperation = parentOperation;
            Site = site;
        }
    }

    /// <summary>
    /// Per-thread RAII stack for synchronous causal attribution.
    /// Restores the outer frame deterministically even across nested synchronous loads or exceptions.
    /// </summary>
    public static class LoadContextStack
    {
        [ThreadStatic]
        private static List<LoadContextFrame> _stack;

        private static List<LoadContextFrame> Stack => _stack ??= new List<LoadContextFrame>(8);

        public static LoadContextFrame Current
        {
            get
            {
                var s = _stack;
                return (s != null && s.Count > 0) ? s[s.Count - 1] : default;
            }
        }

        public static Scope Push(RequestId request, OwnerId owner, OpId operation, SiteId site)
        {
            var s = Stack;
            var parentOp = s.Count > 0 ? s[s.Count - 1].Operation : default;
            var rootReq = s.Count > 0 && s[s.Count - 1].IsValid ? s[s.Count - 1].RootRequest : request;
            var rootOwn = s.Count > 0 && s[s.Count - 1].IsValid ? s[s.Count - 1].RootOwner : owner;
            var frame = new LoadContextFrame(rootReq, rootOwn, operation, parentOp, site);
            s.Add(frame);
            return new Scope(s, s.Count - 1);
        }

        /// <summary>
        /// Captures an explicit token when an internal worker job must inherit causal provenance.
        /// </summary>
        public static LoadContextFrame CaptureForWorker() => Current;

        public static Scope RestoreOnWorker(LoadContextFrame captured)
        {
            if (!captured.IsValid) return default;
            var s = Stack;
            s.Add(captured);
            return new Scope(s, s.Count - 1);
        }

        public readonly struct Scope : IDisposable
        {
            private readonly List<LoadContextFrame> _targetStack;
            private readonly int _expectedIndex;

            internal Scope(List<LoadContextFrame> stack, int index)
            {
                _targetStack = stack;
                _expectedIndex = index;
            }

            public void Dispose()
            {
                if (_targetStack == null) return;
                if (_expectedIndex >= 0 && _expectedIndex < _targetStack.Count)
                {
                    _targetStack.RemoveRange(_expectedIndex, _targetStack.Count - _expectedIndex);
                }
            }
        }
    }
}
