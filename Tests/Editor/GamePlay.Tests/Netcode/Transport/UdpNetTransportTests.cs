using System;
using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Threading;
using EjoyFramework.GamePlay.Netcode.Transport;
using NUnit.Framework;

namespace EjoyFramework.GamePlay.Tests.Netcode
{
    public sealed class DatagramErrorTests
    {
        [TestCase(SocketError.NetworkUnreachable, true)]
        [TestCase(SocketError.HostUnreachable, true)]
        [TestCase(SocketError.Interrupted, true)]
        [TestCase(SocketError.NoBufferSpaceAvailable, true)]
        [TestCase(SocketError.NotSocket, false)]
        [TestCase(SocketError.AccessDenied, false)]
        public void OnlyRecoverableDatagramErrorsAreDropped(SocketError error, bool recoverable)
        {
            Assert.AreEqual(recoverable, UdpNetTransport.IsTransient(error));
        }
    }

    public sealed class UdpNetTransportTests
    {
        private UdpNetTransport server, client;
        private int peer;
        [SetUp] public void Setup()
        {
            server = new UdpNetTransport(retrySeconds: 0.02, timeoutSeconds: 1);
            client = new UdpNetTransport(retrySeconds: 0.02, timeoutSeconds: 1);
            server.OnClientConnected += id => peer = id;
            server.StartServer(0); client.Connect("127.0.0.1", server.LocalPort);
            Pump(() => peer > 0 && client.ClientState == NetConnectionState.Connected);
        }
        // Exercise the real wire parser with controlled send order on a connected loopback peer.
        private void Datagram(uint sequence, NetDeliveryMethod method, int fragment = 0, int count = 1)
        {
            const System.Reflection.BindingFlags flags = System.Reflection.BindingFlags.NonPublic | System.Reflection.BindingFlags.Instance;
            var instance = typeof(UdpNetTransport).GetField("m_Client", flags).GetValue(client);
            var send = typeof(UdpNetTransport).GetMethod("Packet", flags);
            var data = new byte[count == 1 ? 1 : 1200];
            data[0] = (byte)sequence;
            var kind = Enum.Parse(send.GetParameters()[1].ParameterType, "Data");
            send.Invoke(client, new object[] { instance, kind, method, sequence, new ArraySegment<byte>(data), fragment, count });
        }

        [Test]
        public void BootstrapPing_AcknowledgesDelayedFirstProbe()
        {
            var type = typeof(UdpNetTransport).GetNestedType("PeerTelemetry", System.Reflection.BindingFlags.NonPublic);
            var telemetry = Activator.CreateInstance(type, true);
            var begin = type.GetMethod("BeginPing");
            var first = begin.Invoke(telemetry, new object[] { 0d, 0.02d });
            for (int i = 1; i <= 10; i++) begin.Invoke(telemetry, new object[] { i * 0.02, 0.02d });
            type.GetMethod("AcknowledgePing").Invoke(telemetry, new object[] { first, 0.21d });
            Assert.AreEqual(1, type.GetProperty("RttSampleCount").GetValue(telemetry));
        }

        [Test]
        public void Broadcast_BackpressureDoesNotAbortFanout()
        {
            var packet = new ArraySegment<byte>(new byte[16]);
            for (int i = 0; i < 128 && server.TrySend(peer, packet); i++) { }
            Assert.IsFalse(server.TrySend(peer, packet));
            Assert.DoesNotThrow(() => server.Broadcast(packet));
        }

        [Test]
        public void UnorderedDeduplicatesWithinWindowAndIsIndependentOfSnapshots()
        {
            var received = new System.Collections.Generic.List<byte>();
            server.OnData += (_, d) => received.Add(d.Array[d.Offset]);
            var loose = NetDeliveryMethod.Unreliable;
            Datagram(102, loose);
            Datagram(200, NetDeliveryMethod.UnreliableSequenced);
            Datagram(199, NetDeliveryMethod.UnreliableSequenced);
            Datagram(100, loose);
            Datagram(101, loose);
            Datagram(100, loose);
            Datagram(38, loose);
            Datagram(39, loose);
            Pump(() => received.Count >= 5);
            CollectionAssert.AreEqual(new byte[] { 102, 200, 100, 101, 39 }, received);
            Assert.True(server.TryGetUnreliableStats(peer, out var stats));
            Assert.AreEqual(3, stats.Reordered);
            Assert.AreEqual(1, stats.Duplicates);
            Assert.AreEqual(1, stats.TooOld);
        }

