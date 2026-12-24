using EjoyFramework.GamePlay.Matchmaking;
using Microsoft.AspNetCore.Identity;

namespace EjoyFramework.Online;

internal record FailureWindow(int Count, DateTimeOffset Until);

internal sealed partial class OnlineState
{
    public RecordMap<FailureWindow> RoomFailures { get; init; } = new();
}

/// <summary>Salted verifiers stay in server-side membership and retry receipts. Invitations are a separate grant.</summary>
internal static class RoomAccess
{
    private static readonly PasswordHasher<string> Hasher = new();

    public static bool Valid(string password) => password is { Length: <= 128 } && !string.IsNullOrWhiteSpace(password);
    public static string Hash(string owner, string password) => Hasher.HashPassword(owner, password);

    public static bool Matches(string actor, string verifier, string value) =>
        Valid(value) && Hasher.VerifyHashedPassword(actor, verifier, value) != PasswordVerificationResult.Failed;

    public static OnlineError Check(OnlineState state, Membership room, string player, string address, string password)
    {
        if (room.Verifier == null) return room.Private ? OnlineError.Forbidden : OnlineError.None;
        if (!Valid(password)) return OnlineError.InvalidCredential;

        if (!state.Persistent)
            foreach (var (key, window) in state.RoomFailures)
                if (window.Until <= state.Now) state.RoomFailures.Remove(key);

        var limits = new (string Key, int Limit)[]
        {
            ("player/" + player, 5), ("room/" + room.Snapshot.Id, 40), ("ip/" + OnlineState.Digest(address), 20)
        };
        foreach (var (key, limit) in limits)
            if (state.RoomFailures.TryGetValue(key, out var window) && window.Until > state.Now && window.Count >= limit)
                return OnlineError.RateLimited;

        if (Matches(room.Snapshot.OwnerId, room.Verifier, password))
            return OnlineError.None;

        foreach (var (key, _) in limits)
        {
            var prior = state.RoomFailures.GetValueOrDefault(key);
            state.RoomFailures[key] = prior != null && prior.Until > state.Now
                ? prior with { Count = prior.Count + 1 } : new(1, state.Now.AddMinutes(1));
        }
        state.Dirty = true;
        return OnlineError.InvalidCredential;
    }
}
