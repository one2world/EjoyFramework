using System;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.GamePlay.Matchmaking;

namespace EjoyFramework.GamePlay.CloudSave
{
    public interface IVersionedCloudSaveBackend : ICloudSaveBackend
    {
        GameOperation<OnlineResult<CloudSaveData>> LoadAsync(string key, CancellationToken token = default);
        GameOperation<OnlineResult<CloudSaveData>> CommitAsync(CloudSaveData data, long expectedVersion,
            Guid requestId, CancellationToken token = default);
    }

    public enum CloudSyncAction { UpToDate, Downloaded, Uploaded }

    public sealed class CloudSyncReceipt
    {
        public CloudSyncAction Action { get; }
        public CloudSaveData Data { get; }

        internal CloudSyncReceipt(CloudSyncAction action, CloudSaveData data)
        {
            Action = action;
            Data = data;
        }
    }

    public interface IVersionedCloudSync
    {
        GameOperation<OnlineResult<CloudSyncReceipt>> SyncVersionedAsync(CloudSaveData local, Guid requestId, CancellationToken token);
    }

    public static class CloudSync
    {
        /// <summary>Returns a receipt only after remote confirmation. Preserve requestId for an identical retry.</summary>
        public static GameOperation<OnlineResult<CloudSyncReceipt>> SyncAsync(this ICloudSaveManager manager,
            CloudSaveData local, Guid requestId, CancellationToken token = default)
        {
            if (manager == null) throw new ArgumentNullException(nameof(manager));
            if (local == null) throw new ArgumentNullException(nameof(local));
            if (requestId == Guid.Empty) throw new ArgumentException("A stable request ID is required.", nameof(requestId));
            return manager is IVersionedCloudSync builtin ? builtin.SyncVersionedAsync(local, requestId, token)
                : GameOperation.FromResult(new OnlineResult<CloudSyncReceipt>(OnlineError.Unavailable));
        }
    }
}
