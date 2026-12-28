# UDP transport and tick-session validation

`EjoyFramework.GamePlay.Netcode.Transport.UdpNetTransport` runs on its constructing thread. Use an IPv4 literal for the destination. The default bind is loopback. Select a reachable local interface explicitly for LAN or server use. Keep the existing transport alive across ticks.

## Choose capacity once

```csharp
var transport = new UdpNetTransport(buffers: UdpBufferOptions.MobileClient);
transport.OnData += (peer, payload) => Decode(peer, payload.Array, payload.Offset, payload.Count);
transport.Connect("127.0.0.1", port);
// Each game tick on the owner thread
transport.Poll();
if (transport.ClientState == NetConnectionState.Connected &&
    !transport.TrySend(0, command, NetDeliveryMethod.ReliableOrdered))
    DeferCommand(command);
```

Store the transport on the session owner. Dispose at session end. Decode synchronously. The segment is borrowed **only during the callback**. Its backing array can be larger than the message and can be reused immediately. Copy only the valid range to application-owned storage for deferred work. Callers can reuse send buffers immediately after acceptance. Keep ownership of deferred commands until accepted.

| Profile | 256 B | 1 KiB | 2 KiB | 4 KiB | 16 KiB | 64 KiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| MobileClient | 32 | 32 | 32 | 8 | 4 | 2 |
| ListenServer | 128 | 128 | 64 | 16 | 8 | 4 |
| DedicatedServer | 256 | 256 | 256 | 64 | 32 | 16 |

Counts apply **per direction per transport**, shared across peers. All named profiles are strict. For example, `new UdpBufferOptions(32, 32, 32, 8, 4, 2)` reserves 656 KiB of payload storage across both directions at open, excluding metadata, socket queues and scratch space. Tune for simultaneous assemblies, queued callbacks and unacknowledged sends in each size class. A strict class never borrows from a larger class. One server receiving three concurrent 64 KiB messages needs at least three receive slots in that class.

The parameterless transport preserves elastic admission. It starts with MobileClient counts and grows from Core `BufferPool<byte>` on a miss. Growth can allocate. The transport reuses its high-water inventory until shutdown and leaves global pool settings unchanged.

- `TrySend` returns false for a disconnected peer or reliable backpressure. Retry later with a bounded application queue. `Send` throws on refusal. Invalid arguments still throw. Best-effort acceptance provides no delivery guarantee.
- Strict receive exhaustion can drop best-effort traffic. Reliable messages require queue admission before ACK and can be retransmitted. Drain callbacks promptly. A positive `Poll(maxEvents, maxDataBytes)` byte budget smaller than one message discards that message permanently, even if reliable. Zero defers delivery. Set the budget for the largest valid message.
- Sample `GetBufferStats()` on the owner thread. Track `ReservedBytes`, `InUseBytes`, `PeakInUseBytes`, `OutstandingBuffers`, `AvailableBuffers`, `ActiveAssemblies`, `QueuedPayloadBytes` and `PendingReliableBytes`. Monitor deltas of `BufferMisses`, `FallbackRentals`, `CapacityDrops`, `OversizedDrops` and `FragmentTimeouts`. Drain and check outstanding leases before shutdown. Shutdown releases inventory back to Core.

## Delivery and lifetime

Protocol v1 uses Hello, Challenge, Confirm and Ready with random session nonces. It is incompatible with FPSSample protocol4. Session checks reject stale packets. Provide authentication and encryption separately. `TickSessionWelcomeCodec` validates session, world, schema, tick rate and controlled entity. A transport ACK does not confirm simulation.

- Messages up to 65,536 bytes use 1,100-byte fragments. ReliableOrdered uses stop-and-wait with retransmission from the retained payload. Unreliable accepts unseen messages up to 63 sequence positions behind the newest. UnreliableSequenced discards obsolete messages.
- Per peer, four unordered, one sequenced and one reliable assembly slot cover interleaving. Single datagrams bypass assembly. Fragments fill their final buffer directly. Completion hands the lease to the event queue. Timeout, eviction, disconnect, callback failure and shutdown release ownership.
- Default 8 peers, maximum 128. Each peer allows 64 pending reliable messages and 1 MiB of logical reliable payload. Data admission stops at 256 queued events or 4 MiB of received payload. Control events have extra headroom. One poll reads up to 256 datagrams. New arrivals wait for the next poll. Recursive polling is rejected. Subscriber exceptions count towards `CallbackFailures`.

## Measure on the target

```sh
dotnet test Tools~/Netcode/EjoyFramework.GamePlay.Netcode.Session.Tests.csproj -c Release
dotnet run --project Tools~/Netcode/EjoyFramework.Udp.ProcessProbe.csproj -c Release -- alloc 1800
```

Use `alloc` alone for a short check. The probe opens two real IPv4 loopback sockets, verifies a deliberate allocation, warms all sizes, checks 100,000 idle poll pairs and sends 132,000 messages. The two largest sizes use reliable delivery and wait for ACK. Each mixed round sends all six sizes then sleeps 5 ms. Exit code 0 requires expected delivery, zero measured allocations, no misses, drops or callback failures and clean release.

For a Unity Development Player include [UdpAllocationProbe.cs](../Tools~/Netcode/UdpAllocationProbe.cs) in a validation assembly. Call `UdpAllocationProbe.Run(2, new EjoyFramework.Core.Unity.UnityAllocationProbe(), UnityEngine.Debug.Log)` on the main thread in a dedicated test player. This blocks the frame loop. Use a positive control on each backend. A meter reading zero for the intentional allocation is unusable.

