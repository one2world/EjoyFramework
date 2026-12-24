using System.Data.Common;

namespace EjoyFramework.Online;

internal sealed class Maintenance(StateStore store, bool outbox, ILogger<Maintenance> log) : BackgroundService
{
    protected override async Task ExecuteAsync(CancellationToken token)
    {
        using var timer = new PeriodicTimer(TimeSpan.FromSeconds(5));
        while (await timer.WaitForNextTickAsync(token))
        {
            try
            {
                await store.Run(state =>
                {
                    state.EnableOutbox = outbox;
                    state.Storage.Prune(state.Now.ToUnixTimeSeconds());
                    new MatchService(state).Sweep();
                    new RosterService(state).Sweep();
                    return true;
                }, token);
            }
            catch (DbException e) { log.LogWarning("Storage maintenance delayed ({Code})", e.ErrorCode); }
        }
    }
}
