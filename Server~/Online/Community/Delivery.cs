namespace EjoyFramework.Online;

internal record DispatchCommand(string Action, long After = 0);
internal record Envelope(string Player, Notice Event);

internal sealed partial class OnlineState
{
    public RecordMap<Envelope> Outbox { get; init; } = new();
    public RecordMap<long> Watermarks { get; init; } = new();

    // One trusted downstream consumer. The high-water mark is committed only after explicit acknowledgement.
    public object Dispatch(DispatchCommand request)
    {
        long cursor = Watermarks.GetValueOrDefault("outbox");
        var batch = Outbox.FirstPage(64).OrderBy(e => e.Event.Sequence).Take(64).ToArray();
        if (request.Action == "Read") return new { error = "None", cursor, items = batch };
        if (request.Action != "Ack" || request.After < 0) return new { error = "Conflict" };
        if (request.After <= cursor) return new { error = "None", cursor };
        if (!batch.Any(x => x.Event.Sequence == request.After)) return new { error = "Conflict" };
        foreach (var e in batch.Where(x => x.Event.Sequence <= request.After))
            Outbox.Remove(e.Event.Sequence.ToString());
        Watermarks["outbox"] = request.After;
        Dirty = true;
        return new { error = "None", cursor = request.After };
    }
}