.NET 8 reuses SocketAddress. Unity macOS, Linux, iOS and Android use POSIX sockets and Unity Windows uses Winsock. Other managed .NET Standard targets retain an allocating endpoint fallback. Measurements cover managed allocation on the owner thread after warm-up within capacity. Startup, handshake, subscriber changes, application allocations, exceptional paths, native memory and elastic growth are outside this claim.

### POSIX receive buffer on IL2CPP

The native call writes directly into the transport's existing 64 KiB byte array. Only the first `count` bytes returned by a successful receive are valid. Neither the unused tail nor an empty poll is required to clear old bytes. The managed allocation counter cannot detect temporary native buffers.

When upgrading Unity, inspect the generated `PosixSocket_recvfrom` wrapper in `EjoyFramework.GamePlay.Netcode.cpp`. On Unity 6000.6.5f1 for iOS, `[In, Out]` passes the address of the first array element and preserves the last socket error. An out-only declaration generated a temporary allocation, zero fill, full copy back and free per call. Check the generated code and run `ReusedReceiveBufferDeliversOnlyTheCurrentPayload` alongside the real socket allocation cases.

## Weak-network validation

Build the probe in Release first. Use a fresh output directory per run. For single input remove `--batch-inputs`. Repeat with 30, 60 and 120 Hz. Use `--impaired` in place of `--mobile-jitter` for the retransmission profile. Omit authority and batching for the reliable fragmentation test.

```sh
python3 Tools~/Netcode/run_udp_process_probe.py --dotnet dotnet \
  --dll Tools~/Netcode/bin/EjoyFramework.Udp.ProcessProbe/Release/net8.0/EjoyFramework.Udp.ProcessProbe.dll \
  --output /tmp/ejoy-udp-60-batch --authority --tick-rate 60 --mobile-jitter --batch-inputs
```

One server and two client processes use real loopback sockets through an impairment relay. In this run the 106 ± 17 ms one-way profile with 23 drops per 1,000 packets yielded the following totals. Missing ticks sum `missing - startupMissing` for both players. Packet counts come from the two clients. Allocation measurements are separate.

| Hz | Single packets | Batch packets | Single missing | Batch missing |
| ---: | ---: | ---: | ---: | ---: |
| 30 | 12,157 | 999 | 0 | 0 |
| 60 | 12,628 | 994 | 2 | 1 |
| 120 | 13,254 | 1,049 | 2 | 0 |

All six runs met the scenario thresholds. The separate impaired transport and 30/60 Hz authority runs also passed. Timing changes with scheduling. These tests do not establish zero input loss or diagnose gameplay timing on physical devices. See [redundant inputs](TickAuthoritativeSession.md#redundant-udp-inputs).

For an explicitly built validation player use `--player`. Run socket-audited processes separately from launching editors. The audit checks IPv4 UDP bindings and TCP listeners owned by the runner and its child processes using lsof on macOS and socket inodes on Linux. When Linux denies descriptor access it falls back to checking every new binding in the network namespace against a pre-launch baseline. Development players may broadcast discovery. On headless Linux use a display backend such as Xvfb. With `--rounds 2` the same processes reconnect. A relay endpoint changes only on a fresh loopback Hello. Validate fresh session identity, gameplay thresholds and stale state removal in the consumer.

## Results on macOS ARM64, 2026-12-24

.NET 8 Release measured **0 B** for idle polling and every message size. The positive control measured 4,120 B. Unity 6000.6.5f1 Mono and IL2CPP Development Players each observed the deliberate allocation once and recorded **0 GC.Alloc events** for idle polling, every size and a two-second mixed phase. Both players finished with 671,744 B reserved per endpoint, 65,536 B peak in use, zero outstanding buffers and zero misses. Unity counts events. The .NET probe counts bytes.

A separate .NET 8 comparison used default constructors on both revisions. It measured from client send to server callback including polling, with 128 warm-up iterations and 4,096 samples per size (512 for 16 and 64 KiB). Values are medians of three runs against baseline `4de62970d142`. These are same-host measurements under the local scheduler.

| Bytes | Prior B/message | Current B/message | Prior P50 / P95 µs | Current P50 / P95 µs |
| ---: | ---: | ---: | ---: | ---: |
| 64 | 3,570 | 0 | 72.17 / 82.71 | 51.08 / 72.46 |
| 1,100 | 4,607 | 0 | 71.38 / 82.75 | 51.96 / 74.29 |
| 1,101 | 4,751 | 0 | 72.33 / 82.04 | 50.42 / 74.58 |
| 4,096 | 7,380 | 0 | 58.00 / 79.58 | 46.08 / 70.83 |
| 16,384 | 39,017 | 0 | 101.92 / 116.58 | 100.21 / 124.92 |
| 65,536 | 148,480 | 0 | 231.38 / 297.58 | 250.83 / 324.08 |

The 16 and 64 KiB cases have higher P95 latency. Keep high-frequency inputs small and measure large reliable transfers against the frame budget. Android ARM64 IL2CPP APK and unsigned iOS ARM64 Xcode builds succeeded. Mobile, Windows and Linux runtime allocation results remain unverified.

A separate ten-minute .NET 8 run used eight MobileClient endpoints against one DedicatedServer on the same thread. Clients sent reliable 64 B, 4 KiB and 16 KiB payloads in rotating bursts. The server echoed each received segment back during its callback. After 240 warm-up rounds, 33,994 measured rounds (271,952 requests plus replies) allocated 0 B. Round and client markers matched. Server peak leased storage reached 147,456 B with zero misses, capacity drops or outstanding leases at completion.

The 1,800-second .NET 8 mixed phase completed 205,387 rounds (1,232,322 additional messages) with 0 B allocated on the measured thread. Both endpoints reported 671,744 B reserved, 65,536 B peak, zero misses and zero outstanding buffers. Shutdown reduced reserved bytes to zero.
