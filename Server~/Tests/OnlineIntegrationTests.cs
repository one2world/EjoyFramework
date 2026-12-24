using System;
using System.Net.Http;
using System.Threading.Tasks;
using EjoyFramework.Core.Http;
using EjoyFramework.GamePlay.Online;
using EjoyFramework.GamePlay.Matchmaking;
using EjoyFramework.GamePlay.Social;
using NUnit.Framework;

/// <summary>Test-only HTTP adapter. Install in a disposable Unity Editor test assembly via unity_probe.py.</summary>
public sealed class OnlineIntegrationTests : IHttpClient
{
    [Serializable] private sealed class Cancel { public string action = "Cancel", searchId; }

    public void Send(HttpRequest request, Action<HttpResponse> reply)
    {
        using var client = new HttpClient(new HttpClientHandler { AllowAutoRedirect = false });
        using var message = new HttpRequestMessage(System.Net.Http.HttpMethod.Post, request.Url);
        message.Content = new ByteArrayContent(request.Body);
        message.Content.Headers.ContentType = new System.Net.Http.Headers.MediaTypeHeaderValue("application/json");
        message.Headers.Add("Authorization", request.Headers["Authorization"]);
        using var response = client.SendAsync(message).GetAwaiter().GetResult();
        response.EnsureSuccessStatusCode();
        reply(HttpResponse.Success(200, response.Content.ReadAsByteArrayAsync().GetAwaiter().GetResult()));
    }

    private async Task<OnlineSession> Login(string key)
    {
        var result = await OnlineSession.LoginAsync(this, Environment.GetEnvironmentVariable("SMOKE_URL"),
            Environment.GetEnvironmentVariable(key), "device");
        Assert.AreEqual(OnlineError.None, result.Error);
        return result.Value;
    }

    [Test]
    public async Task TwoClients()
    {
        using var owner = await Login("SMOKE_A");
        using var guest = await Login("SMOKE_B");
        using var first = new HttpSocialService(owner);
        using var second = new HttpSocialService(guest);
        var friend = await first.InviteAsync(InvitationKind.Friend, guest.PlayerId, null, Guid.NewGuid());
        Assert.AreEqual(OnlineError.None, friend.Error);
        Assert.AreEqual(OnlineError.None, await second.RespondAsync(friend.Value.Id, InvitationState.Accepted, Guid.NewGuid()));
        using var host = new HttpRosterService(owner);
        using var peer = new HttpRosterService(guest);
        var room = await host.CreateRoomAsync("Private", 2, 1, Guid.NewGuid(), isPrivate: true, password: "invite-only", requireSeatApproval: true);
        Assert.IsTrue(room.Value.IsPrivate);
        Assert.AreEqual(0, (await peer.QueryAsync(new RoomQuery(5))).Value.Rooms.Count);
        var invitation = await first.InviteAsync(InvitationKind.Room, guest.PlayerId, room.Value.Id, Guid.NewGuid());
        Assert.AreEqual(OnlineError.None, invitation.Error);
        var joined = await peer.JoinByInviteAsync(new InviteCredential(invitation.Value.Id), Guid.NewGuid());
        Assert.AreEqual(2, joined.Value.PlayerCount);
        var roster = await host.SyncAsync(RosterKind.Room, room.Value.Id);
        Assert.AreEqual(OnlineError.None, await host.SetPropertiesAsync(roster.Value,
            new[] { new RosterProperty("map", "A") }, Guid.NewGuid(), true));
        Assert.AreEqual("A", (await peer.SyncAsync(RosterKind.Room, room.Value.Id)).Value.GetProperty("map"));

        using var sender = new HttpChatTransport(owner, ChatAudience.Group);
        using var receiver = new HttpChatTransport(guest, ChatAudience.Group);
        sender.Connect();
        receiver.Connect();
        string text = null;
        receiver.OnReceived += message => text = message.Text;
        Assert.AreEqual(OnlineError.None, await sender.SendAsync(room.Value.Id, "hello", Guid.NewGuid()));
        Assert.AreEqual(OnlineError.None, await receiver.PollAsync());
        Assert.AreEqual("hello", text);

        Assert.AreEqual(1, (await owner.CloudSaves.SaveAsync("main", new byte[] { 42 }, 0, Guid.NewGuid())).Value.version);
        Assert.AreEqual(42, (await owner.CloudSaves.LoadAsync("main")).Value.Data[0]);
        Assert.AreEqual(OnlineError.NotFound, (await guest.CloudSaves.LoadAsync("main")).Error);
        var request = new MatchmakingTicketRequest { PlayerId = owner.PlayerId, TeamSize = 1 };
        var search = Guid.NewGuid();
        request.GroupAttributes["searchId"] = search.ToString();
        Assert.AreEqual("Confirming", (await owner.QueueAsync(request, true)).Value.status);
        Assert.AreEqual("Assigned", (await owner.ConfirmMatchAsync(search, true)).Value.status);
        Assert.IsNotEmpty((await owner.GetMatchAsync()).Value.ticketId);
        await owner.PostAsync(OnlineEndpoint.Match, new Cancel { searchId = search.ToString("N") });
        var before = (await peer.SyncAsync(RosterKind.Room)).Value;
        Assert.IsTrue(before.RequiresPassword);
        var pending = await peer.RequestSeatChangeAsync(before, RoomMemberRole.Spectator, 0, Guid.NewGuid());
        Assert.AreEqual(OnlineError.None, pending.Error);
        var review = (await host.SyncAsync(RosterKind.Room)).Value;
        Assert.AreEqual(RoomMemberRole.Spectator, review.SeatRequests[0].Role);
        var confirmed = await host.ApproveSeatChangeAsync(review, review.SeatRequests[0].Id, Guid.NewGuid());
        Assert.IsTrue(confirmed.Value.IsSpectator(guest.PlayerId));
        var game = await owner.StartRoomMatchAsync(confirmed.Value, Guid.NewGuid(), "mode", "map", "", "east");
        Assert.AreEqual(OnlineError.None, game.Error);
        var observer = (await guest.GetMatchAsync()).Value;
        Assert.IsTrue(observer.IsSpectator);
        Assert.IsNotEmpty(observer.spectatorTicketId);
        Assert.IsTrue(string.IsNullOrEmpty(observer.ticketId));
        using var renewed = (await guest.RenewAsync()).Value;
        Assert.IsTrue(guest.IsDisposed);
        Assert.AreEqual(OnlineError.None, await renewed.LogoutAsync());
    }
}
