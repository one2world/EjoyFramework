# Tick-authoritative server profile

`TickAuthoritativeServer<TCommand,TCodec>` is an explicitly constructed alternative to the legacy `INetcodeServer` path. It owns one budgeted transport pump, peer inboxes, a private `TickClock` and `EcsLoop`; it borrows the World, game systems and optional capture sink.

## Selected path

`RunFrame(serverDelta)` performs exactly one bounded transport poll, then exactly one ECS frame. Receive callbacks only admit command copies. Client packets do not supply simulation duration and never advance the clock.

Before each tick, every authorized participant is checked against the common preceding completed tick, then all selections are sealed. Game systems execute once per World tick, not per peer. `ActiveCommands` is a borrowed tick-scoped span; missing-input policy belongs to those systems.

The completion sink runs after despawn processing. Application capture must finish first; all peer flights are then revalidated and completed without intervening callbacks. Only afterward are `LastCompletedTick` and processed-command diagnostics published. Application capture must stage data rather than advertise uncommitted acknowledgments.

## Authorization and peer identity

- `ConnectionObserved` is not authentication. The owner validates the remote identity, schema and controlled-entity assignment before calling `AuthorizePeer` with a trusted expected context.
- Context is never derived from the incoming packet. Fresh epoch tuples and a coherent baseline are required after reconnect, reset or reassignment; this adapter does not authenticate or globally police epoch freshness.
- Handles contain server-instance identity, slot generation and transport connection ID. Delayed grants/revokes using a reused slot or another server's handle are rejected.
- The transport must not reuse a connection ID while older events for it remain deliverable. Local generations cannot distinguish an ambiguous stale transport callback.
- During a tick, revocation only marks a pending removal. Inboxes are closed after the whole tick commits; the entire removal batch is closed before transport kicks or `PeerClosed` notifications. Notification-triggered further revocations are bounded by peer capacity. Disposal is rejected throughout removal processing, including reentry from a transport's `Kick` implementation.
- Closed-peer diagnostics survive until slot reuse. `LastProcessedCommandTick` advances only for a successfully completed tick with actual input; it is neither packet acknowledgment nor proof that every preceding tick had a command.

## Limits and ownership

Options are immutable. Peer/window counts, poll events/data, and per-peer decode work are bounded. Byte budgets must fit one maximum configured legal frame. Unauthorized/unknown data consumes global poll resources but is dropped before codec execution or inbox allocation. Quotas reset once per server frame, not per packet.

`IBudgetedNetTransport` is mandatory; there is no unbounded TCP fallback. The current bounded Loopback can intentionally discard individually oversized packets, including reliable ones. It bounds consumed events and delivered bytes, not queued memory, arbitrary callback CPU time or all allocations. Loopback still copies payloads and invocation lists; only the warmed nonallocating-fake session path has allocation assertions.

Use the World and transport exclusively. Do not simultaneously drive them with a legacy server, `NetcodeRunner`, `EcsWorldComponent`, another loop or an external poll. Systems are registered before Start. This is not an IO sandbox or a general rollback coordinator.

## Failure semantics

Unexpected transport, codec or owner callback exceptions are caught inside session handlers and latched because transports can swallow subscriber exceptions. They are rethrown at the owned boundary before further useful execution.

Begin/simulation/despawn/capture/completion failure faults the entire session. Active flights fail, inboxes close, subscriptions detach and shutdown is attempted. Original exceptions and already-applied World values remain; the real clock can be ahead of `LastCompletedTick`. Earlier fully committed ticks are not rolled back. Recreate from a coherent baseline and fresh epochs—no automatic retry or clock reset is provided.

Cleanup continues across failures. `CleanupFailure` records the first cleanup error, and a throwing transport cannot be claimed fully shut down. Fault shutdown does not call application peer notifications. Normal removal notifications can themselves fault the session after their completed tick has already committed.

## Example and tests

[TickAuthorityScenario](../Samples~/EcsDemo/TickAuthorityScenario.md) creates two real in-memory Loopback peers, explicitly performs local fixture authorization, sends reordered commands, and demonstrates an explicitly neutral missing-input policy. Its 8 Hz sample configuration does not alter the framework's 30 Hz default.

The standalone session suite source-links the production implementation, Loopback, and real Core/ECS dependencies. No fake ECS or logging runtime is substituted; the test-only transport is used solely for deterministic fault/budget/allocation scenarios.

**Current status:** implementation and tests are written. The C# review found a sample interface mismatch and disposal reentry during idle revocation; both were fixed and statically reverified. The separate security review found no confirmed vulnerabilities within the documented ownership/codec/authorization contracts. No build or tests have run. This profile is not accepted for production use yet; scoped static approvals are not end-to-end runtime validation.

## Redundant UDP inputs

Keep snapshots on `UnreliableSequenced`. Send independent tick inputs on `Unreliable`.
The UDP receiver admits unseen complete messages up to 63 sequence positions behind
the newest delivered unordered message. The sender keeps the shared v1 unreliable
sequence space for compatibility, so intervening snapshots can increase that distance.
Only a successful enqueue marks delivery. Each peer has four concurrent unordered
fragment slots in addition to its reliable and sequenced slots. Disconnect resets
window state. Older receivers still discard late messages.

