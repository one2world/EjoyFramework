//------------------------------------------------------------
// EjoyGame Framework — GamePlay.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.GamePlay.Combat;
using UnityEngine;

namespace EjoyFramework.GamePlay.Unity.Combat
{
    /// <summary>
    /// 零 GC 运动学移动几何体历史碰撞批量采集器（对齐 COM01 / COM05）。
    /// 将场景内的移动平台、升降机、滑动门按 Tick 采集为 <see cref="HistoricalCollider"/>，
    /// 与动态角色受击盒一并写入 <see cref="HistoricalHitWorld"/>，参与权威回滚射线/球扫遮挡判定。
    /// </summary>
    public sealed class KinematicMoverHistoricalCapture
    {
        private readonly List<KinematicMoverComponent> m_Movers = new List<KinematicMoverComponent>();
        private readonly Dictionary<Collider, KinematicMoverComponent> m_MoverByCollider = new Dictionary<Collider, KinematicMoverComponent>();
        private readonly HistoricalCollider[] m_ScratchFrame;

        public int MoverCount => m_Movers.Count;

        public KinematicMoverHistoricalCapture(int maxFrameColliders = 256)
        {
            if (maxFrameColliders < 1 || maxFrameColliders > 4096)
                throw new ArgumentOutOfRangeException(nameof(maxFrameColliders));
            m_ScratchFrame = new HistoricalCollider[maxFrameColliders];
        }

        public bool RegisterMover(KinematicMoverComponent mover)
        {
            if (mover == null) throw new ArgumentNullException(nameof(mover));
            if (mover.OwnerId == 0 || mover.Generation == 0 || mover.CategoryMask == 0)
                throw new ArgumentException("KinematicMoverComponent requires non-zero OwnerId, Generation, and CategoryMask.", nameof(mover));
            if (m_Movers.Contains(mover)) return false;

            m_Movers.Add(mover);
            var colliders = mover.Colliders;
            if (colliders != null)
            {
                for (int i = 0; i < colliders.Length; i++)
                {
                    var col = colliders[i];
                    if (col != null && !col.isTrigger)
                    {
                        m_MoverByCollider[col] = mover;
                    }
                }
            }
            return true;
        }

        public bool UnregisterMover(KinematicMoverComponent mover)
        {
            if (mover == null || !m_Movers.Remove(mover)) return false;
            var colliders = mover.Colliders;
            if (colliders != null)
            {
                for (int i = 0; i < colliders.Length; i++)
                {
                    var col = colliders[i];
                    if (col != null && m_MoverByCollider.TryGetValue(col, out var mapped) && mapped == mover)
                    {
                        m_MoverByCollider.Remove(col);
                    }
                }
            }
            return true;
        }

        public void Clear()
        {
            m_Movers.Clear();
            m_MoverByCollider.Clear();
        }

        public bool TryGetMoverByCollider(Collider collider, out KinematicMoverComponent mover)
        {
            if (collider != null && m_MoverByCollider.TryGetValue(collider, out mover) && mover != null)
            {
                return true;
            }
            mover = null;
            return false;
        }

        /// <summary>
        /// 将所有已注册且激活的运动学平台图元追加写入 <paramref name="destination"/>，返回写入数量。
        /// 仅采集非 Trigger 的 Sphere / Capsule / Box 图元碰撞体。
        /// </summary>
        public int CaptureInto(Span<HistoricalCollider> destination)
        {
            int written = 0;
            for (int m = 0; m < m_Movers.Count; m++)
            {
                var mover = m_Movers[m];
                if (mover == null || !mover.isActiveAndEnabled) continue;

                var colliders = mover.Colliders;
                if (colliders == null) continue;

                ushort shapeIndex = 0;
                for (int c = 0; c < colliders.Length; c++)
                {
                    var col = colliders[c];
                    if (col == null || !col.enabled || !col.gameObject.activeInHierarchy || col.isTrigger)
                        continue;
                    if (!(col is BoxCollider) && !(col is SphereCollider) && !(col is CapsuleCollider))
                        continue;

                    if (written >= destination.Length)
                        throw new InvalidOperationException("Historical collider capture buffer capacity exceeded.");

                    destination[written++] = UnityHistoricalColliderCapture.Capture(
                        col,
                        mover.OwnerId,
                        mover.Generation,
                        shapeIndex++,
                        mover.CategoryMask,
                        mover.Tag);
                }
            }
            return written;
        }

        /// <summary>
        /// 将动态角色历史碰撞体 <paramref name="dynamicColliders"/> 与全部已注册运动学平台碰撞体合并，
        /// 零堆分配一次性提交到 <paramref name="world"/> 的指定 <paramref name="tick"/>。
        /// </summary>
        public int CaptureWorldTick(
            HistoricalHitWorld world,
            uint tick,
            ReadOnlySpan<HistoricalCollider> dynamicColliders = default)
        {
            if (world == null) throw new ArgumentNullException(nameof(world));
            if (dynamicColliders.Length > m_ScratchFrame.Length)
                throw new InvalidOperationException("Dynamic colliders exceed scratch capacity.");

            dynamicColliders.CopyTo(m_ScratchFrame);
            int moverWritten = CaptureInto(m_ScratchFrame.AsSpan(dynamicColliders.Length));
            int total = dynamicColliders.Length + moverWritten;
            world.Capture(tick, m_ScratchFrame.AsSpan(0, total));
            return total;
        }
    }
}
