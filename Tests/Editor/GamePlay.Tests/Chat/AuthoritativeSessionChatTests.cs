//------------------------------------------------------------
// EjoyGame Framework — GamePlay Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.GamePlay.Chat;
using NUnit.Framework;

namespace EjoyFramework.GamePlay.Tests.Chat
{
    [TestFixture]
    public sealed class AuthoritativeSessionChatTests
    {
        [Test]
        public void ProfileUpdates_ShareMemberRateBudget()
        {
            var router = new AuthoritativeChatRouter((id, segment) => { }, maxBurstMessages: 1, refillMessagesPerSecond: 1);
            router.RegisterOrUpdateMember(1, 101, "Original", 1, 0, 0);
            double now = 0;
            var client = new SessionChatClient(packet => router.HandleClientPacket(1, packet.AsSpan(), now));
            client.RegisterProfile("First");
            client.RegisterProfile("Second");
            Assert.IsTrue(router.TryGetRosterEntry(101, out var entry));
            Assert.AreEqual("First", entry.PlayerName);
            now++;
            client.RegisterProfile("Second");
            Assert.IsTrue(router.TryGetRosterEntry(101, out entry));
            Assert.AreEqual("Second", entry.PlayerName);
        }

        [Test]
        public void MultiChannelRouting_DeduplicatesNames_SyncsRoster_SupportsWhisperReply_AndRateLimits()
        {
            var clients = new Dictionary<int, SessionChatClient>();
            AuthoritativeChatRouter router = null;
            double now = 10.0;

            router = new AuthoritativeChatRouter(
                (connId, seg) =>
                {
                    if (clients.TryGetValue(connId, out var c))
                    {
                        c.HandleServerPacket(seg.AsSpan());
                    }
                },
                maxBurstMessages: 2.0,
                refillMessagesPerSecond: 1.0);

            SessionChatClient MakeClient(int connId, int playerId, int teamId, string requestedName)
            {
                SessionChatClient client = null;
                client = new SessionChatClient(seg => router.HandleClientPacket(connId, seg.AsSpan(), now))
                {
                    LocalPlayerId = playerId
                };
                clients[connId] = client;
                router.RegisterOrUpdateMember(connId, playerId, requestedName, teamId, pingMs: 24, nowSeconds: now);
                return client;
            }

            var c1 = MakeClient(1, 101, teamId: 1, "Ghost");
            var c2 = MakeClient(2, 102, teamId: 1, "ghost"); // duplicate case-insensitive -> Ghost (2)
            var c3 = MakeClient(3, 103, teamId: 2, "Viper");
            router.FlushRosterIfDirty();

            // 1) Roster deduplication & sync
            Assert.AreEqual(3, c1.Roster.Count);
            Assert.IsTrue(c1.TryGetMember(101, out var r1) && r1.PlayerName == "Ghost");
            Assert.IsTrue(c1.TryGetMember(102, out var r2) && r2.PlayerName == "ghost (2)");
            Assert.IsTrue(c1.TryGetMember(103, out var r3) && r3.PlayerName == "Viper");

            var c1Msgs = new List<SessionChatMessage>();
            var c2Msgs = new List<SessionChatMessage>();
            var c3Msgs = new List<SessionChatMessage>();
            SessionChatRejectReason lastReject = SessionChatRejectReason.None;
            c1.OnMessageReceived += m => c1Msgs.Add(m);
            c2.OnMessageReceived += m => c2Msgs.Add(m);
            c3.OnMessageReceived += m => c3Msgs.Add(m);
            c3.OnChatRejected += r => lastReject = r;

            // 2) Team chat filters strictly to Team 1 (c1 & c2 receive, c3 does not)
            Assert.IsTrue(c1.SendTeam("Push objective A"));
            Assert.AreEqual(1, c1Msgs.Count);
            Assert.AreEqual(1, c2Msgs.Count);
            Assert.AreEqual(0, c3Msgs.Count);

            // 3) Whisper from c1 -> Viper (c3), followed by Reply from c3 -> c1
            Assert.IsTrue(c1.SendWhisper("Viper", "Nice shot"));
            Assert.AreEqual(1, c3Msgs.Count);
            Assert.AreEqual(SessionChatChannel.Whisper, c3Msgs[0].Channel);
            Assert.AreEqual(101, c3.LastWhisperSenderPlayerId);

            Assert.IsTrue(c3.SendReply("Thanks!"));
            Assert.AreEqual(3, c1Msgs.Count); // Team + Whisper echo + Reply
            Assert.AreEqual("Thanks!", c1Msgs[2].Content);
            Assert.AreEqual(0, c2Msgs.Count - 1, "Bystander c2 must never receive private whispers.");

            // 4) Rate limiting kicks in after burst of 2 messages without time advance
            Assert.IsTrue(c3.SendAll("Msg 2")); // consumes 2nd burst token
            Assert.IsTrue(c3.SendAll("Spam 3")); // exceeds burst -> rejected
            Assert.AreEqual(SessionChatRejectReason.RateLimited, lastReject);

            // 5) System broadcast reaches all
            router.BroadcastSystemMessage("Match point!");
            Assert.AreEqual("Match point!", c2Msgs[c2Msgs.Count - 1].Content);
            Assert.AreEqual(SessionChatChannel.System, c2Msgs[c2Msgs.Count - 1].Channel);
        }
    }
}
