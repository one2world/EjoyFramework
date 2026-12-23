//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

namespace EjoyFramework.GamePlay.Matchmaking
{
    public enum RoomCommandResult { Accepted, Duplicate, Outdated, WrongPhase }

    /// <summary>
    /// 按玩家连接保存。发送方在整个连接中使用严格递增的正序号，至多一个未确认命令。
    /// 轮次或阶段失配的命令仍确认，防止重传到下一轮。阶段编号由游戏定义。
    /// </summary>
    public sealed class RoomCommandStream
    {
        public long AcknowledgedSequence { get; private set; }

        public RoomCommandResult Receive(long sequence, int round, int phase, int currentRound, int currentPhase)
        {
            if (sequence <= 0 || sequence < AcknowledgedSequence) return RoomCommandResult.Outdated;
            if (sequence == AcknowledgedSequence) return RoomCommandResult.Duplicate;
            AcknowledgedSequence = sequence;
            return round == currentRound && phase == currentPhase
                ? RoomCommandResult.Accepted : RoomCommandResult.WrongPhase;
        }
    }
}