        [Test]
        public void InterleavedFragmentsSurviveWrapAndIndependentNewerDelivery()
        {
            var received = new System.Collections.Generic.List<byte>();
            server.OnData += (_, d) => received.Add(d.Array[d.Offset]);
            var loose = NetDeliveryMethod.Unreliable;
            Datagram(uint.MaxValue - 1, loose);
            Datagram(uint.MaxValue, loose, 0, 2);
            Datagram(0, loose, 1, 2);
            Datagram(1, loose);
            Datagram(0, loose, 0, 2);
            Datagram(uint.MaxValue, loose, 1, 2);
            Pump(() => received.Count >= 4);
            CollectionAssert.AreEqual(new byte[] { 254, 1, 0, 255 }, received);
        }

        [Test]
        public void FragmentPressureIsBoundedAndSendUsesOnlySelectedSlice()
        {
            var received = new System.Collections.Generic.List<byte>();
            server.OnData += (_, d) => received.Add(d.Array[d.Offset]);
            for (uint i = 1; i <= 5; i++) Datagram(i, NetDeliveryMethod.Unreliable, 0, 2);
            Datagram(5, NetDeliveryMethod.Unreliable, 1, 2);
            var data = new byte[] { 11, 42, 13 };
            client.Send(0, new ArraySegment<byte>(data, 1, 1), NetDeliveryMethod.UnreliableSequenced);
            data[1] = 0;
            Pump(() => received.Count >= 2);
            CollectionAssert.AreEqual(new byte[] { 5, 42 }, received);
            Assert.True(server.TryGetUnreliableStats(peer, out var stats));
            Assert.AreEqual(1, stats.FragmentEvictions);
        }

        [TestCase(0, NetDeliveryMethod.Unreliable)]
        [TestCase(64, NetDeliveryMethod.Unreliable)]
        [TestCase(1100, NetDeliveryMethod.UnreliableSequenced)]
        [TestCase(1101, NetDeliveryMethod.Unreliable)]
        [TestCase(4096, NetDeliveryMethod.UnreliableSequenced)]
        [TestCase(16384, NetDeliveryMethod.ReliableOrdered)]
        [TestCase(65536, NetDeliveryMethod.ReliableOrdered)]
        public void RealSocketsAllocateNothingAfterWarmup(int size, NetDeliveryMethod method)
        {
            var bytes = new byte[size];
            if (size != 0) bytes[size - 1] = 77;
            var payload = new ArraySegment<byte>(bytes);
            int received = 0;
            bool valid = true;
            server.OnData += (_, data) =>
            {
                valid &= data.Count == size && (size == 0 || data.Array[data.Offset + size - 1] == 77);
                received++;
            };
            int rounds = size > 4096 ? 8 : 64;
            TestDelegate run = () =>
            {
                for (int i = 0; i < rounds; i++)
                {
                    int target = received + 1;
                    client.Send(0, payload, method);
                    long deadline = Stopwatch.GetTimestamp() + Stopwatch.Frequency;
                    do
                    {
                        server.Poll();
                        client.Poll();
                        if (Stopwatch.GetTimestamp() > deadline) throw new TimeoutException("Loopback did not complete");
                    } while (received < target || client.GetBufferStats().PendingReliableBytes != 0);
                }
            };
            run();
            run();
            var watch = Stopwatch.StartNew();
            Messages.NetcodeCodecAllocationTests.AssertZero(run);
            watch.Stop();
            Assert.IsTrue(valid);
            Assert.AreEqual(3 * rounds, received);
            Assert.AreEqual(0, server.GetBufferStats().OutstandingBuffers);
            Assert.AreEqual(0, client.GetBufferStats().OutstandingBuffers);
            TestContext.WriteLine($"UDP size={size} method={method} rounds={rounds} us={watch.Elapsed.TotalMilliseconds * 1000 / rounds:F2}");
        }

        [Test]
        public void EmptyPollAllocatesNothingAfterWarmup()
        {
            TestDelegate run = () => { for (int i = 0; i < 1000; i++) { server.Poll(); client.Poll(); } };
            run();
            Messages.NetcodeCodecAllocationTests.AssertZero(run);
        }

        private void ReconnectWithSingleBuffer()
        {
            client.Dispose();
            server.Dispose();
            peer = 0;
            var budget = new UdpBufferOptions(1, 0, 1, 0, 0, 0);
            server = new UdpNetTransport(buffers: budget, retrySeconds: 0.02, timeoutSeconds: 1);
            client = new UdpNetTransport(buffers: budget, retrySeconds: 0.02, timeoutSeconds: 1);
            server.OnClientConnected += id => peer = id;
            server.StartServer(0);
            client.Connect("127.0.0.1", server.LocalPort);
            Pump(() => peer != 0 && client.ClientState == NetConnectionState.Connected);
        }

