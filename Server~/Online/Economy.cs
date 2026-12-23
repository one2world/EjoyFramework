using EjoyFramework.GamePlay.Items;
using System.Text.Json;

namespace EjoyFramework.Online;

internal record AssetChange(string Kind, string Key, long Amount);
internal record Settlement(string Target, string OperationId, AssetChange[] Changes);
internal record LedgerEntry(string OperationId, string Source, string Fingerprint, long Revision, DateTimeOffset At,
    AssetChange[] Changes);
internal record Assets(long Revision, Dictionary<string,long> Balances, Dictionary<string,int> Items);

internal sealed partial class OnlineState
{
    public RecordMap<Assets> Holdings { get; init; } = new();
    public RecordMap<LedgerEntry> Ledger { get; init; } = new();

    public object Balance(string player, string operationId)
    {
        var assets = Holdings.GetValueOrDefault(player) ?? new Assets(0, new(), new());
        var entries = assets.Balances.Select(p => new AssetChange("Currency", p.Key, p.Value))
            .Concat(assets.Items.Select(p => new AssetChange("Item", p.Key, p.Value))).ToArray();
        return new { error = "None", assets.Revision, entries, receipt = Ledger.GetValueOrDefault(player + "/" + operationId) };
    }

    // Stage every delta on private domain models. A failed batch must not mutate the live aggregate.
    public (string Error, LedgerEntry Receipt) Settle(string source, Settlement batch)
    {
        if (string.IsNullOrWhiteSpace(batch.OperationId) || batch.OperationId.Length > 128 ||
            batch.Changes is not { Length: > 0 and <= 64 }) return ("Conflict", null);
        string key = batch.Target + "/" + batch.OperationId;
        string fingerprint = Digest(JsonSerializer.Serialize(batch));
        if (Ledger.TryGetValue(key, out var prior))
            return prior.Fingerprint == fingerprint ? ("None", prior) : ("Conflict", null);

        var current = Holdings.GetValueOrDefault(batch.Target) ?? new Assets(0, new(), new());
        var wallet = new Wallet();
        var inventory = new Inventory(capacity: 256);
        foreach (var (id, amount) in current.Balances) wallet.Set(id, amount);
        foreach (var (id, count) in current.Items) inventory.AddItem(id, count);
        foreach (var delta in batch.Changes)
        {
            if (delta == null || string.IsNullOrWhiteSpace(delta.Key) || delta.Key.Length > 96 ||
                delta.Amount is 0 or long.MinValue) return ("Conflict", null);
            if (delta.Kind == "Currency")
            {
                if (delta.Amount > 0)
                {
                    if (wallet.GetBalance(delta.Key) > long.MaxValue - delta.Amount) return ("Full", null);
                    wallet.Add(delta.Key, delta.Amount);
                }
                else if (!wallet.TrySpend(delta.Key, -delta.Amount)) return ("Conflict", null);
            }
            else if (delta.Kind == "Item" && delta.Amount is >= -2147483647 and <= int.MaxValue)
            {
                int count = (int)delta.Amount;
                if (count > 0)
                {
                    if (inventory.GetCount(delta.Key) > int.MaxValue - count ||
                        inventory.AddItem(delta.Key, count) != 0) return ("Full", null);
                }
                else if (!inventory.RemoveItem(delta.Key, -count)) return ("Conflict", null);
            }
            else return ("Conflict", null);
        }
        var entry = new LedgerEntry(batch.OperationId, source, fingerprint, current.Revision + 1, Now, batch.Changes);
        Holdings[batch.Target] = new(entry.Revision, new(wallet.Balances),
            inventory.Slots.ToDictionary(s => s.ItemId, s => s.Count));
        Ledger.Add(key, entry);
        Notify(batch.Target, "Assets", source, batch.OperationId);
        return ("None", entry);
    }
}
