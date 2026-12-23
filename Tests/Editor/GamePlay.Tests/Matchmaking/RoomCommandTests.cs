//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Net;
using EjoyFramework.GamePlay.Matchmaking;
using NUnit.Framework;

namespace EjoyFramework.GamePlay.Tests.Matchmaking
{
    public sealed class RoomCommandTests
    {
        [Test]
        public void SeatChangeAndTransferPublishOnlyCompletedChanges()
        {
            var room = new Room("r", "test", 10, "host");
            room.Join("guest");
            room.SetReady("guest", true);
            int changed = 0;
            room.OnChanged += current => { changed++; Assert.AreEqual(2, current.PlayerCount); };
            Assert.IsFalse(room.MovePlayer("guest", 0));
            Assert.IsFalse(room.MovePlayer("guest", -1));
            Assert.IsTrue(room.MovePlayer("guest", 9));
            Assert.IsTrue(room.Slots[1].IsEmpty);
            Assert.IsFalse(room.Slots[9].IsReady);
            Assert.IsFalse(room.TransferHost("absent"));
            Assert.IsTrue(room.TransferHost("guest"));
            Assert.IsFalse(room.TransferHost("guest"));
            Assert.AreEqual("guest", room.HostId);
            Assert.AreEqual(2, changed);
            room.SetState(RoomState.Starting);
            Assert.IsFalse(room.MovePlayer("guest", 1));
        }

        [Test]
        public void AcknowledgementConsumesLateCommandsAcrossRounds()
        {
            var stream = new RoomCommandStream();
            Assert.AreEqual(RoomCommandResult.Outdated, stream.Receive(0, 1, 0, 1, 0));
            Assert.AreEqual(RoomCommandResult.Accepted, stream.Receive(1, 1, 0, 1, 0));
            Assert.AreEqual(RoomCommandResult.WrongPhase, stream.Receive(2, 1, 0, 2, 0));
            Assert.AreEqual(RoomCommandResult.Duplicate, stream.Receive(2, 2, 0, 2, 0));
            Assert.AreEqual(RoomCommandResult.Outdated, stream.Receive(1, 2, 0, 2, 0));
            Assert.AreEqual(RoomCommandResult.WrongPhase, stream.Receive(3, 2, 0, 2, 1));
            Assert.AreEqual(3, stream.AcknowledgedSequence);
        }

        [Test]
        public void LegacyJoinCodePreservesAddressPortAndCheckDigit()
        {
            var endpoint = new IPEndPoint(IPAddress.Parse("192.168.1.2"), 17913);
            Assert.AreEqual("60N00-G4HFSB", LanJoinCode.Encode(endpoint));
            Assert.IsTrue(LanJoinCode.TryDecode("60n00g4hfsb", out var decoded));
            Assert.AreEqual(endpoint, decoded);
            Assert.IsFalse(LanJoinCode.TryDecode("60N00-G4HFSA", out _));
            Assert.IsFalse(LanJoinCode.TryDecode("00000-000000", out _));
            Assert.IsFalse(LanJoinCode.TryDecode("ZZZZZ-ZZZZZ0", out _));
        }
    }
}
