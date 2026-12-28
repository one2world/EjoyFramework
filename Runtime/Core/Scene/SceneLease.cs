using System;
using EjoyFramework.Core.Scheduling;

namespace EjoyFramework.Core.Scene
{
    public enum SceneLeaseState { Loading, Ready, Releasing, Released, Failed, ReleaseFailed }

    /// <summary>Owns one additive scene. Native operations already started must finish before release.</summary>
    public sealed class SceneLease : IDisposable
    {
        private readonly ISceneManager m_Manager;
        private OperationSource<bool> m_Release;
        public string AssetName { get; }
        public SceneLeaseState State { get; private set; }
        public string Error { get; private set; }
        public bool IsTerminal => State == SceneLeaseState.Released || State == SceneLeaseState.Failed;
        public float Progress { get; private set; }
        public bool IsCancellationRequested { get; private set; }
        public bool ActivationRequested { get; private set; }

        public SceneLease(ISceneManager manager, string assetName, int priority = 0, bool activateOnLoad = true)
        {
            m_Manager = manager ?? throw new ArgumentNullException(nameof(manager));
            if (string.IsNullOrEmpty(assetName)) throw new ArgumentException("Scene name required.", nameof(assetName));
            AssetName = assetName;
            ActivationRequested = activateOnLoad;
            manager.LoadSceneUpdate += Updated;
            manager.LoadSceneSuccess += Loaded;
            manager.LoadSceneFailure += LoadFailed;
            manager.UnloadSceneSuccess += Unloaded;
            manager.UnloadSceneFailure += UnloadFailed;
            try { manager.LoadScene(assetName, priority, this); }
            catch (Exception ex) { Error = ex.Message; Finish(SceneLeaseState.Failed); }
        }

        public void Activate()
        {
            if (!IsCancellationRequested && State == SceneLeaseState.Loading) ActivationRequested = true;
        }

        private void Updated(object sender, LoadSceneUpdateEventArgs e)
        {
            if (ReferenceEquals(e.UserData, this) && !IsCancellationRequested) Progress = e.Progress;
        }

        private void Loaded(object sender, LoadSceneSuccessEventArgs e)
        {
            if (ReferenceEquals(e.UserData, this)) MountCompleted();
        }

        internal void MountCompleted()
        {
            if (State != SceneLeaseState.Loading) return;
            Progress = 1;
            State = SceneLeaseState.Ready;
            if (IsCancellationRequested) Release();
        }

        private void LoadFailed(object sender, LoadSceneFailureEventArgs e)
        {
            if (!ReferenceEquals(e.UserData, this) || State != SceneLeaseState.Loading) return;
            Error = e.ErrorMessage;
            Finish(IsCancellationRequested ? SceneLeaseState.Released : SceneLeaseState.Failed);
        }

        private void Unloaded(object sender, UnloadSceneSuccessEventArgs e)
        {
            if (ReferenceEquals(e.UserData, this) && State == SceneLeaseState.Releasing)
                Finish(SceneLeaseState.Released);
        }

        private void UnloadFailed(object sender, UnloadSceneFailureEventArgs e)
        {
            if (ReferenceEquals(e.UserData, this) && State == SceneLeaseState.Releasing)
                ReleaseFailed(e.ErrorMessage);
        }

        public void Cancel() => Dispose();

        public void Dispose()
        {
            IsCancellationRequested = true;
            if (State == SceneLeaseState.Ready || State == SceneLeaseState.ReleaseFailed) Release();
        }

        public GameOperation ReleaseAsync()
        {
            if (IsTerminal) return GameOperation.Completed;
            if (m_Release == null || m_Release.Operation.IsFaulted)
                m_Release = new OperationSource<bool>(deferContinuations: true);
            Dispose();
            return m_Release.Operation;
        }

        private void Release()
        {
            State = SceneLeaseState.Releasing;
            Error = null;
            try { m_Manager.UnloadScene(AssetName, this); }
            catch (Exception ex) { ReleaseFailed(ex.Message); }
        }

        private void ReleaseFailed(string message)
        {
            Error = message;
            State = SceneLeaseState.ReleaseFailed;
            m_Release?.TrySetException(new FrameworkException(message));
        }

        private void Finish(SceneLeaseState state)
        {
            State = state;
            m_Manager.LoadSceneUpdate -= Updated;
            m_Manager.LoadSceneSuccess -= Loaded;
            m_Manager.LoadSceneFailure -= LoadFailed;
            m_Manager.UnloadSceneSuccess -= Unloaded;
            m_Manager.UnloadSceneFailure -= UnloadFailed;
            m_Release?.TrySetResult(true);
        }
    }

    /// <summary>One main-thread transition channel. Only the newest selection may start after cleanup.</summary>
    public sealed class SceneSlot : IDisposable
    {
        private readonly ISceneManager m_Manager;
        private long m_Selection;
        public SceneLease Current { get; private set; }

        public SceneSlot(ISceneManager manager) => m_Manager = manager ?? throw new ArgumentNullException(nameof(manager));

        public async GameOperation<SceneLease> SwitchAsync(string assetName, int priority = 0, bool activateOnLoad = true)
        {
            long selection = ++m_Selection;
            if (Current != null) await Current.ReleaseAsync();
            if (selection != m_Selection) throw new OperationCanceledException();
            var next = new SceneLease(m_Manager, assetName, priority, activateOnLoad);
            if (selection != m_Selection)
            {
                await next.ReleaseAsync();
                throw new OperationCanceledException();
            }
            return Current = next;
        }

        public GameOperation ReleaseAsync()
        {
            ++m_Selection;
            return Current?.ReleaseAsync() ?? GameOperation.Completed;
        }

        public void Dispose() => _ = ReleaseAsync();
    }
}
