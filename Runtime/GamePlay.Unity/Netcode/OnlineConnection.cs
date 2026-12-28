using System;
using System.Net;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.GamePlay.Matchmaking;

namespace EjoyFramework.GamePlay.Online
{
    [Serializable] public sealed class MatchStatus : ServiceReply
    {
        public string searchId, status, matchId, serverHost, ticketId, role, spectatorTicketId;
        public bool IsSpectator => role == "Spectator";
        public int serverPort;
        public long epoch;
        public bool recovering;
    }

    [Serializable] public sealed class ProgressInfo : ServiceReply
    {
        public int current, required;
        public string status;
    }

    [Serializable] public sealed class MatchRegion
    {
        public string id;
        public int available;
    }

    [Serializable] public sealed class RegionList : ServiceReply
    {
        public MatchRegion[] regions;
    }

    public sealed partial class OnlineSession
    {
        internal CancellationToken Lifetime => m_Lifetime.Token;

        public GameOperation<OnlineResult<RegionList>> GetRegionsAsync(string buildId, CancellationToken token = default) =>
            CallAsync<RegionList>(OnlineEndpoint.Match, new MatchCommand { action = "Regions", buildId = buildId }, token);

        public GameOperation<OnlineResult<ProgressInfo>> GetProgressAsync(string key, CancellationToken token = default) =>
            CallAsync<ProgressInfo>(OnlineEndpoint.Live, new Query("Progress", key), token);

        public GameOperation<OnlineResult<MatchStatus>> GetMatchAsync(CancellationToken token = default) =>
            CallAsync<MatchStatus>(OnlineEndpoint.Match, new MatchCommand { action = "Current" }, token);

        public GameOperation<OnlineResult<MatchStatus>> ConfirmMatchAsync(Guid searchId, bool accept, CancellationToken token = default) =>
            CallAsync<MatchStatus>(OnlineEndpoint.Match,
                new MatchCommand { action = accept ? "Accept" : "Decline", searchId = searchId.ToString("N") }, token);

        public GameOperation<OnlineResult<MatchStatus>> StartRoomMatchAsync(RosterSnapshot room, Guid searchId,
            string gameMode, string map, string buildId, string region, bool requireAcceptance = false,
            CancellationToken token = default)
        {
            if (room == null || room.Kind != RosterKind.Room) throw new ArgumentException(nameof(room));
            return CallAsync<MatchStatus>(OnlineEndpoint.Match, new MatchCommand
            {
                action = "Start", searchId = searchId.ToString("N"), roomId = room.Id, roomRevision = room.Revision,
                gameMode = gameMode, map = map, buildId = buildId, region = region, requireAcceptance = requireAcceptance
            }, token);
        }

        public GameOperation<OnlineResult<MatchStatus>> QueueAsync(MatchmakingTicketRequest request, bool requireAcceptance,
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
            public string roomId;
            public long partyRevision, roomRevision;
            public int teamSize;
            public bool requireAcceptance;
        }
    }

    /// <summary>One active transport per match. Call from the Unity thread on resume or network changes.</summary>
    public sealed class GameConnection : IDisposable
    {
        private readonly OnlineSession m_Session;
        private readonly string m_Match;
        private CancellationTokenSource m_Attempt;
        private IDisposable m_Transport;
        private readonly CancellationTokenRegistration m_Logout;
        private bool m_Disposed;
        public long Epoch { get; private set; }

        public GameConnection(OnlineSession session, string matchId)
        {
            m_Session = session ?? throw new ArgumentNullException(nameof(session));
            m_Match = matchId ?? throw new ArgumentNullException(nameof(matchId));
            m_Logout = session.Lifetime.Register(Dispose);
        }

        /// <summary>Connect must authenticate the returned transport before transferring ownership.</summary>
        public async GameOperation<OnlineError> ReconnectAsync(Func<MatchStatus, CancellationToken, GameOperation<IDisposable>> connect,
            CancellationToken token = default)
        {
            if (connect == null) throw new ArgumentNullException(nameof(connect));
            if (m_Disposed || token.IsCancellationRequested) return OnlineError.Cancelled;
            using var attempt = CancellationTokenSource.CreateLinkedTokenSource(token, m_Session.Lifetime);
            var prior = m_Attempt;
            m_Attempt = attempt;
            prior?.Cancel();
            try
            {
                var result = await m_Session.GetMatchAsync(attempt.Token);
                if (attempt.IsCancellationRequested) return OnlineError.Cancelled;
                if (result.Error != OnlineError.None) return result.Error;
                var match = result.Value;
                if (match.matchId != m_Match || match.epoch < Epoch) return OnlineError.Conflict;
                if (match.recovering || string.IsNullOrEmpty(match.IsSpectator ? match.spectatorTicketId : match.ticketId)) return OnlineError.Unavailable;
                var transport = await connect(match, attempt.Token);
                if (attempt.IsCancellationRequested || m_Attempt != attempt)
                {
                    transport?.Dispose();
                    return OnlineError.Cancelled;
                }
                if (transport == null) return OnlineError.Unavailable;
                var previous = m_Transport;
                m_Transport = transport;
                Epoch = match.epoch;
                if (previous != transport) previous?.Dispose();
                return OnlineError.None;
            }
            catch (OperationCanceledException) when (attempt.IsCancellationRequested) { return OnlineError.Cancelled; }
            finally { if (m_Attempt == attempt) m_Attempt = null; }
        }