        [Test]
        public void StrictCapacityDefersAckAndDoesNotStarveTheOtherDirection()
        {
            ReconnectWithSingleBuffer();
            int delivered = 0;
            server.OnData += (_, __) => delivered++;
            var bytes = new ArraySegment<byte>(new byte[64]);
            client.Send(0, bytes, NetDeliveryMethod.Unreliable);
            var wait = Stopwatch.StartNew();
            while (server.GetBufferStats().QueuedPayloadBytes == 0 && wait.ElapsedMilliseconds < 500) server.Poll(0, 0);
            Assert.AreEqual(64, server.GetBufferStats().QueuedPayloadBytes);
            Assert.True(client.TrySend(0, bytes));
            Assert.False(client.TrySend(0, bytes));
            Assert.True(server.TrySend(peer, bytes));
            while (server.GetBufferStats().CapacityDrops == 0 && wait.ElapsedMilliseconds < 750)
            {
                server.Poll(0, 0);
                client.Poll();
            }
            Assert.Greater(server.GetBufferStats().CapacityDrops, 0);
            Assert.AreEqual(64, client.GetBufferStats().PendingReliableBytes);
            Pump(() => delivered == 2 && client.GetBufferStats().OutstandingBuffers == 0
                && server.GetBufferStats().OutstandingBuffers == 0);
            Assert.Greater(client.Retransmissions, 0);
            Assert.AreEqual(0, client.GetBufferStats().FallbackRentals);
            Assert.AreEqual(0, server.GetBufferStats().FallbackRentals);
        }

        [Test]
        public void RetransmitReusesOwnedBytesAndDeduplicates()
        {
            var payload = new ArraySegment<byte>(new byte[1200]);
            int delivered = 0;
            server.OnData += (_, __) => delivered++;
            TestDelegate sendAgain = () => client.Poll();
            for (int i = 1; i <= 2; i++)
            {
                client.Send(0, payload);
                Thread.Sleep(35);
                if (i == 1) sendAgain();
                else Messages.NetcodeCodecAllocationTests.AssertZero(sendAgain);
                Assert.GreaterOrEqual(client.Retransmissions, i);
                Assert.AreEqual(1, client.GetBufferStats().OutstandingBuffers);
                Pump(() => delivered >= i && client.GetBufferStats().OutstandingBuffers == 0);
                Assert.AreEqual(i, delivered);
            }
        }

        [Test]
        public void IncompleteUnorderedMessagesExpireOnLiveConnections()
        {
            Datagram(20, NetDeliveryMethod.Unreliable, 0, 2);
            Pump(() => server.GetBufferStats().ActiveAssemblies == 1);
            Pump(() => server.GetBufferStats().FragmentTimeouts == 1);
            Assert.AreEqual(0, server.GetBufferStats().OutstandingBuffers);
            Assert.AreEqual(NetConnectionState.Connected, client.ClientState);
        }

        [Test]
        public void ReplacementAndDisconnectReleasePartialMessagesAndReliableQueue()
        {
            Datagram(1, NetDeliveryMethod.UnreliableSequenced, 0, 2);
            Datagram(2, NetDeliveryMethod.UnreliableSequenced, 0, 2);
            Datagram(3, NetDeliveryMethod.Unreliable, 1, 2);
            Pump(() => server.GetBufferStats().ActiveAssemblies == 2);
            var bytes = new ArraySegment<byte>(new byte[50]);
            server.Send(peer, bytes);
            server.Send(peer, bytes);
            Assert.AreEqual(4, server.GetBufferStats().OutstandingBuffers);
            server.Kick(peer);
            Assert.AreEqual(0, server.GetBufferStats().OutstandingBuffers);
            Assert.AreEqual(0, server.GetBufferStats().ActiveAssemblies);
            Assert.AreEqual(0, server.GetBufferStats().PendingReliableBytes);
        }

        [Test]
        public void ThrowingSubscriberAndReentrantShutdownKeepCurrentPayloadAlive()
        {
            bool survived = false;
            Action<int, ArraySegment<byte>> throwing = (_, __) => throw new InvalidOperationException();
            server.OnData += throwing;
            server.OnData += (_, __) => { server.OnData -= throwing; server.Shutdown(); };
            server.OnData += (_, data) => survived = data.Count == 3 && data.Array[data.Offset + 2] == 99;
            var bytes = new ArraySegment<byte>(new byte[] { 1, 2, 99 });
            client.Send(0, bytes, NetDeliveryMethod.Unreliable);
            client.Send(0, bytes, NetDeliveryMethod.Unreliable);
            var wait = Stopwatch.StartNew();
            while (server.GetBufferStats().QueuedPayloadBytes < 6 && wait.ElapsedMilliseconds < 500) server.Poll(0, 0);
            Assert.AreEqual(6, server.GetBufferStats().QueuedPayloadBytes);
            server.Poll();
            Assert.True(survived);
            Assert.AreEqual(1, server.CallbackFailures);
            Assert.AreEqual(0, server.GetBufferStats().OutstandingBuffers);
            Assert.AreEqual(0, server.GetBufferStats().ReservedBytes);
        }

