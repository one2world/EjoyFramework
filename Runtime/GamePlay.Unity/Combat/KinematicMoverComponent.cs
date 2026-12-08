//------------------------------------------------------------
// EjoyGame Framework — GamePlay.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using UnityEngine;

namespace EjoyFramework.GamePlay.Unity.Combat
{
    /// <summary>
    /// 运动学移动几何体组件（移动平台 Mover、升降机、旋转桥、滑动门 — 对齐 COM01 / COM05）。
    /// 记录上一权威 Tick 与当前 Tick 的刚体位姿，用于：
    /// 1) 由 <see cref="KinematicMoverHistoricalCapture"/> 采集进 <see cref="EjoyFramework.GamePlay.Combat.HistoricalHitWorld"/>；
    /// 2) 为站在平台上的角色提供精确平移 + 旋转切向位移继承。
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/GamePlay/Combat/Kinematic Mover")]
    public sealed class KinematicMoverComponent : MonoBehaviour
    {
        [SerializeField] private ulong m_OwnerId = 100000UL;
        [SerializeField] private uint m_Generation = 1u;
        [SerializeField] private uint m_CategoryMask = 1u;
        [SerializeField] private int m_Tag = 0;
        [SerializeField] private Collider[] m_Colliders;

        private Vector3 m_PreviousPosition;
        private Quaternion m_PreviousRotation = Quaternion.identity;
        private Vector3 m_CurrentPosition;
        private Quaternion m_CurrentRotation = Quaternion.identity;
        private bool m_PoseInitialized;

        public ulong OwnerId
        {
            get => m_OwnerId;
            set => m_OwnerId = value;
        }

        public uint Generation
        {
            get => m_Generation;
            set => m_Generation = value;
        }

        public uint CategoryMask
        {
            get => m_CategoryMask;
            set => m_CategoryMask = value;
        }

        public int Tag
        {
            get => m_Tag;
            set => m_Tag = value;
        }

        public Collider[] Colliders
        {
            get
            {
                if (m_Colliders == null || m_Colliders.Length == 0)
                {
                    CacheColliders();
                }
                return m_Colliders;
            }
            set => m_Colliders = value;
        }

        public Vector3 PreviousPosition => m_PreviousPosition;
        public Quaternion PreviousRotation => m_PreviousRotation;
        public Vector3 CurrentPosition => m_CurrentPosition;
        public Quaternion CurrentRotation => m_CurrentRotation;
        public Vector3 LastFrameTranslation => m_CurrentPosition - m_PreviousPosition;

        private void Awake()
        {
            if (m_Colliders == null || m_Colliders.Length == 0)
            {
                CacheColliders();
            }
            ResetPoseHistory();
        }

        public void CacheColliders()
        {
            m_Colliders = GetComponentsInChildren<Collider>(includeInactive: true);
        }

        public void ResetPoseHistory()
        {
            Transform t = transform;
            m_PreviousPosition = t.position;
            m_PreviousRotation = t.rotation;
            m_CurrentPosition = m_PreviousPosition;
            m_CurrentRotation = m_PreviousRotation;
            m_PoseInitialized = true;
        }

        /// <summary>
        /// 在推进本 Tick 运动学平台位移前调用，锁存上一 Tick 位姿。
        /// </summary>
        public void BeginTickMove()
        {
            if (!m_PoseInitialized)
            {
                ResetPoseHistory();
                return;
            }
            m_PreviousPosition = m_CurrentPosition;
            m_PreviousRotation = m_CurrentRotation;
        }

        /// <summary>
        /// 推进平台到指定世界位姿并刷新物理变换，供同帧角色移动与历史碰撞采集使用。
        /// </summary>
        public void ApplyKinematicPose(Vector3 worldPosition, Quaternion worldRotation, bool syncTransforms = true)
        {
            if (!m_PoseInitialized)
            {
                ResetPoseHistory();
            }
            else
            {
                m_PreviousPosition = m_CurrentPosition;
                m_PreviousRotation = m_CurrentRotation;
            }

            Quaternion normalizedRot = Quaternion.Normalize(worldRotation);
            Transform t = transform;
            t.SetPositionAndRotation(worldPosition, normalizedRot);
            m_CurrentPosition = worldPosition;
            m_CurrentRotation = normalizedRot;
            if (syncTransforms)
            {
                Physics.SyncTransforms();
            }
        }

        /// <summary>
        /// 若外部系统（如动画或自定义脚本）直接移动了 Transform，在 Tick 末尾调用以提交当前位姿。
        /// </summary>
        public void CommitTransformPose()
        {
            if (!m_PoseInitialized)
            {
                ResetPoseHistory();
                return;
            }
            Transform t = transform;
            m_CurrentPosition = t.position;
            m_CurrentRotation = t.rotation;
        }

        /// <summary>
        /// 计算上一 Tick 位于 <paramref name="worldPoint"/> 的接触点随本平台运动产生的完整刚体世界位移（含旋转切向分量）。
        /// </summary>
        public Vector3 ComputePointDisplacement(Vector3 worldPoint)
        {
            if (!m_PoseInitialized) return Vector3.zero;
            Vector3 localOffset = Quaternion.Inverse(m_PreviousRotation) * (worldPoint - m_PreviousPosition);
            Vector3 movedPoint = m_CurrentPosition + (m_CurrentRotation * localOffset);
            return movedPoint - worldPoint;
        }

        /// <summary>
        /// 计算本 Tick 平台绕世界 Y 轴的偏航角增量（度），供站立角色相机偏航同步使用。
        /// </summary>
        public float ComputeYawDeltaDegrees()
        {
            if (!m_PoseInitialized) return 0f;
            Quaternion deltaRot = m_CurrentRotation * Quaternion.Inverse(m_PreviousRotation);
            Vector3 forward = deltaRot * Vector3.forward;
            forward.y = 0f;
            if (forward.sqrMagnitude < 1e-6f) return 0f;
            return Mathf.Atan2(forward.x, forward.z) * Mathf.Rad2Deg;
        }
    }
}
