using System;
using System.Net;
using System.Threading;
using System.Threading.Tasks;
using EjoyFramework.GamePlay.Matchmaking;

namespace EjoyFramework.GamePlay.Online
{
    [Serializable] public sealed class MatchStatus : ServiceReply
    {
        public string searchId, status, matchId, serverHost, ticketId;
        public int serverPort;
    }

    [Serializable] public sealed class ProgressInfo : ServiceReply
    {
        public int current, required;
        public string status;
    }

    public sealed partial class OnlineSession
    {
        public Task<OnlineResult<ProgressInfo>> GetProgressAsync(string key, CancellationToken token = default) =>
            CallAsync<ProgressInfo>(OnlineEndpoint.Live, new Query("Progress", key), token);

        public Task<OnlineResult<MatchStatus>> GetMatchAsync(CancellationToken token = default) =>
            CallAsync<MatchStatus>(OnlineEndpoint.Match, new MatchCommand { action = "Current" }, token);

        public Task<OnlineResult<MatchStatus>> ConfirmMatchAsync(Guid searchId, bool accept, CancellationToken token = default) =>
            CallAsync<MatchStatus>(OnlineEndpoint.Match,
                new MatchCommand { action = accept ? "Accept" : "Decline", searchId = searchId.ToString("N") }, token);

        public Task<OnlineResult<MatchStatus>> QueueAsync(MatchmakingTicketRequest request, bool requireAcceptance,
            CancellationToken token = default)
        {
            var attributes = request.GroupAttributes;
            if (!attributes.TryGetValue("searchId", out string search)) throw new ArgumentException("Missing searchId.");
            attributes.TryGetValue("partyId", out string party);
            attributes.TryGetValue("partyRevision", out string version);
            attributes.TryGetValue("region", out string region);
            attributes.TryGetValue("fallbackRegion", out string fallback);
            return CallAsync<MatchStatus>(OnlineEndpoint.Match, new MatchCommand
            {
                action = "Start", searchId = search, teamSize = request.TeamSize,
                partyId = party, partyRevision = long.TryParse(version, out long revision) ? revision : -1,
                gameMode = request.GameMode, map = request.Map, buildId = request.BuildId, region = region,
                fallbackRegion = fallback, requireAcceptance = requireAcceptance
            }, token);
        }

        [Serializable] private sealed class MatchCommand
        {
            public string action, searchId, gameMode, map, buildId, region, fallbackRegion, partyId;
            public long partyRevision;
            public int teamSize;
            public bool requireAcceptance;
        }
    }

    /// <summary>Use the game's bound UDP socket for the challenge and for all subsequent candidate checks.</summary>
    public sealed class DatagramRoute
    {
        private readonly OnlineSession m_Session;
        private readonly string m_Match;
        private string m_Proof;
        public IPEndPoint Relay { get; private set; }
        public IPEndPoint Candidate { get; private set; }

        public DatagramRoute(OnlineSession session, string matchId)
        {
            m_Session = session ?? throw new ArgumentNullException(nameof(session));
            m_Match = matchId ?? throw new ArgumentNullException(nameof(matchId));
        }

        /// <summary>Probe from the same socket on both peers. Only an authenticated game handshake may select direct.</summary>
        public async Task<IPEndPoint> SelectAsync(Func<IPEndPoint, CancellationToken, Task<bool>> tryDirect,
            TimeSpan timeout, CancellationToken token = default)
        {
            var candidate = Candidate;
            if (candidate == null) return Relay;
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
            deadline.CancelAfter(timeout);
            try
            {
                if (await tryDirect(candidate, deadline.Token) && !deadline.IsCancellationRequested && Candidate == candidate)
                    return candidate;
            }
            catch (OperationCanceledException) when (!token.IsCancellationRequested && deadline.IsCancellationRequested) { }
            token.ThrowIfCancellationRequested();
            return Relay;
        }

        public async Task<OnlineError> OpenAsync(IPAddress node,
            Func<IPEndPoint, byte[], CancellationToken, Task<byte[]>> exchange, CancellationToken token = default)
        {
            Relay = Candidate = null;
            m_Proof = null;
            var result = await Request("Open", token);
            if (result.Error != OnlineError.None) return result.Error;
            var reply = result.Value;
            if (reply.probe?.Length != 64 || reply.port < 1 || reply.port > 65535) return OnlineError.Unavailable;
            var probe = new byte[32];
            for (int i = 0; i < probe.Length; i++)
                if (!byte.TryParse(reply.probe.Substring(i * 2, 2), System.Globalization.NumberStyles.HexNumber,
                    System.Globalization.CultureInfo.InvariantCulture, out probe[i])) return OnlineError.Unavailable;
            var endpoint = new IPEndPoint(node, reply.port);
            byte[] proof = await exchange(endpoint, probe, token);
            if (proof?.Length != 32) return OnlineError.Unavailable;
            m_Proof = BitConverter.ToString(proof).Replace("-", "");
            var status = await RefreshAsync(token);
            if (status == OnlineError.None) Relay = endpoint;
            return status;
        }

        public async Task<OnlineError> RefreshAsync(CancellationToken token = default)
        {
            var result = await Request("Confirm", token);
            if (result.Error != OnlineError.None) return result.Error;
            Candidate = null;
            var parts = result.Value.candidate?.Split(':');
            if (parts?.Length == 2 && IPAddress.TryParse(parts[0], out var ip) && ushort.TryParse(parts[1], out var port))
                Candidate = new IPEndPoint(ip, port);
            return OnlineError.None;
        }

        public async Task<OnlineError> CloseAsync(CancellationToken token = default)
        {
            var result = await Request("Close", token);
            Relay = Candidate = null;
            m_Proof = null;
            return result.Error;
        }

        private Task<OnlineResult<Reply>> Request(string action, CancellationToken token) =>
            m_Session.CallAsync<Reply>(OnlineEndpoint.Datagram, new Command
                { action = action, matchId = m_Match, playerId = m_Session.PlayerId, proof = m_Proof }, token);

        [Serializable] private sealed class Command { public string action, matchId, playerId, proof; }
#pragma warning disable CS0649
        [Serializable] private sealed class Reply : ServiceReply { public string probe, candidate; public int port; }
#pragma warning restore CS0649
    }
}