        public void Dispose()
        {
            if (m_Disposed) return;
            m_Disposed = true;
            m_Logout.Dispose();
            m_Attempt?.Cancel();
            m_Transport?.Dispose();
            m_Transport = null;
        }
    }

    /// <summary>Use the game's bound UDP socket for the challenge and for all subsequent candidate checks.</summary>
    public sealed class DatagramRoute
    {
        private readonly OnlineSession m_Session;
        private readonly string m_Match;
        private string m_Proof;
        private int m_Revision;

        private bool IsCurrent(int revision, CancellationToken token) =>
            revision == m_Revision && !token.IsCancellationRequested && !m_Session.IsDisposed;
        public IPEndPoint Relay { get; private set; }
        public IPEndPoint Candidate { get; private set; }

        public DatagramRoute(OnlineSession session, string matchId)
        {
            m_Session = session ?? throw new ArgumentNullException(nameof(session));
            m_Match = matchId ?? throw new ArgumentNullException(nameof(matchId));
        }

        /// <summary>Probe from the same socket on both peers. Only an authenticated game handshake may select direct.</summary>
        public async GameOperation<IPEndPoint> SelectAsync(Func<IPEndPoint, CancellationToken, GameOperation<bool>> tryDirect,
            TimeSpan timeout, CancellationToken token = default)
        {
            int revision = m_Revision;
            token.ThrowIfCancellationRequested();
            if (m_Session.IsDisposed) return null;
            var candidate = Candidate;
            if (candidate == null) return Relay;
            using var deadline = CancellationTokenSource.CreateLinkedTokenSource(token);
            deadline.CancelAfter(timeout);
            try
            {
                if (await tryDirect(candidate, deadline.Token) && !deadline.IsCancellationRequested && IsCurrent(revision, token) && Candidate == candidate)
                    return candidate;
            }
            catch (OperationCanceledException) when (!token.IsCancellationRequested && deadline.IsCancellationRequested) { }
            token.ThrowIfCancellationRequested();
            return IsCurrent(revision, token) ? Relay : null;
        }

        public async GameOperation<OnlineError> OpenAsync(IPAddress node,
            Func<IPEndPoint, byte[], CancellationToken, GameOperation<byte[]>> exchange, CancellationToken token = default)
        {
            int revision = ++m_Revision;
            Relay = Candidate = null;
            m_Proof = null;
            var result = await Request("Open", token);
            if (!IsCurrent(revision, token)) return OnlineError.Cancelled;
            if (result.Error != OnlineError.None) return result.Error;
            var reply = result.Value;
            if (reply.probe?.Length != 64 || reply.port < 1 || reply.port > 65535) return OnlineError.Unavailable;
            var probe = new byte[32];
            for (int i = 0; i < probe.Length; i++)
                if (!byte.TryParse(reply.probe.Substring(i * 2, 2), System.Globalization.NumberStyles.HexNumber,
                    System.Globalization.CultureInfo.InvariantCulture, out probe[i])) return OnlineError.Unavailable;
            var endpoint = new IPEndPoint(node, reply.port);
            byte[] proof = await exchange(endpoint, probe, token);
            if (!IsCurrent(revision, token)) return OnlineError.Cancelled;
            if (proof?.Length != 32) return OnlineError.Unavailable;
            m_Proof = BitConverter.ToString(proof).Replace("-", "");
            var status = await ConfirmAsync(revision, token);
            if (!IsCurrent(revision, token)) return OnlineError.Cancelled;
            if (status == OnlineError.None) Relay = endpoint;
            return status;
        }

        public GameOperation<OnlineError> RefreshAsync(CancellationToken token = default) =>
            ConfirmAsync(++m_Revision, token);

        private async GameOperation<OnlineError> ConfirmAsync(int revision, CancellationToken token)
        {
            var result = await Request("Confirm", token);
            if (!IsCurrent(revision, token)) return OnlineError.Cancelled;
            if (result.Error != OnlineError.None) return result.Error;
            Candidate = null;
            var parts = result.Value.candidate?.Split(':');
            if (parts?.Length == 2 && IPAddress.TryParse(parts[0], out var ip) && ushort.TryParse(parts[1], out var port))
                Candidate = new IPEndPoint(ip, port);
            return OnlineError.None;
        }

        public async GameOperation<OnlineError> CloseAsync(CancellationToken token = default)
        {
            ++m_Revision;
            var pending = Request("Close", token);
            Relay = Candidate = null;
            m_Proof = null;
            return (await pending).Error;
        }

        private GameOperation<OnlineResult<Reply>> Request(string action, CancellationToken token) =>
            m_Session.CallAsync<Reply>(OnlineEndpoint.Datagram, new Command
                { action = action, matchId = m_Match, playerId = m_Session.PlayerId, proof = m_Proof }, token);

        [Serializable] private sealed class Command { public string action, matchId, playerId, proof; }
#pragma warning disable CS0649
        [Serializable] private sealed class Reply : ServiceReply { public string probe, candidate; public int port; }
#pragma warning restore CS0649
    }
}
