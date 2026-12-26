using System;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.GamePlay.CloudSave;
using EjoyFramework.GamePlay.Matchmaking;
using UnityEngine;

namespace EjoyFramework.GamePlay.Online
{
    public sealed partial class OnlineSession
    {
        private HttpCloudSaveBackend m_CloudSaves;
        public HttpCloudSaveBackend CloudSaves => m_CloudSaves ??= new HttpCloudSaveBackend(this);

        public async GameOperation<OnlineResult<OnlineSession>> RenewAsync(CancellationToken token = default)
        {
            var response = await SendAsync("session", new SessionRequest { action = "Renew" }, token);
            if (response.Error != OnlineError.None) return new OnlineResult<OnlineSession>(response.Error);
            var reply = Decode<SessionResponse>(response.Value);
            if (reply?.error != "None" || reply.playerId != PlayerId || string.IsNullOrEmpty(reply.token))
                return new OnlineResult<OnlineSession>(OnlineError.Unavailable);
            var next = new OnlineSession(m_Http, m_BaseUrl, PlayerId, reply.token);
            Dispose();
            return new OnlineResult<OnlineSession>(next);
        }

        internal static T Decode<T>(string body) where T : class
        {
            try { return JsonUtility.FromJson<T>(body); }
            catch (ArgumentException) { return null; }
        }

        internal async GameOperation<OnlineResult<T>> CallAsync<T>(OnlineEndpoint endpoint, object request,
            CancellationToken token) where T : ServiceReply
        {
            var response = await PostAsync(endpoint, request, token);
            if (response.Error != OnlineError.None) return new OnlineResult<T>(response.Error);
            var reply = Decode<T>(response.Value);
            if (reply == null || !Enum.TryParse(reply.error, out OnlineError error))
                return new OnlineResult<T>(OnlineError.Unavailable);
            return error == OnlineError.None ? new OnlineResult<T>(reply) : new OnlineResult<T>(error);
        }

        public GameOperation<OnlineResult<AssetSnapshot>> GetAssetsAsync(string operationId = null, CancellationToken token = default)
            => CallAsync<AssetSnapshot>(OnlineEndpoint.Assets, new Query("Read", operationId), token);

        public GameOperation<OnlineResult<MailPage>> GetMailAsync(int offset = 0, CancellationToken token = default)
            => CallAsync<MailPage>(OnlineEndpoint.Live, new Query("Mail", "inbox") { offset = offset }, token);

        public GameOperation<OnlineResult<MailGrant>> ClaimMailAsync(string id, Guid requestId, CancellationToken token = default)
            => CallAsync<MailGrant>(OnlineEndpoint.Live, new Query("Claim", id, requestId), token);

        public GameOperation<OnlineResult<LeaderboardPage>> GetLeaderboardAsync(string key, int offset = 0, CancellationToken token = default)
            => CallAsync<LeaderboardPage>(OnlineEndpoint.Live, new Query("Leaderboard", key) { offset = offset }, token);

        public GameOperation<OnlineResult<ConfigValue>> GetConfigAsync(string key, CancellationToken token = default)
            => CallAsync<ConfigValue>(OnlineEndpoint.Live, new Query("Config", key), token);

        public GameOperation<OnlineResult<ActivityInfo>> GetActivityAsync(string key, CancellationToken token = default)
            => CallAsync<ActivityInfo>(OnlineEndpoint.Live, new Query("Activity", key), token);

        public GameOperation<OnlineResult<GuildReply>> GuildAsync(GuildOperation operation, string id, Guid requestId,
            string target = null, CancellationToken token = default) =>
            CallAsync<GuildReply>(OnlineEndpoint.Live, new Query(operation.ToString(), id, requestId) { target = target }, token);

        [Serializable] internal sealed class Query
        {
            public string action, key, requestId, value, target;
            public int offset, limit = 20;
            public long version;
            public Query(string action, string key, Guid id = default)
            {
                this.action = action;
                this.key = key;
                requestId = id.ToString();
            }
        }
    }

