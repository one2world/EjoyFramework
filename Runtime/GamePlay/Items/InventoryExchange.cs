using System;
using System.Collections.Generic;
using EjoyFramework.GamePlay.Crafting;

namespace EjoyFramework.GamePlay.Items
{
    /// <summary>Signed wallet change. Negative spends, positive credits.</summary>
    public readonly struct CurrencyDelta
    {
        public readonly string CurrencyId;
        public readonly long Amount;
        public CurrencyDelta(string currencyId, long amount)
        {
            if (string.IsNullOrEmpty(currencyId)) throw new ArgumentException(nameof(currencyId));
            if (amount == long.MinValue) throw new ArgumentOutOfRangeException(nameof(amount));
            CurrencyId = currencyId;
            Amount = amount;
        }
    }

    /// <summary>Reusable single-thread exchange. Stage on scratch storage, commit both stores,
    /// then publish notifications. No external I/O or distributed transaction is implied.</summary>
    public sealed class InventoryExchange
    {
        private readonly Inventory inventory, staged;
        private readonly Wallet wallet;
        private readonly Dictionary<string, long> balances = new Dictionary<string, long>(StringComparer.Ordinal);
        private readonly Dictionary<string, long> previous = new Dictionary<string, long>(StringComparer.Ordinal);
        private bool busy;

        public InventoryExchange(Inventory inventory, Wallet wallet = null)
        {
            this.inventory = inventory ?? throw new ArgumentNullException(nameof(inventory));
            this.wallet = wallet;
            staged = new Inventory(inventory.Catalog, inventory.Capacity);
        }

        public bool CanCommit(IReadOnlyList<ItemAmount> costs, IReadOnlyList<ItemAmount> rewards,
            IReadOnlyList<CurrencyDelta> currencies = null) => Execute(costs, rewards, currencies, false);

        public bool TryCommit(IReadOnlyList<ItemAmount> costs, IReadOnlyList<ItemAmount> rewards,
            IReadOnlyList<CurrencyDelta> currencies = null) => Execute(costs, rewards, currencies, true);

        private bool Execute(IReadOnlyList<ItemAmount> costs, IReadOnlyList<ItemAmount> rewards,
            IReadOnlyList<CurrencyDelta> currencies, bool commit)
        {
            if (busy) throw new InvalidOperationException("Exchange already in progress.");
            busy = true;
            try
            {
                staged.CopySlots(inventory);
                balances.Clear();
                previous.Clear();
                for (int i = 0; i < (costs?.Count ?? 0); i++)
                {
                    var cost = costs[i];
                    if (!staged.RemoveItem(cost.ItemId, cost.Count)) return false;
                }
                for (int i = 0; i < (rewards?.Count ?? 0); i++)
                {
                    var reward = rewards[i];
                    if (reward.Count <= 0 || staged.AddItem(reward.ItemId, reward.Count) != 0) return false;
                }
                for (int i = 0; i < (currencies?.Count ?? 0); i++)
                {
                    var change = currencies[i];
                    if (wallet == null || string.IsNullOrEmpty(change.CurrencyId)) return false;
                    if (!balances.TryGetValue(change.CurrencyId, out var value))
                    {
                        value = wallet.GetBalance(change.CurrencyId);
                        previous.Add(change.CurrencyId, value);
                    }
                    if (change.Amount < -value || change.Amount > long.MaxValue - value) return false;
                    balances[change.CurrencyId] = value + change.Amount;
                }
                if (!commit) return true;

                bool itemsChanged = costs?.Count > 0 || rewards?.Count > 0;
                if (itemsChanged) inventory.CopySlots(staged);
                foreach (var pair in balances) wallet.CommitBalance(pair.Key, pair.Value);
                if (itemsChanged) inventory.RaiseChanged();
                foreach (var pair in balances)
                {
                    long old = previous[pair.Key];
                    if (old != pair.Value) wallet.RaiseChanged(pair.Key, old, pair.Value);
                }
                return true;
            }
            finally { busy = false; }
        }
    }
}