        [Test]
        public void BudgetedOversizeConsumesOneEventAndReleasesTheLease()
        {
            client.Send(0, new ArraySegment<byte>(new byte[1800]));
            var wait = Stopwatch.StartNew();
            while (server.GetBufferStats().QueuedPayloadBytes == 0 && wait.ElapsedMilliseconds < 500) server.Poll(0, 0);
            Assert.AreEqual(1800, server.GetBufferStats().QueuedPayloadBytes);
            server.Poll(1, 128);
            Assert.AreEqual(1, server.GetBufferStats().OversizedDrops);
            Assert.AreEqual(0, server.GetBufferStats().OutstandingBuffers);
        }

        [Test]
        public void ElasticPoolRetainsItsHighWaterAcrossRepeatedBursts()
        {
            var bytes = new ArraySegment<byte>(new byte[32]);
            long growth = 0;
            for (int burst = 0; burst < 2; burst++)
            {
                for (int i = 0; i < 40; i++) client.Send(0, bytes, NetDeliveryMethod.Unreliable);
                var wait = Stopwatch.StartNew();
                while (server.GetBufferStats().OutstandingBuffers < 40 && wait.ElapsedMilliseconds < 500) server.Poll(0, 0);
                Assert.AreEqual(40, server.GetBufferStats().OutstandingBuffers);
                server.Poll();
                Assert.AreEqual(0, server.GetBufferStats().OutstandingBuffers);
                if (burst == 0) growth = server.GetBufferStats().FallbackRentals;
                Assert.Greater(growth, 0);
                Assert.AreEqual(growth, server.GetBufferStats().FallbackRentals);
            }
        }

        [Test]
        public void ReorderedAndDuplicateFragmentsDoNotAllocateDuringPoll()
        {
            int received = 0;
            server.OnData += (_, __) => received++;
            TestDelegate drain = () =>
            {
                long deadline = Stopwatch.GetTimestamp() + Stopwatch.Frequency;
                int target = received + 2;
                while (received < target)
                {
                    server.Poll();
                    if (Stopwatch.GetTimestamp() > deadline) throw new TimeoutException();
                }
            };
            for (uint i = 1; i <= 5; i += 2)
            {
                Datagram(i, NetDeliveryMethod.Unreliable, 1, 2);
                Datagram(i + 1, NetDeliveryMethod.Unreliable);
                Datagram(i + 1, NetDeliveryMethod.Unreliable);
                Datagram(i, NetDeliveryMethod.Unreliable, 0, 2);
                if (i == 5) Messages.NetcodeCodecAllocationTests.AssertZero(drain);
                else drain();
            }
            Assert.True(server.TryGetUnreliableStats(peer, out var stats));
            Assert.AreEqual(3, stats.Duplicates);
            Assert.AreEqual(3, stats.Reordered);
            Assert.AreEqual(0, server.GetBufferStats().OutstandingBuffers);
        }

        [Test]
        public void ReopeningInCallbackPreservesNewGenerationBudget()
        {
            ReconnectWithSingleBuffer();
            long reserved = server.GetBufferStats().ReservedBytes;
            bool restarted = false;
            server.OnData += (_, __) =>
            {
                server.Shutdown();
                server.StartServer(0);
                restarted = true;
            };
            client.Send(0, new ArraySegment<byte>(new byte[10]), NetDeliveryMethod.Unreliable);
            Pump(() => restarted);
            Assert.AreEqual(reserved, server.GetBufferStats().ReservedBytes);
            Assert.AreEqual(4, server.GetBufferStats().AvailableBuffers);
            Assert.AreEqual(0, server.GetBufferStats().OutstandingBuffers);
        }

        [Test]
        public void RepeatedShutdownAndReconnectLeaveNoBufferLoans()
        {
            for (int i = 0; i < 8; i++)
            {
                client.Send(0, new ArraySegment<byte>(new byte[1200]));
                client.Shutdown();
                client.Shutdown();
                server.Shutdown();
                Assert.AreEqual(0, client.GetBufferStats().ReservedBytes);
                Assert.AreEqual(0, server.GetBufferStats().ReservedBytes);
                Assert.AreEqual(0, client.GetBufferStats().OutstandingBuffers);
                peer = 0;
                server.StartServer(0);
                client.Connect("127.0.0.1", server.LocalPort);
                Pump(() => peer != 0 && client.ClientState == NetConnectionState.Connected);
            }
        }