### Enable batches

Both ends must agree to use EJTB v1 before the client switches. There is no automatic
negotiation. The server defaults to one ordinary EJTI frame per packet. Opt in with
`new TickServerOptions(maxInputsPerPacket: 13, maxPeerInputsPerFrame: 64)`
for one new command plus up to twelve previous commands. Single frames still work.
The default input work budget equals MaxPeerPacketsPerFrame. Budget for catch-up
and bursts separately from the packet and byte limits. A batch exceeding the
remaining command budget is dropped whole. Duplicates and rejected entries count
toward decode work. Configure poll and peer byte limits for the largest packet used.

Use `GetSendRange` to trim acknowledged inputs and detect history gaps. Encode each
tick with TickInputFrameCodec into reusable storage. The writer copies each frame,
so the encode buffer may be reused immediately. Limit batches to the negotiated
count even when space remains. This example accepts pre-encoded frames in send order.

```csharp
static void SendInputs(UdpNetTransport transport, byte[] buffer,
    ReadOnlySpan<ArraySegment<byte>> frames)
{
    var writer = new TickInputBatchCodec.Writer(buffer);
    foreach (var frame in frames)
    {
        if (writer.Count < 13 && writer.TryAppend(frame.AsSpan())) continue;
        if (writer.Count > 0)
            transport.Send(0, new ArraySegment<byte>(buffer, 0, writer.BytesWritten),
                NetDeliveryMethod.Unreliable);
        writer = new TickInputBatchCodec.Writer(buffer);
        if (!writer.TryAppend(frame.AsSpan()))
            transport.Send(0, frame, NetDeliveryMethod.Unreliable);
    }
    if (writer.Count > 0)
        transport.Send(0, new ArraySegment<byte>(buffer, 0, writer.BytesWritten),
            NetDeliveryMethod.Unreliable);
}
```

Use a separate buffer of TickInputBatchCodec.MaxBytes bytes. A frame too large for
the envelope can still use the single-frame path subject to transport limits.
The writer and reader borrow their buffers synchronously. Keep bytes unchanged
while reading. See [wire format](NetcodeTickProtocol.md#ejtb-v1).

### Diagnose missed inputs

Call `TryGetUnreliableStats` on UdpNetTransport for reordered deliveries, duplicate
and too-old datagrams, and fragment slot evictions. `TryGetPeerDiagnostics` on the
server exposes InputsThisFrame and QuotaDropsThisFrame alongside the packet and byte
budgets. InputStats counts admitted, duplicate, stale, outside-window and rejected
commands, malformed envelopes, and missing selections at tick completion. Its
LastAcceptedLead is the most recently accepted command tick minus the simulated
tick at admission. AverageBatchSize excludes single packets. Compare these totals
between samples. LastAdmission only describes the most recent decode attempt.

An input received after its simulation deadline stays stale. On a missing action,
record the original command tick and the server's ActiveCommands selection at
TickInput before investigating gameplay execution. Redundancy cannot repair an
already committed tick.

### Reproduce the two-client experiment

From the repository root build `dotnet build Tools~/Netcode/EjoyFramework.Udp.ProcessProbe.csproj -c Release`.
Run the following with and without `--batch-inputs`, using a fresh output directory
per run. Repeat at 30, 60 and 120 Hz.

```sh
python3 Tools~/Netcode/run_udp_process_probe.py --dotnet dotnet \
  --dll Tools~/Netcode/bin/EjoyFramework.Udp.ProcessProbe/Release/net8.0/EjoyFramework.Udp.ProcessProbe.dll \
  --output /tmp/ejoy-udp-60-batch --authority --tick-rate 60 --mobile-jitter --batch-inputs
```

The local relays schedule 89–123 ms in each direction and discard 23 of every
1000 datagrams on a deterministic cycle. The clients poll every 5 and 33 ms with
up to 12 redundant ticks and a one-third-second horizon. Compare inputs and packets
in each client report. Subtract startupMissing from missing to isolate gaps after
the first actual command. The pass condition checks progress, sums and clean exits.
It allows missing inputs. Scheduling and authorization times vary between runs.

### Local baseline, 2026-12-24

The .NET probe extrapolates from the largest observed server tick offset across
welcome and snapshot arrivals. Previously it extrapolated only from the welcome
and used each snapshot as a floor. The 33 ms client once processed 89 inputs at
30 Hz with that estimator, failing the unchanged threshold of more than 90.
After the probe correction the same client processed 157 inputs, then 160 and
161 in two additional single-frame runs. This is a test clock change only.

| Hz | Single inputs / packets | Batched inputs / packets | Missing after first input, single / batch |
| --- | --- | --- | --- |
| 30 | 11586 / 11586 | 11906 / 966 | 3 / 1 |
| 60 | 12402 / 12402 | 12472 / 982 | 0 / 0 |
| 120 | 13295 / 13295 | 13004 / 969 | 4 / 1 |

Totals cover both clients in one six-second simulation per mode and rate.
Input counts include redundant entries. Packet counts exclude control traffic.
The reduction in packet count does not measure bandwidth or prove that a
specific action will execute on its intended tick.
