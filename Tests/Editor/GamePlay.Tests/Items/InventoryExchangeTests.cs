using System;
using EjoyFramework.GamePlay.Achievements;
using EjoyFramework.GamePlay.CloudSave;
using EjoyFramework.GamePlay.Crafting;
using EjoyFramework.GamePlay.Items;
using EjoyFramework.GamePlay.Production;
using EjoyFramework.GamePlay.Quest;
using NUnit.Framework;

namespace EjoyFramework.GamePlay.Tests
{
    public sealed class InventoryExchangeTests
    {
        private sealed class RejectSecond : IItemSource
        {
            public int First = 1, Output;
            public int GetCount(string id) => id == "a" ? First : 1;
            public bool Consume(string id, int count)
            {
                if (id != "a") return false;
                First -= count;
                return true;
            }
            public void Add(string id, int count)
            {
                if (id == "a") First += count;
                else Output += count;
            }
        }

        [Test]
        public void SecondDebitFailureRestoresFirstWithoutCraftEvent()
        {
            var service = new CraftingService();
            service.Book.Add(Recipe.Create("r").AddInput("a", 1).AddInput("b", 1).AddOutput("c", 1).Build());
            var source = new RejectSecond();
            int events = 0;
            service.OnCrafted += (_, __) => events++;
            Assert.That(service.Craft("r", source), Is.EqualTo(CraftOutcome.MissingIngredients));
            Assert.That(source.First, Is.EqualTo(1));
            Assert.That(source.Output + events, Is.Zero);
        }

        [Test]
        public void WalletAndItemsAreVisibleTogetherOrUnchanged()
        {
            var bag = new Inventory(capacity: 1);
            bag.AddItem("a", 2);
            var wallet = new Wallet();
            wallet.Add("gold", 5);
            var exchange = new InventoryExchange(bag, wallet);
            var costs = new[] { new ItemAmount("a", 1) };
            var rewards = new[] { new ItemAmount("b", 1) };
            var spend = new[] { new CurrencyDelta("gold", -2), new CurrencyDelta("gold", -4) };
            int events = 0;
            bag.OnChanged += _ => { events++; Assert.That(wallet.GetBalance("gold"), Is.Zero); };
            Assert.That(exchange.TryCommit(costs, rewards), Is.False);
            costs[0] = new ItemAmount("a", 2);
            Assert.That(exchange.TryCommit(costs, rewards, spend), Is.False);
            Assert.That(events, Is.Zero);
            Assert.That(bag.GetCount("a"), Is.EqualTo(2));
            spend[1] = new CurrencyDelta("gold", -3);
            Assert.That(exchange.TryCommit(costs, rewards, spend), Is.True);
            Assert.That(events, Is.EqualTo(1));
            Assert.That(bag.GetCount("b"), Is.EqualTo(1));
        }

        [Test]
        public void CraftChecksOutputCapacityAndCommitsOnce()
        {
            var service = new CraftingService();
            service.Book.Add(Recipe.Create("r").AddInput("a", 1).AddOutput("b", 1).Build());
            var bag = new Inventory(capacity: 1);
            bag.AddItem("a", 2);
            int crafted = 0;
            service.OnCrafted += (_, __) => crafted++;
            Assert.IsFalse(service.CanCraft("r", bag));
            Assert.AreEqual(CraftOutcome.ExchangeRejected, service.Craft("r", bag));
            Assert.AreEqual(2, bag.GetCount("a"));
            Assert.AreEqual(0, crafted);
            bag.RemoveItem("a", 1);
            Assert.IsTrue(service.CanCraft("r", bag));
            Assert.AreEqual(CraftOutcome.Success, service.Craft("r", bag));
            Assert.AreEqual(1, bag.GetCount("b"));
            Assert.AreEqual(1, crafted);
        }

        [Test]
        public void WarmExchangeReusesStorage()
        {
            var bag = new Inventory();
            bag.AddItem("a", 1);
            var wallet = new Wallet();
            wallet.Add("gold", 1);
            var exchange = new InventoryExchange(bag, wallet);
            var items = new[] { new ItemAmount("a", 1) };
            var changes = new[] { new CurrencyDelta("gold", -1), new CurrencyDelta("gold", 1) };
            Assert.IsTrue(exchange.TryCommit(items, items, changes));
            long before = GC.GetAllocatedBytesForCurrentThread();
            int successes = 0;
            for (int i = 0; i < 1000; i++)
                if (exchange.TryCommit(items, items, changes)) successes++;
            long allocated = GC.GetAllocatedBytesForCurrentThread() - before;
            Assert.AreEqual(1000, successes);
            Assert.AreEqual(0, allocated);
        }

