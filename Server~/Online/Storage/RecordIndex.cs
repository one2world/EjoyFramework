using EjoyFramework.GamePlay.Social;

namespace EjoyFramework.Online;

/// <summary>Secondary keys are derived from the authoritative payload in the same transaction.</summary>
internal static class RecordIndex
{
    public static IEnumerable<string> Keys(object record)
    {
        switch (record)
        {
            case Login login: yield return login.Player; break;
            case PresenceLease presence: yield return presence.Actor; break;
            case Membership group:
                foreach (string id in group.Seen.Keys) yield return id;
                break;
            case Invitation invite:
                yield return invite.SenderId;
                if (invite.RecipientId != invite.SenderId) yield return invite.RecipientId;
                break;
            case Search { Active: true } search:
                yield return "active";
                if (search.Status == SearchStatus.Queued) yield return "queued";
                if (search.Server != null) yield return "server/" + search.Server;
                if (search.MatchId != null) yield return "match/" + search.MatchId;
                if (search.RoomId != null) yield return "room/" + search.RoomId;
                foreach (string id in search.Members()) yield return "player/" + id;
                break;
        }
    }

    public static long? Expiry(object record) => record switch
    {
        Invitation invitation => invitation.ExpiresAt.AddMinutes(1).ToUnixTimeSeconds(),
        Receipt receipt => receipt.Until.ToUnixTimeSeconds(),
        FailureWindow window => window.Until.ToUnixTimeSeconds(),
        Login login => login.Until.ToUnixTimeSeconds(),
        PresenceLease presence => presence.Seen.AddSeconds(20).ToUnixTimeSeconds(),
        Search { Active: false } search => search.Until.ToUnixTimeSeconds(),
        DateTimeOffset until => until.ToUnixTimeSeconds(),
        _ => null
    };
}
