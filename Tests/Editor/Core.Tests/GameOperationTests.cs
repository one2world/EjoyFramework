using System;
using System.Collections.Generic;
using System.Threading;
using System.Threading.Tasks;
using EjoyFramework.Core;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Timer;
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
        public void TypedJoinSnapshotsInputAndPreservesOrder()
        {
            var first = new OperationSource<int>();
            var inputs = new[] { first.Operation, GameOperation.FromResult(7) };
            var all = GameOperation.WhenAll(inputs);
            inputs[1] = default;
            first.SetResult(3);
            CollectionAssert.AreEqual(new[] { 3, 7 }, all.Result);
            var failed = GameOperation.WhenAll(new[] { GameOperation.FromCanceled<int>(new CancellationToken(true)),
                GameOperation.FromException<int>(new FormatException()) });
            Assert.Throws<FormatException>(() => failed.GetAwaiter().GetResult());
        }

        [Test]
        public void RaceAndTimeoutDetachOnlyTheirOwnListeners()
        {
            var a = new OperationSource<bool>();
            var b = new OperationSource<bool>();
            using var cancel = new CancellationTokenSource();
            var canceled = a.Operation.WaitAsync(cancel.Token);
            var raced = GameOperation.WhenAny(new GameOperation[] { a.Operation, b.Operation, a.Operation });
            var timed = a.Operation.WithTimeout(10);
            var kept = a.Operation.WithTimeout(10000);
            cancel.Cancel();
            Assert.IsTrue(canceled.IsCanceled);
            b.SetCanceled();
            Assert.AreEqual(1, raced.Result);
            Assert.IsTrue(SpinWait.SpinUntil(() => timed.IsCompleted, 5000));
            Assert.Throws<TimeoutException>(() => timed.GetAwaiter().GetResult());
            a.SetResult(true);
            Assert.IsTrue(kept.Result);
            Assert.IsTrue(a.Operation.WithTimeout(0).Result);
            Assert.AreEqual(1, raced.Result);
        }

        [Test]
        public void QueueLimitsAdmissionHonorsPriorityAndCancelsWaiters()
        {
            using var gate = new ManualResetEventSlim();
            using var cancel = new CancellationTokenSource();
            using var queue = new BackgroundWorkQueue(1, 2);
            var first = queue.Run(() => gate.Wait(5000));
            int order = 0;
            var last = queue.Run(() => Interlocked.Increment(ref order));
            var canceled = queue.Run(() => -1, cancel.Token);
            Assert.AreEqual(2, queue.PendingCount);
            Assert.IsTrue(queue.Run(() => 0).IsFaulted);
            cancel.Cancel();
            Assert.AreEqual(1, queue.PendingCount);
            var high = queue.Run(() => Interlocked.Increment(ref order), priority: 2);
            gate.Set();
            Assert.IsTrue(SpinWait.SpinUntil(() => canceled.IsCompleted && first.IsCompleted &&
                high.IsCompleted && last.IsCompleted, 10000));
            Assert.IsTrue(canceled.IsCanceled);
            Assert.AreEqual(1, high.Result);
            Assert.AreEqual(2, last.Result);
            Assert.AreEqual(0, queue.RunningCount);
            gate.Reset();
            var running = queue.Run(() => gate.Wait(5000));
            var waiting = queue.Run(() => 1);
            queue.Dispose();
            gate.Set();
            Assert.IsTrue(SpinWait.SpinUntil(() => waiting.IsCompleted && running.IsCompleted, 10000));
            Assert.IsTrue(waiting.IsCanceled);
            Assert.IsTrue(running.Result);
            Assert.IsTrue(queue.Run(() => 0).IsFaulted);
        }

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

        private sealed class ClosedContext : SynchronizationContext
        {
            public override void Post(SendOrPostCallback d, object state) =>
                throw new ObjectDisposedException(nameof(ClosedContext));
        }

        [Test]
        public void RejectedPostDoesNotSuppressOtherSubscribers()
        {
            var previous = SynchronizationContext.Current;
            var source = new OperationSource<int>();
            int value = 0;
            try
            {
                SynchronizationContext.SetSynchronizationContext(new ClosedContext());
                source.Operation.GetAwaiter().OnCompleted(() => value = -1);
            }
            finally { SynchronizationContext.SetSynchronizationContext(previous); }
            source.Operation.ConfigureAwait(false).OnCompleted(() => value += 3);
            source.SetResult(42);
            Assert.AreEqual(3, value);
            Assert.AreEqual(42, source.Operation.Result);
        }

        private static async GameOperation<string> ReadAmbient(AsyncLocal<string> local, GameOperation<int> gate)
        {
            local.Value = "inner";
            await gate.ConfigureAwait(false);
            string value = local.Value;
            local.Value = "changed";
            return value;
        }

        [Test]
        public void AmbientChangesAreIsolatedAcrossStartAndResume()
        {
            var local = new AsyncLocal<string> { Value = "caller" };
            var gate = new OperationSource<int>();
            var result = OperationContext.RunIsolated(() => ReadAmbient(local, gate.Operation));
            Assert.AreEqual("caller", local.Value);
            local.Value = "producer";
            gate.SetResult(1);
            Assert.AreEqual("inner", result.Result);
            Assert.AreEqual("producer", local.Value);
            local.Value = null;
        }

        private static async SingleUseOperation<string> ResumeTwice(AsyncLocal<string> local,
            GameOperation<int> first, GameOperation<int> second)
        {
            local.Value = "request";
            await first.ConfigureAwait(false);
            var initial = local.Value;
            local.Value = "continuation";
            await second.ConfigureAwait(false);
            return initial + "/" + local.Value;
        }

        [Test]
        public void NestedSuspensionsRestoreCallerAndBothProducers()
        {
            var local = new AsyncLocal<string> { Value = "caller" };
            var first = new OperationSource<int>();
            var second = new OperationSource<int>();
#if UNITY_5_3_OR_NEWER
            var result = OperationContext.RunIsolated(() => ResumeTwice(local, first.Operation, second.Operation));
#else
            var result = ResumeTwice(local, first.Operation, second.Operation);
#endif
            Assert.AreEqual("caller", local.Value);
            string producer = null;
            var thread = new Thread(() =>
            {
                local.Value = "worker";
                first.SetResult(1);
                producer = local.Value;
            });
            thread.Start();
            Assert.IsTrue(thread.Join(5000));
            Assert.AreEqual("worker", producer);
            Assert.IsFalse(result.IsCompleted);
            local.Value = "sender";
            second.SetResult(2);
            Assert.AreEqual("request/continuation", result.GetAwaiter().GetResult());
            Assert.AreEqual("sender", local.Value);
            local.Value = null;
        }