        [Test]
        public void InventoryAndProgressNeverWrap()
        {
            var bag = new Inventory();
            bag.AddItem("a", int.MaxValue);
            Assert.That(bag.AddItem("a", 1), Is.EqualTo(1));
            Assert.That(bag.GetCount("a"), Is.EqualTo(int.MaxValue));
            var manager = new AchievementManager();
            int unlocked = 0, completed = 0;
            manager.OnUnlocked += (_, __) => unlocked++;
            manager.Define(new AchievementDefinition("a", 5));
            manager.AddProgress("a");
            Assert.That(manager.AddProgress("a", int.MaxValue), Is.EqualTo(5));
            var tracker = new QuestTracker();
            tracker.OnQuestCompleted += (_, __) => completed++;
            var quest = tracker.Define(QuestDefinition.Create("q").AddObjective("o", "win", "x", 5).AutoActivate().Build());
            tracker.ReportProgress("win", "x");
            tracker.ReportProgress("win", "x", int.MaxValue);
            Assert.That(quest.GetProgress("o"), Is.EqualTo(5));
            tracker.ReportProgress("win", "x");
            manager.AddProgress("a");
            Assert.AreEqual(1, unlocked);
            Assert.AreEqual(1, completed);
            Assert.IsTrue(bag.RemoveItem("a", int.MaxValue));
            Assert.AreEqual(0, bag.GetCount("a"));
        }

        [Test]
        public void ReentrantCollectObservesCommittedBaseline()
        {
            long time = 0;
            double nested = 0;
            var producer = new ResourceProducer(10, 10, () => time);
            producer.OnFull += p => nested += p.Collect();
            time = 1000;
            Assert.That(producer.Collect() + nested, Is.EqualTo(10));
            time = 500;
            Assert.That(producer.Collect(), Is.Zero);
            time = 1000;
            Assert.That(producer.Pending, Is.Zero);
        }

        private sealed class Cloud : ICloudSaveBackend
        {
            public Action<CloudSaveData> Pending;
            public int Writes;
            public bool IsAvailable => true;
            public void Upload(CloudSaveData data, Action<bool> done) { Writes++; done(true); }
            public void Download(string key, Action<CloudSaveData> done) => Pending = done;
        }

        [Test]
        public void CloudSaveDropsSupersededAndRetiredDownloads()
        {
            var manager = new CloudSaveManager();
            var a = new Cloud();
            var b = new Cloud();
            manager.SetBackend(a);
            var local = new CloudSaveData("slot", new byte[1], 1, 1);
            int calls = 0;
            manager.Sync(local, _ => calls++);
            var old = a.Pending;
            manager.Sync(local, _ => calls++);
            old(null);
            manager.SetBackend(b);
            a.Pending(null);
            Assert.That(calls + a.Writes + b.Writes, Is.Zero);
        }

        [Test]
        public void RecipeRejectsOverflowInsteadOfReducingCost()
        {
            Assert.Throws<InvalidOperationException>(() => Recipe.Create("r")
                .AddInput("a", int.MaxValue).AddInput("a", 1).AddOutput("b", 1).Build());
        }

        [Test]
        public void NestedWalletNotificationsStayInCommitOrder()
        {
            var bag = new Inventory();
            var wallet = new Wallet();
            wallet.Add("gold", 10);
            var history = new System.Collections.Generic.List<long>();
            wallet.OnBalanceChanged += (_, __, ___, value) => history.Add(value);
            bag.OnChanged += _ => wallet.Add("gold", 1);
            var exchange = new InventoryExchange(bag, wallet);
            Assert.IsTrue(exchange.TryCommit(null, new[] { new ItemAmount("a", 1) },
                new[] { new CurrencyDelta("gold", -5) }));
            CollectionAssert.AreEqual(new long[] { 5, 6 }, history);
        }

        [Test]
        public void BrokenObserverDoesNotLoseRewardOrBlockNextListener()
        {
            long now = 0;
            var producer = new ResourceProducer(10, 10, () => now);
            producer.OnFull += _ => throw new InvalidOperationException("broken UI");
            int calls = 0;
            producer.OnFull += _ => calls++;
            now = 1000;
            Assert.AreEqual(10, producer.Collect());
            Assert.AreEqual(0, producer.Collect());
            Assert.AreEqual(1, calls);
        }
    }
}