    public enum GuildOperation { Guild, CreateGuild, JoinGuild, LeaveGuild, TransferGuild }
    [Serializable] public class ServiceReply { public string error; }
    [Serializable] public sealed class AssetSnapshot : ServiceReply { public long revision; public AssetAmount[] entries; public AssetReceipt receipt; }
    [Serializable] public sealed class AssetReceipt { public string operationId, source; public long revision; public AssetAmount[] changes; }
    [Serializable] public sealed class AssetAmount { public string kind, key; public long amount; }
    [Serializable] public sealed class ConfigValue : ServiceReply { public string value; public long version; }
    [Serializable] public sealed class ActivityInfo : ServiceReply { public string status; public ActivityWindow schedule; }
    [Serializable] public sealed class ActivityWindow { public long start, end; public string payload; }
    [Serializable] public sealed class MailPage : ServiceReply { public Letter[] mail; }
    [Serializable] public sealed class Letter { public string id, title, body, status, item; public int count; public long sent, end; }
    [Serializable] public sealed class MailGrant : ServiceReply { public string grantId; }
    [Serializable] public sealed class LeaderboardPage : ServiceReply { public RankedPlayer[] rows; }
    [Serializable] public sealed class RankedPlayer { public int rank; public string playerId, displayName; public long score; }
    [Serializable] public sealed class GuildReply : ServiceReply { public GuildInfo guild; }
    [Serializable] public sealed class GuildInfo { public string name; public Member[] members; }
    [Serializable] public sealed class Member { public string playerId, role; }
    [Serializable] public sealed class SaveRevision : ServiceReply { public long version; }

    public sealed class HttpCloudSaveBackend : IVersionedCloudSaveBackend
    {
        private readonly OnlineSession m_Session;
        internal HttpCloudSaveBackend(OnlineSession session) => m_Session = session;
        public bool IsAvailable => !m_Session.IsDisposed;

        public GameOperation<OnlineResult<SaveRevision>> SaveAsync(string key, byte[] data, long expectedVersion,
            Guid requestId, CancellationToken token = default) =>
            m_Session.CallAsync<SaveRevision>(OnlineEndpoint.Live, new OnlineSession.Query("Save", key, requestId)
                { value = Convert.ToBase64String(data), version = expectedVersion }, token);

        public async GameOperation<OnlineResult<CloudSaveData>> LoadAsync(string key, CancellationToken token = default)
        {
            var reply = await m_Session.CallAsync<LoadReply>(OnlineEndpoint.Live, new OnlineSession.Query("Load", key), token);
            if (reply.Error != OnlineError.None) return new OnlineResult<CloudSaveData>(reply.Error);
            var save = reply.Value.save;
            if (save?.data != null && save.key == key)
            {
                try { return new OnlineResult<CloudSaveData>(new CloudSaveData(key, Convert.FromBase64String(save.data), save.version, save.timestampMs)); }
                catch (FormatException) { }
            }
            return new OnlineResult<CloudSaveData>(OnlineError.Unavailable);
        }

        public async GameOperation<OnlineResult<CloudSaveData>> CommitAsync(CloudSaveData data, long expectedVersion,
            Guid requestId, CancellationToken token = default)
        {
            var reply = await SaveAsync(data.Key, data.Data, expectedVersion, requestId, token);
            if (reply.Error != OnlineError.None) return new OnlineResult<CloudSaveData>(reply.Error);
            return new OnlineResult<CloudSaveData>(new CloudSaveData(data.Key, data.Data, reply.Value.version, data.TimestampMs));
        }

        public void Upload(CloudSaveData data, Action<bool> onComplete) =>
            UploadCore(data, onComplete).Forget();

        private async GameOperation UploadCore(CloudSaveData data, Action<bool> onComplete)
        {
            bool success = IsAvailable && (await SaveAsync(data.Key, data.Data, Math.Max(0, data.Version - 1),
                Guid.NewGuid())).Error == OnlineError.None;
            onComplete?.Invoke(success);
        }

        public void Download(string key, Action<CloudSaveData> onComplete) =>
            DownloadCore(key, onComplete).Forget();

        private async GameOperation DownloadCore(string key, Action<CloudSaveData> onComplete)
        {
            var result = IsAvailable ? (await LoadAsync(key)).Value : null;
            onComplete?.Invoke(result);
        }

#pragma warning disable CS0649
        [Serializable] private sealed class LoadReply : ServiceReply { public Save save; }
        [Serializable] private sealed class Save { public string data, key; public long version, timestampMs; }
#pragma warning restore CS0649
    }
}