#if !UNITY_5_3_OR_NEWER
        [Test]
        public void SharedResultSurvivesDeferredAndMixedSuspensions()
        {
            var first = new OperationSource<int>(deferContinuations: true);
            var middle = SingleUseSource<int>.Rent();
            var last = new OperationSource<bool>();
            var ready = new OperationSource<bool>();
            var previous = SynchronizationContext.Current;
            var local = new AsyncLocal<int> { Value = 3 };
            async GameOperation<int> Combine()
            {
                local.Value = 5;
                int value = await first.Operation.ConfigureAwait(false);
                ready.SetResult(true);
                value += await middle.Operation;
                await ((GameOperation)last.Operation).ConfigureAwait(false);
                return value + local.Value;
            }

            try
            {
                SynchronizationContext.SetSynchronizationContext(null);
                var result = Combine();
                first.SetResult(7);
                Assert.IsTrue(SpinWait.SpinUntil(() => ready.Operation.IsCompleted, 5000));
                Assert.IsTrue(middle.TrySetResult(11));
                last.SetResult(true);
                Assert.IsTrue(SpinWait.SpinUntil(() => result.IsCompleted, 5000));
                Assert.AreEqual(23, result.Result);
                Assert.AreEqual(23, result.Result);
                Assert.AreEqual(3, local.Value);
            }
            finally
            {
                local.Value = 0;
                SynchronizationContext.SetSynchronizationContext(previous);
            }
        }

        [Test]
        public void SharedContinuationSurvivesOverflowAndMultipleObservers()
        {
            var first = new OperationSource<int>();
            var tail = first.Operation;
            for (int i = 0; i < 512; i++)
                tail = Sum(tail, GameOperation.FromResult(1));
            int observed = 0;
            tail.GetAwaiter().OnCompleted(() => observed++);
            var final = Sum(tail, tail);
            first.SetResult(1);
            Assert.AreEqual(1, observed);
            Assert.AreEqual(1026, final.Result);
        }

        [Test]
        public void SuppressedCaptureDoesNotLeakContinuationChangesToProducer()
        {
            var local = new AsyncLocal<string> { Value = "caller" };
            var gate = new OperationSource<int>();
            GameOperation<string> result;
            using (ExecutionContext.SuppressFlow()) result = ReadAmbient(local, gate.Operation);
            Assert.AreEqual("caller", local.Value);
            local.Value = "producer";
            gate.SetResult(1);
            Assert.AreEqual("producer", result.Result);
            Assert.AreEqual("producer", local.Value);
            local.Value = null;
        }

        [Test]
        public void SynchronousFaultRestoresAmbientStateAndScheduler()
        {
            var previous = SynchronizationContext.Current;
            var local = new AsyncLocal<int> { Value = 1 };
            async GameOperation ChangeAndFail()
            {
                local.Value = 2;
                SynchronizationContext.SetSynchronizationContext(new Mailbox());
                await GameOperation.Completed;
                throw new FormatException();
            }

            try
            {
                var result = ChangeAndFail();
                Assert.Throws<FormatException>(() => result.GetAwaiter().GetResult());
                Assert.AreSame(previous, SynchronizationContext.Current);
                Assert.AreEqual(1, local.Value);
            }
            finally
            {
                local.Value = 0;
                SynchronizationContext.SetSynchronizationContext(previous);
            }
        }
