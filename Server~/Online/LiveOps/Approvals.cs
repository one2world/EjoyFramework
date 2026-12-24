using System.Text.Json;

namespace EjoyFramework.Online;

internal record Proposal(string Publisher, LiveCommand Publication, Settlement Settlement, DateTimeOffset Until,
    string Reviewer = null, string Decision = null, JsonElement? Result = null);
internal record ReviewCommand(string Action, Guid RequestId, LiveCommand Publication = null, Settlement Settlement = null);

internal sealed partial class OnlineState
{
    public RecordMap<Proposal> Proposals { get; init; } = new();

    public object Submit(string actor, ReviewCommand command)
    {
        if (command.Action != "Submit" || command.RequestId == Guid.Empty ||
            (command.Publication == null) == (command.Settlement == null) ||
            command.Publication is { Action: not ("SetConfig" or "Schedule" or "Rollback" or "Deliver") } ||
            command.Settlement?.OperationId?.StartsWith("mail:", StringComparison.Ordinal) == true)
            return new { error = "Conflict" };
        string id = command.RequestId.ToString("N");
        if (Proposals.TryGetValue(id, out var prior))
        {
            if (prior.Publisher != actor || prior.Publication != command.Publication ||
                JsonSerializer.Serialize(prior.Settlement) != JsonSerializer.Serialize(command.Settlement))
                return new { error = "Conflict" };
        }
        else
        {
            Proposals[id] = new(actor, command.Publication, command.Settlement, Now.AddHours(24));
            Audit(actor, "Submit", id);
        }
        return new { error = "None", id };
    }

    public object Review(string actor, ReviewCommand command, HashSet<string> players)
    {
        string id = command.RequestId.ToString("N");
        if (!Proposals.TryGetValue(id, out var proposal)) return new { error = "NotFound" };
        if (command.Action == "Inspect") return new { error = "None", proposal };
        if (command.Action is not ("Approve" or "Reject") || actor == proposal.Publisher)
            return new { error = "Forbidden" };
        if (proposal.Decision != null)
            return proposal.Decision == command.Action ? proposal.Result : new { error = "Conflict" };
        if (proposal.Until <= Now) return new { error = "Expired" };

        object result = new { error = "None" };
        if (command.Action == "Approve")
        {
            if (proposal.Settlement is { } batch)
            {
                if (!Known(players, batch.Target)) return new { error = "NotFound" };
                var (error, receipt) = Settle(proposal.Publisher, batch);
                result = new { error, receipt };
            }
            else result = new LiveOperations(this, players).Execute(new(proposal.Publisher, Role.Publisher), proposal.Publication);
        }
        Proposals[id] = proposal with { Decision = command.Action, Reviewer = actor,
            Result = JsonSerializer.SerializeToElement(result, StateStore.Json) };
        Audit(actor, command.Action, id);
        return result;
    }
}
