using System;
using System.Collections.Generic;
using System.Threading;
using System.Threading.Tasks;
using EjoyFramework.Core.Scheduling;
using NUnit.Framework;

namespace EjoyFramework.Tests
{
    public sealed class GameOperationTests
    {
        private static async GameOperation<int> Sum(GameOperation<int> first, GameOperation<int> second)
            => await first + await second;

        private static async GameOperation Store(GameOperation<int> value, Action<int> assign)
            => assign(await value);

        [Test]
        public void InlineSuccessAndDefaultCompleteWithoutScheduling()
        {
            Assert.AreEqual(3, Sum(GameOperation.FromResult(1), GameOperation.FromResult(2)).Result);
            Assert.IsTrue(default(GameOperation).IsCompleted);
            Assert.AreEqual(0, default(GameOperation<int>).Result);
        }

        [Test]
        public void SharedResultSurvivesRepeatedSuspensionAndRunnerReuse()
        {
            var a = new OperationSource<int>();
            var b = new OperationSource<int>();
            var sum = Sum(a.Operation, b.Operation);
            int first = 0, second = 0;
            var left = Store(sum, x => first = x);
            var right = Store(sum, x => second = x);
            Assert.Throws<InvalidOperationException>(() => _ = sum.Result);
            a.SetResult(10);
            Assert.IsFalse(sum.IsCompleted);
            b.SetResult(32);
            Assert.IsTrue(left.IsCompleted && right.IsCompleted);
            Assert.AreEqual(42, first);
            Assert.AreEqual(42, second);
            Assert.IsFalse(a.TrySetCanceled());
            Assert.Throws<InvalidOperationException>(() => a.SetResult(100));
            var c = new OperationSource<int>();
            var next = Sum(c.Operation, a.Operation);
            c.SetResult(1);
            Assert.AreEqual(11, next.Result);
            Assert.AreEqual(42, sum.Result);
        }

        [Test]
        public void ReentrantCompletionDoesNotOverwriteAnotherObserver()
        {
            var first = new OperationSource<int>();
            var second = new OperationSource<int>();
            var sum = Sum(first.Operation, second.Operation);
            var forward = Store(first.Operation, second.SetResult);
            first.SetResult(7);
            Assert.AreEqual(14, sum.Result);
            Assert.IsTrue(forward.IsCompleted);
        }

        [Test]
        public void WhenAllSnapshotsMembersAndDrainsBeforeReportingFailure()
        {
            var a = new OperationSource<bool>();
            var b = new OperationSource<bool>();
            var items = new List<GameOperation> { a.Operation, b.Operation };
            var group = GameOperation.WhenAll(items);
            items.Clear();
            a.SetCanceled();
            Assert.IsFalse(group.IsCompleted);
            var fault = new FormatException("bad payload");
            b.SetException(fault);
            Assert.IsTrue(group.IsFaulted);
            Assert.AreSame(fault, Assert.Throws<FormatException>(() => group.GetAwaiter().GetResult()));
        }

        [Test]
        public void CancellationKeepsTokenAndCannotBeOverwritten()
        {
            using var stop = new CancellationTokenSource();
            var delay = GameOperation.Delay(60000, stop.Token);
            stop.Cancel();
            Assert.IsTrue(delay.IsCanceled);
            var error = Assert.Throws<OperationCanceledException>(() => delay.GetAwaiter().GetResult());
            Assert.AreEqual(stop.Token, error.CancellationToken);
            Assert.IsTrue(GameOperation.Delay(0, stop.Token).IsCanceled);
            Assert.IsFalse(delay.IsFaulted);
        }

        [Test]
        public async Task BackgroundWorkAndTimerKeepTypedResultAndOriginalFailure()
        {
            Assert.AreEqual(7, await GameOperation.Run(() => 7));
            await GameOperation.Delay(1);
            var fault = new ArgumentException();
            try { await GameOperation.Run<int>(() => throw fault); Assert.Fail(); }
            catch (ArgumentException error) { Assert.AreSame(fault, error); }
        }

        private sealed class Mailbox : SynchronizationContext
        {
            public SendOrPostCallback Pending;
            public object Value;
            public override void Post(SendOrPostCallback d, object state) { Pending = d; Value = state; }
        }