#endif

        [Test]
        public void ConcurrentRentResumeAndTrimPreserveOwnership()
        {
            const int workers = 4;
            using var start = new ManualResetEventSlim();
            var threads = new Thread[workers];
            var errors = new Exception[workers];
            for (int index = 0; index < workers; index++)
            {
                int id = index;
                threads[id] = new Thread(() =>
                {
                    try
                    {
                        start.Wait();
                        for (int i = 0; i < 2000; i++)
                        {
                            int value = i * workers + id;
                            var producer = SingleUseSource<int>.Rent();
                            var pending = Increment(producer.Operation);
                            if (id == 0 && i % 100 == 0) ReferencePool.TrimOperations();
                            if (!producer.TrySetResult(value) || pending.GetAwaiter().GetResult() != value + 1 ||
                                producer.TrySetCanceled() || producer.TryAbandon())
                                throw new InvalidOperationException("Rental crossed operation boundaries.");
                        }
                    }
                    catch (Exception error) { errors[id] = error; }
                }) { IsBackground = true };
                threads[id].Start();
            }
            start.Set();
            foreach (var thread in threads) Assert.IsTrue(thread.Join(10000));
            foreach (var error in errors) Assert.IsNull(error);
        }

        [Test]
        public void SessionEndCancelsQueuedContinuationAndLateDeliveryIsInert()
        {
            var context = new Mailbox();
            var previous = SynchronizationContext.Current;
            var source = new OperationSource<int>();
            GameOperation<int> result;
            try
            {
                SynchronizationContext.SetSynchronizationContext(context);
                result = Sum(source.Operation, GameOperation.FromResult(2));
            }
            finally { SynchronizationContext.SetSynchronizationContext(previous); }
            source.SetResult(1);
            Assert.IsFalse(result.IsCompleted);
            OperationContinuation.EndSession();
            Assert.IsTrue(result.IsCanceled);
            context.Pending(context.Value);
            Assert.IsTrue(result.IsCanceled);
        }

        [Test]
        public void RejectedDispatchFaultsBothResultKindsWithoutRunningUserCode()
        {
            var saved = SynchronizationContext.Current;
            var first = new OperationSource<int>();
            var second = SingleUseSource<int>.Rent();
            GameOperation<int> shared;
            SingleUseOperation<int> pooled;
            try
            {
                SynchronizationContext.SetSynchronizationContext(new ClosedContext());
                shared = Sum(first.Operation, GameOperation.FromResult(1));
                pooled = Increment(second.Operation);
            }
            finally { SynchronizationContext.SetSynchronizationContext(saved); }
            first.SetResult(1);
            second.TrySetResult(1);
            Assert.IsTrue(shared.IsFaulted);
            Assert.IsTrue(pooled.IsCompleted);
            Assert.Throws<ObjectDisposedException>(() => shared.GetAwaiter().GetResult());
            Assert.Throws<ObjectDisposedException>(() => pooled.GetAwaiter().GetResult());
            Assert.Throws<InvalidOperationException>(() => second.Operation.GetAwaiter());
        }

        private sealed class OperationItem : IReference
        {
            public int Value;
            public void Clear() => Value = 0;
        }

        [Test]
        public void InlineRentalSharesStrictChecksCountersAndCapacityWithOverflow()
        {
            bool strict = ReferencePool.EnableStrictCheck;
            int limit = ReferencePool.OperationCapacity;
            try
            {
                ReferencePool.EnableStrictCheck = true;
                ReferencePool.OperationCapacity = 3;
                ReferencePool.TrimOperations();
                var first = ReferencePool.Operations<OperationItem>.Rent(out var owner);
                var second = ReferencePool.Operations<OperationItem>.Rent(out _);
                first.Value = 42;
                owner.Release(first);
                owner.Release(second);
                Assert.Throws<FrameworkException>(() => owner.Release(first));
                Assert.AreEqual(0, owner.UsingReferenceCount);
                Assert.AreEqual(2, owner.UnusedReferenceCount);
                var reused = ReferencePool.Operations<OperationItem>.Rent(out _);
                Assert.AreSame(first, reused);
                Assert.AreEqual(0, reused.Value);
                owner.Release(reused);
                owner.Add<OperationItem>(5);
                Assert.AreEqual(3, owner.UnusedReferenceCount);
                ReferencePool.OperationCapacity = 1;
                Assert.AreEqual(1, owner.UnusedReferenceCount);
                owner.Remove(1);
                Assert.AreEqual(0, owner.UnusedReferenceCount);
                var item = ReferencePool.Operations<OperationItem>.Rent(out _);
                owner.Release(item);
                ReferencePool.TrimOperations();
                Assert.AreEqual(0, owner.UnusedReferenceCount);
                Assert.AreEqual(owner.AddReferenceCount, owner.RemoveReferenceCount);
                Assert.AreEqual(owner.AcquireReferenceCount, owner.ReleaseReferenceCount);
            }
            finally
            {
                ReferencePool.OperationCapacity = limit;
                ReferencePool.EnableStrictCheck = strict;
            }
        }

        [Test]
        public void NestedSharedSuspensionDoesNotOverwriteCompletedResult()
        {
            var pending = new OperationSource<int>();
            var outer = Sum(pending.Operation, GameOperation.FromResult(1));
            GameOperation<int> nested = default;
            var next = new OperationSource<int>();
            outer.GetAwaiter().OnCompleted(() => nested = Sum(next.Operation, GameOperation.FromResult(2)));
            pending.SetResult(10);
            Assert.AreEqual(11, outer.Result);
            Assert.IsFalse(nested.IsCompleted);
            next.SetResult(20);
            Assert.AreEqual(22, nested.Result);
            Assert.AreEqual(11, outer.Result);
        }

        [Test]
        public void AsyncPoolLimitDoesNotEvictActiveReaders()
        {
            int limit = ReferencePool.OperationCapacity;
            try
            {
                ReferencePool.OperationCapacity = 4;
                var sources = new SingleUseSource<Version>[32];
                for (int i = 0; i < sources.Length; i++) sources[i] = SingleUseSource<Version>.Rent();
                ReferencePool.TrimOperations();
                foreach (var source in sources)
                {
                    Assert.IsTrue(source.TrySetResult(null));
                    Assert.IsNull(source.Operation.GetAwaiter().GetResult());
                }
                var info = Array.Find(ReferencePool.GetAllReferencePoolInfos(), item =>
                    item.Type.DeclaringType == typeof(SingleUseSource<>) && item.Type.GetGenericArguments()[0] == typeof(Version));
                Assert.AreEqual(0, info.UsingReferenceCount);
                Assert.AreEqual(4, info.UnusedReferenceCount);
            }
            finally { ReferencePool.OperationCapacity = limit; }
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

        private static async SingleUseOperation<int> Increment(SingleUseOperation<int> input) => await input + 1;

        [Test]
        public void PooledResultCannotBeTakenTwiceOrCompletedByALateProducer()
        {
            var old = SingleUseSource<int>.Rent();
            var pending = old.Operation;
            var answer = Increment(pending);
            Assert.IsFalse(old.TryAbandon());
            Assert.Throws<InvalidOperationException>(() => pending.GetAwaiter());
            Assert.IsTrue(old.TrySetResult(41));
            Assert.IsFalse(old.TrySetResult(99));
            var reader = answer.GetAwaiter();
            Assert.AreEqual(42, reader.GetResult());
            var fresh = SingleUseSource<int>.Rent();
            Assert.Throws<InvalidOperationException>(() => reader.GetResult());
            Assert.Throws<InvalidOperationException>(() => answer.GetAwaiter());
            Assert.IsFalse(old.TrySetCanceled());
            Assert.IsFalse(old.TryAbandon());
            Assert.IsFalse(fresh.Operation.IsCompleted);
            Assert.IsTrue(fresh.TrySetResult(7));
            Assert.AreEqual(7, fresh.Operation.GetAwaiter().GetResult());
        }

        [Test]
        public void PreserveAllowsSharingAndUnpublishedSourcesCanBeAbandoned()
        {
            var unpublished = SingleUseSource<int>.Rent();
            Assert.IsTrue(unpublished.TryAbandon());
            Assert.IsFalse(unpublished.TryAbandon());
            var producer = SingleUseSource<int>.Rent();
            var shared = producer.Operation.Preserve();
            Assert.IsFalse(unpublished.TrySetResult(0));
            Assert.IsTrue(producer.TrySetResult(21));
            Assert.AreEqual(42, Sum(shared, shared).Result);
            Assert.AreEqual(21, shared.Result);
        }

        [Test]
        public void SingleUseCancellationAndFailureRetireTheirSlots()
        {
            var canceled = SingleUseSource<int>.Rent();
            var token = new CancellationToken(true);
            var pending = Increment(canceled.Operation);
            Assert.IsTrue(canceled.TrySetCanceled(token));
            var error = Assert.Throws<OperationCanceledException>(() => pending.GetAwaiter().GetResult());
            Assert.AreEqual(token, error.CancellationToken);
            Assert.IsFalse(canceled.TrySetResult(3));
            var failure = SingleUseSource<int>.Rent();
            var exception = new FormatException("invalid");
            var forwarded = Increment(failure.Operation);
            failure.TrySetException(exception);
            Assert.AreSame(exception, Assert.Throws<FormatException>(() => forwarded.GetAwaiter().GetResult()));
            Assert.Throws<InvalidOperationException>(() => forwarded.GetAwaiter());
        }

        [Test]
        public void QueuedConsumerOwnsResultUntilItActuallyResumes()
        {
            var context = new Mailbox();
            var previous = SynchronizationContext.Current;
            var producer = SingleUseSource<int>.Rent(true);
            SingleUseOperation<int> result;
            try
            {
                SynchronizationContext.SetSynchronizationContext(context);
                result = Increment(producer.Operation);
                producer.TrySetResult(4);
            }
            finally { SynchronizationContext.SetSynchronizationContext(previous); }
            Assert.IsFalse(result.IsCompleted);
            Assert.IsFalse(producer.TryAbandon());
            Assert.IsFalse(producer.TrySetCanceled());
            context.Pending(context.Value);
            Assert.AreEqual(5, result.GetAwaiter().GetResult());
        }

        [Test]
        public void SingleUseCompletionCompetesWithCancellationAndLateWriters()
        {
            for (int i = 0; i < 128; i++)
            {
                var source = SingleUseSource<int>.Rent();
                var reader = source.Operation.GetAwaiter();
                bool success = false, canceled = false;
                Parallel.Invoke(() => success = source.TrySetResult(19), () => canceled = source.TrySetCanceled());
                Assert.AreNotEqual(success, canceled);
                if (success) Assert.AreEqual(19, reader.GetResult());
                else Assert.Throws<OperationCanceledException>(() => reader.GetResult());
                Assert.IsFalse(source.TrySetResult(20));
            }
        }

        private static async SingleUseOperation FailAfter(SingleUseOperation signal)
        {
            await signal;
            throw new InvalidOperationException("failed");
        }

        [Test]
        public void SingleUsePairDrainsFailureAfterCancellation()
        {
            var timer = new TimerManager();
            var first = timer.WaitFramesAsync(1, new CancellationToken(true));
            var second = FailAfter(timer.WaitFramesAsync());
            var pair = SingleUseOperation.WhenAll(first, second);
            Assert.IsFalse(pair.IsCompleted);
            timer.Update(0, 0);
            var error = Assert.Throws<InvalidOperationException>(() => pair.GetAwaiter().GetResult());
            Assert.AreEqual("failed", error.Message);
            Assert.Throws<InvalidOperationException>(() => second.GetAwaiter());
            Assert.AreEqual(0, timer.ActiveTimerCount);
        }

        [Test]
        public void SharedSubscribersSurviveReentrantFanOut()
        {
            var outer = new OperationSource<int>();
            var inner = new OperationSource<int>();
            int count = 0;
            Action increment = () => count++;
            outer.Operation.GetAwaiter().OnCompleted(increment);
            outer.Operation.GetAwaiter().OnCompleted(() => inner.SetResult(1));
            for (int i = 0; i < 8; i++)
            {
                outer.Operation.GetAwaiter().OnCompleted(increment);
                inner.Operation.GetAwaiter().OnCompleted(increment);
            }
            outer.SetResult(2);
            Assert.AreEqual(17, count);
            Assert.AreEqual(2, outer.Operation.Result);
        }

        // Compile the pre-migration callback contract without introducing new abstract members.
        private sealed class CallbackTimer : ITimerManager
        {
            private readonly TimerManager m_Timer = new TimerManager();
            public int ActiveTimerCount => m_Timer.ActiveTimerCount;
            public int AddTimer(float delay, Action callback, bool unscaled) => m_Timer.AddTimer(delay, callback, unscaled);
            public int AddRepeatingTimer(float interval, Action callback, int count, bool unscaled) =>
                m_Timer.AddRepeatingTimer(interval, callback, count, unscaled);
            public int AddFrameTimer(int frames, Action callback) => m_Timer.AddFrameTimer(frames, callback);
            public bool RemoveTimer(int id) => m_Timer.RemoveTimer(id);
            public void PauseTimer(int id) => m_Timer.PauseTimer(id);
            public void ResumeTimer(int id) => m_Timer.ResumeTimer(id);
            public bool IsTimerActive(int id) => m_Timer.IsTimerActive(id);
            public void RemoveAllTimers() => m_Timer.RemoveAllTimers();
        }

        [Test]
        public void CallbackOnlyTimerRetainsItsContractWithoutOrphaningFrameWaits()
        {
            ITimerManager timer = new CallbackTimer();
            Assert.Throws<NotSupportedException>(() => timer.WaitFramesAsync());
            Assert.AreEqual(0, timer.ActiveTimerCount);
            Assert.IsTrue(timer.RemoveTimer(timer.AddFrameTimer(1, () => { })));
        }

        private static async SingleUseOperation<int> WaitTwice(ITimerManager timer)
        {
            await timer.WaitFramesAsync();
            await timer.WaitFramesAsync(2);
            return 42;
        }

        [Test]
        public void FrameWaitResumesOnlyOnTheSelectedUpdate()
        {
            var timer = new TimerManager();
            var pending = WaitTwice(timer);
            timer.Update(0, 0);
            Assert.IsFalse(pending.IsCompleted);
            timer.Update(0, 0);
            Assert.IsFalse(pending.IsCompleted);
            timer.Update(0, 0);
            Assert.AreEqual(42, pending.GetAwaiter().GetResult());
            Assert.AreEqual(0, timer.ActiveTimerCount);
        }

        [Test]
        public void FrameWaitCancellationAndShutdownLeaveNoLiveTimer()
        {
            var timer = new TimerManager();
            using var stop = new CancellationTokenSource();
            var pending = timer.WaitFramesAsync(100, stop.Token);
            stop.Cancel();
            Assert.IsFalse(pending.IsCompleted);
            timer.Update(0, 0);
            var error = Assert.Throws<OperationCanceledException>(() => pending.GetAwaiter().GetResult());
            Assert.AreEqual(stop.Token, error.CancellationToken);
            var other = timer.WaitFramesAsync();
            timer.Shutdown();
            Assert.Throws<OperationCanceledException>(() => other.GetAwaiter().GetResult());
            Assert.AreEqual(0, timer.ActiveTimerCount);
        }

        [Test]
        public void ClearingFromCallbackDoesNotReuseEntriesInTheSameSnapshot()
        {
            var timer = new TimerManager();
            SingleUseOperation next = default;
            timer.AddFrameTimer(1, () =>
            {
                timer.RemoveAllTimers();
                next = timer.WaitFramesAsync();
            });
            var old = timer.WaitFramesAsync(2);
            timer.Update(0, 0);
            Assert.Throws<OperationCanceledException>(() => old.GetAwaiter().GetResult());
            Assert.IsFalse(next.IsCompleted);
            timer.Update(0, 0);
            next.GetAwaiter().GetResult();
            Assert.AreEqual(0, timer.ActiveTimerCount);
        }

#if NET8_0_OR_GREATER && !DEBUG
        [Test]
        public void WarmFrameWaitLoopDoesNotAllocate()
        {
            var timer = new TimerManager();
            int Cycle()
            {
                var op = WaitTwice(timer);
                for (int i = 0; i < 3; i++) timer.Update(0, 0);
                return op.GetAwaiter().GetResult();
            }
            for (int i = 0; i < 128; i++) Cycle();
            long start = GC.GetAllocatedBytesForCurrentThread();
            int sum = 0;
            for (int i = 0; i < 10000; i++) sum += Cycle();
            long bytes = GC.GetAllocatedBytesForCurrentThread() - start;
            Assert.AreEqual(420000, sum);
            Assert.AreEqual(0, bytes);
        }
#endif

        private static int Transfer()
        {
            var source = SingleUseSource<int>.Rent();
            var result = Increment(source.Operation);
            source.TrySetResult(41);
            return result.GetAwaiter().GetResult();
        }

#if NET8_0_OR_GREATER && !DEBUG
        [Test]
        public void WarmSingleConsumerSuspensionAndCompletedGroupDoNotAllocate()
        {
            var group = new[] { GameOperation.Completed, GameOperation.Completed };
            for (int i = 0; i < 128; i++)
            {
                Transfer();
                GameOperation.WhenAll(group).GetAwaiter().GetResult();
            }
            long start = GC.GetAllocatedBytesForCurrentThread();
            int total = 0;
            for (int i = 0; i < 10000; i++)
            {
                total += Transfer();
                GameOperation.WhenAll(group).GetAwaiter().GetResult();
            }
            long bytes = GC.GetAllocatedBytesForCurrentThread() - start;
            Assert.AreEqual(420000, total);
            Assert.AreEqual(0, bytes);
        }
#endif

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
