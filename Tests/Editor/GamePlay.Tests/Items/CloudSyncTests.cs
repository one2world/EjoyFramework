using System;
using System.Threading;
using System.Threading.Tasks;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.GamePlay.CloudSave;
using EjoyFramework.GamePlay.Matchmaking;
using NUnit.Framework;

namespace EjoyFramework.GamePlay.Tests
{
    public class CloudSyncTests
    {
        private sealed class Backend : IVersionedCloudSaveBackend
        {
            public bool IsAvailable => true;
            public OnlineResult<CloudSaveData> Read = new OnlineResult<CloudSaveData>(OnlineError.NotFound);
            public readonly OperationSource<OnlineResult<CloudSaveData>> Write = new OperationSource<OnlineResult<CloudSaveData>>();
            public long Expected = -1;
            public Guid Id;
            public GameOperation<OnlineResult<CloudSaveData>> LoadAsync(string key, CancellationToken token) => GameOperation.FromResult(Read);
            public GameOperation<OnlineResult<CloudSaveData>> CommitAsync(CloudSaveData data, long expectedVersion, Guid requestId, CancellationToken token)
            {
                Expected = expectedVersion;
                Id = requestId;
                return Write.Operation;
            }
            public void Upload(CloudSaveData data, Action<bool> done) => throw new NotSupportedException();
            public void Download(string key, Action<CloudSaveData> done) => throw new NotSupportedException();
        }

        [TestCase(OnlineError.Timeout)]
        [TestCase(OnlineError.Unavailable)]
        [TestCase(OnlineError.Cancelled)]
        public async Task FailedReadDoesNotCreate(OnlineError error)
        {
            var manager = new CloudSaveManager();
            var backend = new Backend { Read = new OnlineResult<CloudSaveData>(error) };
            manager.SetBackend(backend);
            var response = await manager.SyncAsync(new CloudSaveData("a", new byte[1], 1, 1), Guid.NewGuid());
            Assert.AreEqual(error, response.Error);
            Assert.AreEqual(-1, backend.Expected);
        }

        [TestCase(false, false)]
        [TestCase(true, false)]
        [TestCase(false, true)]
        public async Task WaitsForConditionalCommit(bool conflict, bool retired)
        {
            var manager = new CloudSaveManager { DefaultPolicy = ConflictResolution.PreferLocal };
            var backend = new Backend { Read = new OnlineResult<CloudSaveData>(new CloudSaveData("a", new byte[1], 7, 1)) };
            manager.SetBackend(backend);
            var id = Guid.NewGuid();
            var data = new CloudSaveData("a", new byte[2], 8, 2);
            var pending = manager.SyncAsync(data, id);
            Assert.IsFalse(pending.IsCompleted);
            Assert.AreEqual(7, backend.Expected);
            Assert.AreEqual(id, backend.Id);
            if (retired) manager.Shutdown();
            backend.Write.SetResult(conflict ? new OnlineResult<CloudSaveData>(OnlineError.Conflict) : new OnlineResult<CloudSaveData>(data));
            var result = await pending;
            Assert.AreEqual(retired ? OnlineError.Cancelled : conflict ? OnlineError.Conflict : OnlineError.None, result.Error);
            if (result.Error == OnlineError.None) Assert.AreEqual(CloudSyncAction.Uploaded, result.Value.Action);
        }
    }
}