        [TearDown] public void Cleanup() { client.Dispose(); server.Dispose(); peer = 0; }
        private void Pump(Func<bool> done)
        {
            var time = Stopwatch.StartNew();
            do { server.Poll(); client.Poll(); Thread.Sleep(1); } while (!done() && time.Elapsed.TotalSeconds < 4);
            Assert.That(done(), Is.True, "UDP loopback timeout");
            Assert.That(server.CallbackFailures + client.CallbackFailures, Is.Zero);
        }
        [Test]
        public void ReusedReceiveBufferDeliversOnlyTheCurrentPayload()
        {
            var bytes = new byte[4096];
            int received = 0;
            byte[] actual = null;
            server.OnData += (_, data) =>
            {
                actual = data.ToArray();
                received++;
            };

            foreach (int length in new[] { 4096, 1, 1100, 0, 17 })
            {
                for (int i = 0; i < length; i++) bytes[i] = (byte)(i + received);
                var payload = new ArraySegment<byte>(bytes, 0, length);
                int target = received + 1;
                client.Send(0, payload, NetDeliveryMethod.ReliableOrdered);
                Pump(() => received == target);
                CollectionAssert.AreEqual(payload.ToArray(), actual);
            }
        }

        [Test] public void ReliableFragmentsCopyCallerBufferAndRemainOrdered()
        {
            int count = 0; bool correct = true;
            server.OnData += (id, data) => { count++; correct &= data.Count == 65536 && data.Array[data.Offset] == count && data.Array[data.Offset + data.Count - 1] == count; };
            var buffer = new byte[65538];
            for (int i = 1; i <= 3; i++)
            {
                for (int j = 0; j < buffer.Length; j++) buffer[j] = (byte)i;
                client.Send(0, new ArraySegment<byte>(buffer, 1, 65536));
            }
            Array.Clear(buffer, 0, buffer.Length); Pump(() => count == 3); Assert.That(correct, Is.True);
        }
        [Test] public void BoundedPumpDefersDataAndRejectsReentry()
        {
            int count = 0;
            server.OnData += (id, data) => { count++; Assert.Throws<InvalidOperationException>(() => server.Poll(0, 0)); };
            for (int i = 0; i < 4; i++) client.Send(0, new ArraySegment<byte>(new byte[10]), NetDeliveryMethod.UnreliableSequenced);
            // Socket delivery can lag Send even on loopback. Stage all four events with
            // dispatch disabled before measuring the callback/byte budgets.
            var events=(System.Collections.ICollection)typeof(UdpNetTransport)
                .GetField("m_Events",System.Reflection.BindingFlags.Instance|System.Reflection.BindingFlags.NonPublic).GetValue(server);
            var wait=Stopwatch.StartNew();
            while(events.Count<4&&wait.Elapsed.TotalSeconds<4){server.Poll(0,0);Thread.Sleep(1);}
            Assert.That(events.Count,Is.EqualTo(4),"UDP loopback input did not reach the deferred queue.");
            server.Poll(0, 0); Assert.That(count, Is.Zero);
            server.Poll(2, 10); Assert.That(count, Is.EqualTo(1));
            server.Poll(2, 0); Assert.That(count, Is.EqualTo(1));
            server.Poll(1, 5); Assert.That(count, Is.EqualTo(1), "Oversized head is discarded, not delivered.");
            server.Poll(); Assert.That(count, Is.EqualTo(3));
            Assert.That(server.CallbackFailures, Is.Zero);
        }
        [Test] public void DisconnectAndReconnectUseNewServerIdentity()
        {
            int previous = peer, closed = 0;
            server.OnClientDisconnected += id => { if (id == previous) closed++; };
            client.Disconnect(); Pump(() => closed == 1);
            peer = 0; client.Connect("127.0.0.1", server.LocalPort);
            Pump(() => peer > 0 && client.ClientState == NetConnectionState.Connected);
            Assert.That(peer, Is.Not.EqualTo(previous));
        }
        private static byte[] ControlPacket(byte kind, ulong nonce, ulong token = 0)
        {
            var packet = new byte[40];
            Buffer.BlockCopy(BitConverter.GetBytes(0x554A5945u), 0, packet, 0, 4);
            packet[4] = 1; packet[5] = kind;
            Buffer.BlockCopy(BitConverter.GetBytes(nonce), 0, packet, 8, 8);
            Buffer.BlockCopy(BitConverter.GetBytes(token), 0, packet, 16, 8);
            return packet;
        }
        private static byte[] Exchange(UdpNetTransport target, UdpClient raw, byte[] packet, byte expectedKind)
        {
            var endpoint = new IPEndPoint(IPAddress.Loopback, target.LocalPort);
            raw.Send(packet, packet.Length, endpoint);
            var time = Stopwatch.StartNew();
            while (time.Elapsed.TotalSeconds < 1)
            {
                target.Poll();
                while (raw.Available > 0)
                {
                    IPEndPoint source = null;
                    var reply = raw.Receive(ref source);
                    if (reply[5] == expectedKind && BitConverter.ToUInt64(reply, 8) == BitConverter.ToUInt64(packet, 8))
                        return reply;
                }
                Thread.Sleep(1);
            }
            Assert.Fail("Expected handshake response did not arrive."); return null;
        }
        [Test] public void LostByeAllowsSameEndpointReconnectOnlyAfterFreshChallengeConfirmation()
        {
            using (var target = new UdpNetTransport(maxPeers: 1, retrySeconds: 0.02, timeoutSeconds: 1))
            using (var raw = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0)))
            {
                var events = new System.Collections.Generic.List<int>();
                target.OnClientConnected += id => events.Add(id);
                target.OnClientDisconnected += id => events.Add(-id);
                target.StartServer(0);
                var first = Exchange(target, raw, ControlPacket(1, 111), 2);
                ulong oldToken = BitConverter.ToUInt64(first, 16);
                Exchange(target, raw, ControlPacket(3, 111, oldToken), 4); target.Poll();
                Assert.That(events.Count, Is.EqualTo(1)); int oldId = events[0];
                // Simulate a lost Bye: the old server session remains connected.
                var replacement = Exchange(target, raw, ControlPacket(1, 222), 2);
                target.Poll(); Assert.That(events.Count, Is.EqualTo(1), "Hello cannot evict a live session.");
                ulong newToken = BitConverter.ToUInt64(replacement, 16);
                Exchange(target, raw, ControlPacket(3, 222, newToken), 4); target.Poll();
                Assert.That(events.Count, Is.EqualTo(3));
                Assert.That(events[1], Is.EqualTo(-oldId)); Assert.That(events[2], Is.GreaterThan(oldId));
                var endpoint = new IPEndPoint(IPAddress.Loopback, target.LocalPort);
                var staleBye = ControlPacket(8, 111, oldToken); raw.Send(staleBye, staleBye.Length, endpoint);
                target.Poll(); target.Poll(); Assert.That(events.Count, Is.EqualTo(3));
                // A replayed old Hello receives a new token; its captured old Confirm cannot replace the new session.
                var staleChallenge = Exchange(target, raw, ControlPacket(1, 111), 2);
                Assert.That(BitConverter.ToUInt64(staleChallenge, 16), Is.Not.EqualTo(oldToken));
                var staleConfirm = ControlPacket(3, 111, oldToken); raw.Send(staleConfirm, staleConfirm.Length, endpoint);
                target.Poll(); target.Poll(); Assert.That(events.Count, Is.EqualTo(3));
                Exchange(target, raw, ControlPacket(3, 222, newToken), 4);
                Assert.That(target.CallbackFailures, Is.Zero);
            }
        }
        [Test] public void SilentPeerTimesOutAndMalformedDatagramsAreRejected()
        {
            int closed = 0; server.OnClientDisconnected += id => closed++;
            using (var raw = new UdpClient(AddressFamily.InterNetwork))
            {
                raw.Send(new byte[40], 40, new IPEndPoint(IPAddress.Loopback, server.LocalPort));
            }
            // Loopback delivery can lag Send; receive (without dispatching callbacks) until the datagram lands.
            var arrival = Stopwatch.StartNew();
            while (server.RejectedDatagrams == 0 && arrival.Elapsed.TotalSeconds < 2) { server.Poll(0, 0); Thread.Sleep(1); }
            Assert.That(server.RejectedDatagrams, Is.GreaterThan(0));
            var time = Stopwatch.StartNew();
            while (closed == 0 && time.Elapsed.TotalSeconds < 3) { server.Poll(); Thread.Sleep(5); }
            Assert.That(closed, Is.EqualTo(1));
        }
        [Test] public void TrySendHandlesCloseBeforeDeferredDisconnectNotification()
        {
            int closed=0;server.OnClientDisconnected+=id=>closed++;
            client.Disconnect();
            // Receive the Bye without dispatching callbacks (Poll(0,0)) until the server has closed the peer;
            // the disconnect notification itself must stay deferred to the next dispatching Poll.
            var wait=Stopwatch.StartNew();
            while(server.TrySend(peer,default,NetDeliveryMethod.Unreliable)&&wait.Elapsed.TotalSeconds<2){server.Poll(0,0);Thread.Sleep(1);}
            Assert.That(closed,Is.Zero);
            Assert.That(server.TrySend(peer,default),Is.False);
            server.Poll();Assert.That(closed,Is.EqualTo(1));
            Assert.That(client.TrySend(0,default),Is.False);
        }
        [Test] public void SendLimitsAndUnknownDeliveryFailBeforeQueueing()
        {
            Assert.Throws<ArgumentOutOfRangeException>(() => client.Send(0, new ArraySegment<byte>(new byte[65537])));
            Assert.Throws<ArgumentOutOfRangeException>(() => client.Send(0, default, (NetDeliveryMethod)255));
            for (int i = 0; i < 64; i++) client.Send(0, default);
            Assert.Throws<InvalidOperationException>(() => client.Send(0, default));
        }
        [Test] public void SpoofedHellosNeitherExhaustSlotsNorAmplifyAndKickedClientCanReconnect()
        {
            using (var target = new UdpNetTransport(maxPeers: 2, retrySeconds: 0.02, timeoutSeconds: 1))
            {
                int joined = 0;
                target.OnClientConnected += id => joined = id;
                target.StartServer(0);
                var endpoint = new IPEndPoint(IPAddress.Loopback, target.LocalPort);

                // Flood 12 unconfirmed Hello datagrams (> maxPeers * 2) and verify zero retry amplification.
                var attackers = new UdpClient[12];
                try
                {
                    for (int i = 0; i < attackers.Length; i++)
                    {
                        attackers[i] = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0));
                        var hello = ControlPacket(1, (ulong)(1000 + i));
                        attackers[i].Send(hello, hello.Length, endpoint);
                    }
                    for (int tick = 0; tick < 6; tick++) { target.Poll(); Thread.Sleep(10); }

                    int totalReplies = 0;
                    for (int i = 0; i < attackers.Length; i++)
                    {
                        while (attackers[i].Available > 0)
                        {
                            IPEndPoint src = null;
                            attackers[i].Receive(ref src);
                            totalReplies++;
                        }
                    }
                    Assert.That(totalReplies, Is.EqualTo(attackers.Length), "Unconfirmed Hello must never trigger Challenge retries.");

                    // A legitimate client can still connect immediately despite the Hello flood, and reconnect after Kick.
                    using (var legit = new UdpNetTransport(retrySeconds: 0.02, timeoutSeconds: 1))
                    {
                        legit.Connect("127.0.0.1", target.LocalPort);
                        var sw = Stopwatch.StartNew();
                        while ((joined == 0 || legit.ClientState != NetConnectionState.Connected) && sw.Elapsed.TotalSeconds < 2)
                        {
                            target.Poll(); legit.Poll(); Thread.Sleep(1);
                        }
                        Assert.That(legit.ClientState, Is.EqualTo(NetConnectionState.Connected));

                        target.Kick(joined);
                        joined = 0;
                        sw.Restart();
                        while (legit.ClientState != NetConnectionState.Disconnected && sw.Elapsed.TotalSeconds < 2)
                        {
                            target.Poll(); legit.Poll(); Thread.Sleep(1);
                        }
                        Assert.That(legit.ClientState, Is.EqualTo(NetConnectionState.Disconnected));

                        legit.Connect("127.0.0.1", target.LocalPort);
                        sw.Restart();
                        while ((joined == 0 || legit.ClientState != NetConnectionState.Connected) && sw.Elapsed.TotalSeconds < 2)
                        {
                            target.Poll(); legit.Poll(); Thread.Sleep(1);
                        }
                        Assert.That(legit.ClientState, Is.EqualTo(NetConnectionState.Connected));
                    }
                }
                finally
                {
                    for (int i = 0; i < attackers.Length; i++) attackers[i]?.Dispose();
                }
            }
        }

        [Test] public void ConnectionStatsReportSmoothedRttJitterLossAndThroughput()
        {
            var payload = new byte[256];
            for (int i = 0; i < 6; i++)
            {
                client.Send(0, new ArraySegment<byte>(payload));
            }
            int received = 0;
            server.OnData += (id, seg) => received++;
            var sw = Stopwatch.StartNew();
            while (sw.ElapsedMilliseconds < 80 || received < 6)
            {
                server.Poll();
                client.Poll();
                Thread.Sleep(5);
                if (sw.Elapsed.TotalSeconds > 2) break;
            }
            Assert.That(received, Is.EqualTo(6));
            Assert.That(client.TryGetConnectionStats(0, out var clientStats), Is.True);
            Assert.That(server.TryGetConnectionStats(peer, out var serverStats), Is.True);

            Assert.That(clientStats.RttMs, Is.GreaterThanOrEqualTo(0f).And.LessThan(1000f));
            Assert.That(serverStats.RttMs, Is.GreaterThan(0f).And.LessThan(1000f));
            Assert.That(clientStats.JitterMs, Is.GreaterThanOrEqualTo(0f));
            Assert.That(serverStats.JitterMs, Is.GreaterThanOrEqualTo(0f));
            Assert.That(clientStats.PacketLossRate, Is.InRange(0f, 1f));
            Assert.That(serverStats.PacketLossRate, Is.InRange(0f, 1f));
            Assert.That(clientStats.BytesOutPerSec, Is.GreaterThan(0f));
            Assert.That(serverStats.BytesInPerSec, Is.GreaterThan(0f));
            Assert.That(clientStats.PacketsOutPerSec, Is.GreaterThan(0f));
            Assert.That(serverStats.PacketsInPerSec, Is.GreaterThan(0f));
        }

        [Test] public void DisconnectReasonsDistinguishConnectTimeoutRemoteClosedLocalRequestAndProtocolMismatch()
        {
            // 1. RemoteClosed when server kicks connected client; LocalRequest on server side
            NetDisconnectReason clientReason = NetDisconnectReason.None;
            NetDisconnectReason serverReason = NetDisconnectReason.None;
            client.OnClientDisconnectedWithReason += (_, r) => clientReason = r;
            server.OnClientDisconnectedWithReason += (_, r) => serverReason = r;

            server.Kick(peer);
            var sw = Stopwatch.StartNew();
            while ((clientReason == NetDisconnectReason.None || serverReason == NetDisconnectReason.None) && sw.Elapsed.TotalSeconds < 2)
            {
                server.Poll();
                client.Poll();
                Thread.Sleep(2);
            }
            Assert.That(serverReason, Is.EqualTo(NetDisconnectReason.LocalRequest));
            Assert.That(clientReason, Is.EqualTo(NetDisconnectReason.RemoteClosed));
            Assert.That(client.LastDisconnectReason, Is.EqualTo(NetDisconnectReason.RemoteClosed));

            // 2. ConnectTimeout when connecting to an unresponsive UDP endpoint
            using (var silentEndpoint = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0)))
            using (var timeoutClient = new UdpNetTransport(retrySeconds: 0.02, timeoutSeconds: 0.12))
            {
                int silentPort = ((IPEndPoint)silentEndpoint.Client.LocalEndPoint).Port;
                NetDisconnectReason timeoutReason = NetDisconnectReason.None;
                int legacyDisconnectCount = 0;
                timeoutClient.OnClientDisconnectedWithReason += (_, r) => timeoutReason = r;
                timeoutClient.OnClientDisconnected += _ => legacyDisconnectCount++;

                timeoutClient.Connect("127.0.0.1", silentPort);
                Assert.That(timeoutClient.ClientState, Is.EqualTo(NetConnectionState.Connecting));

                sw.Restart();
                while (timeoutReason == NetDisconnectReason.None && sw.Elapsed.TotalSeconds < 2)
                {
                    timeoutClient.Poll();
                    Thread.Sleep(5);
                }
                Assert.That(timeoutReason, Is.EqualTo(NetDisconnectReason.ConnectTimeout));
                Assert.That(timeoutClient.LastDisconnectReason, Is.EqualTo(NetDisconnectReason.ConnectTimeout));
                Assert.That(timeoutClient.ClientState, Is.EqualTo(NetConnectionState.Disconnected));
                Assert.That(legacyDisconnectCount, Is.EqualTo(1));
            }

            // 3. ProtocolMismatch when remote replies with incompatible protocol version byte
            using (var versionMismatchEndpoint = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0)))
            using (var mismatchClient = new UdpNetTransport(retrySeconds: 0.02, timeoutSeconds: 1.0))
            {
                int port = ((IPEndPoint)versionMismatchEndpoint.Client.LocalEndPoint).Port;
                NetDisconnectReason mismatchReason = NetDisconnectReason.None;
                mismatchClient.OnClientDisconnectedWithReason += (_, r) => mismatchReason = r;

                mismatchClient.Connect("127.0.0.1", port);
                sw.Restart();
                while (versionMismatchEndpoint.Available == 0 && sw.Elapsed.TotalSeconds < 1)
                {
                    mismatchClient.Poll();
                    Thread.Sleep(2);
                }
                IPEndPoint clientEp = null;
                byte[] hello = versionMismatchEndpoint.Receive(ref clientEp);
                var badReply = new byte[40];
                Buffer.BlockCopy(BitConverter.GetBytes(0x554A5945u), 0, badReply, 0, 4);
                badReply[4] = 99; // unsupported protocol version
                badReply[5] = 2;

                // A spoofed mismatch that does not echo the client's session nonce must be ignored.
                ulong wrongNonce = BitConverter.ToUInt64(hello, 8) ^ 0x5A5A5A5A5A5A5A5AUL;
                Buffer.BlockCopy(BitConverter.GetBytes(wrongNonce), 0, badReply, 8, 8);
                versionMismatchEndpoint.Send(badReply, badReply.Length, clientEp);
                for (int i = 0; i < 20; i++) { mismatchClient.Poll(); Thread.Sleep(2); }
                Assert.That(mismatchReason, Is.EqualTo(NetDisconnectReason.None), "Mismatch without the session nonce must not abort the handshake.");
                Assert.That(mismatchClient.ClientState, Is.EqualTo(NetConnectionState.Connecting));

                Buffer.BlockCopy(hello, 8, badReply, 8, 8);
                versionMismatchEndpoint.Send(badReply, badReply.Length, clientEp);

                sw.Restart();
                while (mismatchReason == NetDisconnectReason.None && sw.Elapsed.TotalSeconds < 1)
                {
                    mismatchClient.Poll();
                    Thread.Sleep(2);
                }
                Assert.That(mismatchReason, Is.EqualTo(NetDisconnectReason.ProtocolMismatch));
                Assert.That(mismatchClient.LastDisconnectReason, Is.EqualTo(NetDisconnectReason.ProtocolMismatch));
            }
        }
    }
}