        [TestCase(false)]
        [TestCase(true)]
        public void RegistrationAndCompletionRaceRespectsCapturedContext(bool completeFirst)
        {
            var context = new Mailbox();
            var previous = SynchronizationContext.Current;
            var source = new OperationSource<int>();
            int calls = 0;
            try
            {
                SynchronizationContext.SetSynchronizationContext(context);
                var awaiter = source.Operation.GetAwaiter();
                Assert.IsFalse(awaiter.IsCompleted);
                if (completeFirst) source.SetResult(4);
                awaiter.OnCompleted(() => calls += awaiter.GetResult());
            }
            finally { SynchronizationContext.SetSynchronizationContext(previous); }
            if (!completeFirst) source.SetResult(4);
            Assert.AreEqual(0, calls);
            context.Pending(context.Value);
            Assert.AreEqual(4, calls);
        }

        [Test]
        public void CompletionIsAtomicUnderContention()
        {
            var source = new OperationSource<int>();
            int won = 0, delivered = 0;
            source.Operation.ConfigureAwait(false).OnCompleted(() => Interlocked.Increment(ref delivered));
            Parallel.For(0, 32, i => { if (source.TrySetResult(i)) Interlocked.Increment(ref won); });
            Assert.AreEqual(1, won);
            Assert.AreEqual(1, delivered);
            Assert.That(source.Operation.Result, Is.InRange(0, 31));
        }

        private sealed class ExternalAwaiter : System.Runtime.CompilerServices.INotifyCompletion
        {
            public Action Resume;
            public bool Fail;
            public bool IsCompleted => false;
            public ExternalAwaiter GetAwaiter() => this;
            public void GetResult() { }
            public void OnCompleted(Action continuation)
            {
                Resume = continuation;
                if (Fail) throw new InvalidOperationException("registration");
            }
        }

        private static async GameOperation AwaitExternal(ExternalAwaiter gate, Action onResume)
        {
            await gate;
            onResume();
        }

        [Test]
        public void ForeignCallbackCannotWakeAnotherOperationOrResumeAfterRegistrationFailure()
        {
            int calls = 0;
            var broken = new ExternalAwaiter { Fail = true };
            var failed = AwaitExternal(broken, () => calls++);
            Assert.IsTrue(failed.IsFaulted);
            broken.Resume();
            Assert.AreEqual(0, calls);
            var first = new ExternalAwaiter();
            var second = new ExternalAwaiter();
            var left = AwaitExternal(first, () => calls++);
            first.Resume();
            var right = AwaitExternal(second, () => calls++);
            first.Resume();
            Assert.IsTrue(left.IsCompleted);
            Assert.IsFalse(right.IsCompleted);
            second.Resume();
            Assert.AreEqual(2, calls);
        }

        [Test]
        public void LongSynchronousChainDrainsOnOwnerWithoutRecursionOverflow()
        {
            var source = new OperationSource<int>();
            var last = source.Operation;
            for (int i = 0; i < 10000; i++) last = Sum(last, GameOperation.FromResult(1));
            source.SetResult(0);
            Assert.AreEqual(10000, last.Result);
        }

        [Test]
        public void PostedObserverFailureCannotEscapeTheDispatcher()
        {
            var context = new Mailbox();
            var previous = SynchronizationContext.Current;
            var source = new OperationSource<int>(deferContinuations: true);
            try
            {
                SynchronizationContext.SetSynchronizationContext(context);
                source.Operation.GetAwaiter().OnCompleted(() => throw new FormatException("observer"));
            }
            finally { SynchronizationContext.SetSynchronizationContext(previous); }
            source.SetResult(7);
            context.Pending(context.Value);
            Assert.AreEqual(7, source.Operation.Result);
        }

#if NET8_0_OR_GREATER
        [Test]
        public void SynchronousAsyncChainDoesNotAllocateInRelease()
        {
#if DEBUG
            Assert.Ignore("Debug compiles reference state machines.");
#endif
            var one = GameOperation.FromResult(1);
            for (int i = 0; i < 128; i++) _ = Sum(one, one).Result;
            long start = GC.GetAllocatedBytesForCurrentThread();
            int total = 0;
            for (int i = 0; i < 10000; i++) total += Sum(one, one).Result;
            long bytes = GC.GetAllocatedBytesForCurrentThread() - start;
            Assert.AreEqual(20000, total);
            Assert.AreEqual(0, bytes);
        }
#endif
    }
}
