//------------------------------------------------------------
// EjoyGame Framework — GamePlay.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using UnityEngine;

namespace EjoyFramework.GamePlay.Unity.Animation
{
    [Serializable]
    public struct TurnBankingSettings
    {
        [Tooltip("触发转向侧倾的最低水平速度阈值（米/秒）；原地转身不产生侧倾。")]
        public float MinSpeedThreshold;

        [Tooltip("达到满额侧倾灵敏度的参考奔跑速度（米/秒）。")]
        public float ReferenceRunSpeed;

        [Tooltip("角速度到归一化侧倾量的转换系数（每度/秒）。")]
        public float TurnSensitivity;

        [Tooltip("单帧最大有效转向角速度钳制（度/秒），抑制瞬时角度跳变毛刺。")]
        public float MaxAngularVelocityDegPerSec;

        [Tooltip("最大归一化侧倾幅值上限。")]
        public float MaxBankMagnitude;

        [Tooltip("转向角速度输入一阶指数阻尼速率（1/秒）。")]
        public float AngularVelocityDamping;

        [Tooltip("进入弯道侧倾时的响应阻尼速率（1/秒）。")]
        public float BankResponseDamping;

        [Tooltip("回正到直立姿态时的恢复阻尼速率（1/秒）。")]
        public float BankReturnDamping;

        [Tooltip("单位归一化侧倾对应的根节点局部位置偏移（米）。")]
        public Vector3 PositionOffsetPerUnit;

        [Tooltip("单位归一化侧倾对应的欧拉旋转角（度；默认 +Z Roll 使右转 BankAmount<0 时身体向右内侧倾斜）。")]
        public Vector3 RotationDegreesPerUnit;

        [Tooltip("分配到脊柱骨骼链的侧倾比例 [-1, 1]（根节点承担 1 - SpineMultiplier）。")]
        [Range(-1f, 1f)]
        public float SpineMultiplier;

        [Tooltip("头部/颈部反向水平保持系数 [-1, 1]（负值在侧倾时微调头部保持视线平稳）。")]
        [Range(-1f, 1f)]
        public float HeadCounterMultiplier;

        public static TurnBankingSettings Default => new TurnBankingSettings
        {
            MinSpeedThreshold = 0.25f,
            ReferenceRunSpeed = 5.0f,
            TurnSensitivity = 0.005f,
            MaxAngularVelocityDegPerSec = 360f,
            MaxBankMagnitude = 1.0f,
            AngularVelocityDamping = 14f,
            BankResponseDamping = 10f,
            BankReturnDamping = 8f,
            PositionOffsetPerUnit = new Vector3(-0.05f, -0.015f, 0f),
            RotationDegreesPerUnit = new Vector3(0f, 0f, 16f),
            SpineMultiplier = 0.35f,
            HeadCounterMultiplier = -0.45f,
        };
    }

    /// <summary>
    /// 纯值类型零 GC 跑动转向侧倾状态机与阻尼滤波器（帧率无关指数平滑，可独立嵌入 ECS/预测表现层使用）。
    /// </summary>
    [Serializable]
    public struct TurnBankingState
    {
        private float m_SmoothedYawRateDegPerSec;
        private float m_BankAmount;
        private Vector3 m_PreviousPlanarDir;
        private float m_PreviousCharacterYawDeg;
        private bool m_HasHistory;
        private bool m_HasValidPlanarDir;

        /// <summary>归一化侧倾值（右转 &lt; 0，左转 &gt; 0，直行 = 0；受限于 <c>[-MaxBankMagnitude, +MaxBankMagnitude]</c>）。</summary>
        public float BankAmount => m_BankAmount;

        /// <summary>滤波后的平滑转向角速度（度/秒，右转为正，左转为负）。</summary>
        public float SmoothedYawRateDegPerSec => m_SmoothedYawRateDegPerSec;

        public void Reset()
        {
            m_SmoothedYawRateDegPerSec = 0f;
            m_BankAmount = 0f;
            m_PreviousPlanarDir = Vector3.forward;
            m_PreviousCharacterYawDeg = 0f;
            m_HasHistory = false;
            m_HasValidPlanarDir = false;
        }

        /// <summary>
        /// 按世界水平速度向量与角色朝向偏航角推进一帧侧倾滤波。
        /// </summary>
        public float Step(
            in TurnBankingSettings settings,
            Vector3 worldVelocity,
            float characterYawDeg,
            bool isGrounded,
            float deltaTime)
        {
            if (deltaTime <= 1e-6f) return m_BankAmount;

            Vector3 planarVel = new Vector3(worldVelocity.x, 0f, worldVelocity.z);
            float planarSpeed = planarVel.magnitude;
            bool movingAboveThreshold = planarSpeed > Mathf.Max(0.01f, settings.MinSpeedThreshold);

            float rawYawRate = 0f;
            float directionFactor = 1f;

            if (movingAboveThreshold)
            {
                Vector3 planarDir = planarVel / planarSpeed;
                float moveYawDeg = Mathf.Atan2(planarDir.x, planarDir.z) * Mathf.Rad2Deg;

                // Forward = +1, pure 90-deg strafe = 0, backward = -1 (aligned with FPSSample Banking)
                directionFactor = (90f - Mathf.Abs(Mathf.DeltaAngle(characterYawDeg, moveYawDeg))) / 90f;

                if (m_HasHistory && m_HasValidPlanarDir)
                {
                    float deltaAngle = Vector3.SignedAngle(m_PreviousPlanarDir, planarDir, Vector3.up);
                    rawYawRate = deltaAngle / deltaTime;
                }

                m_PreviousPlanarDir = planarDir;
                m_HasValidPlanarDir = true;
            }
            else
            {
                m_HasValidPlanarDir = false;
            }

            m_PreviousCharacterYawDeg = characterYawDeg;
            m_HasHistory = true;

            return StepWithAngularVelocity(
                in settings,
                planarSpeed,
                rawYawRate,
                directionFactor,
                isGrounded,
                deltaTime);
        }

        /// <summary>
        /// 直接按平面速率与已知转向角速度（度/秒，右转为正）推进一帧侧倾滤波。
        /// </summary>
        public float StepWithAngularVelocity(
            in TurnBankingSettings settings,
            float planarSpeed,
            float yawRateDegPerSec,
            float moveDirectionFactor,
            bool isGrounded,
            float deltaTime)
        {
            if (deltaTime <= 1e-6f) return m_BankAmount;

            float maxYawRate = Mathf.Max(1f, settings.MaxAngularVelocityDegPerSec);
            float clampedYawRate = isGrounded
                ? Mathf.Clamp(yawRateDegPerSec, -maxYawRate, maxYawRate)
                : 0f;

            float yawAlpha = 1f - Mathf.Exp(-Mathf.Max(0.01f, settings.AngularVelocityDamping) * deltaTime);
            m_SmoothedYawRateDegPerSec = Mathf.Lerp(m_SmoothedYawRateDegPerSec, clampedYawRate, yawAlpha);

            float minSpd = Mathf.Max(0f, settings.MinSpeedThreshold);
            float refSpd = Mathf.Max(minSpd + 0.05f, settings.ReferenceRunSpeed);
            float speed01 = isGrounded ? Mathf.Clamp01((planarSpeed - minSpd) / (refSpd - minSpd)) : 0f;

            float maxMag = Mathf.Max(0f, settings.MaxBankMagnitude);
            float dirFactor = Mathf.Clamp(moveDirectionFactor, -1f, 1f);

            // Right turn (yawRate > 0) produces negative BankAmount so +Z RotationDegreesPerUnit leans right (+X).
            float targetBank = 0f;
            if (isGrounded && speed01 > 0f)
            {
                targetBank = Mathf.Clamp(
                    -m_SmoothedYawRateDegPerSec * settings.TurnSensitivity * speed01 * dirFactor,
                    -maxMag,
                    maxMag);
            }

            float dampRate = Mathf.Abs(targetBank) > Mathf.Abs(m_BankAmount)
                ? Mathf.Max(0.01f, settings.BankResponseDamping)
                : Mathf.Max(0.01f, settings.BankReturnDamping);
            float bankAlpha = 1f - Mathf.Exp(-dampRate * deltaTime);
            m_BankAmount = Mathf.Lerp(m_BankAmount, targetBank, bankAlpha);

            if (Mathf.Abs(m_BankAmount) < 1e-5f && Mathf.Abs(targetBank) < 1e-5f)
            {
                m_BankAmount = 0f;
            }

            return m_BankAmount;
        }
    }

    /// <summary>
    /// 基于平面速度与角速度阻尼的第三人称跑动转向侧倾滤波器组件：
    /// <list type="bullet">
    /// <item>融合水平移速归一化权重、前进/横移/后退方向因子与一阶角速度指数阻尼，消除原地转身与高帧率抖动；</item>
    /// <item>支持将侧倾量分配到角色根/骨盆节点、脊柱骨骼链以及头部反向视线平衡节点；</item>
    /// <item>默认在 <see cref="LateUpdate"/>（执行序 220，早于双足接地 IK 250 与次级骨骼变形 300）执行，确保侧倾后双脚仍稳定贴地。</item>
    /// </list>
    /// </summary>
    [DefaultExecutionOrder(220)]
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/GamePlay/Animation/Turn Banking Filter")]
    public sealed class TurnBankingFilter : MonoBehaviour
    {
        [SerializeField] private TurnBankingSettings m_Settings = TurnBankingSettings.Default;
        [SerializeField] private Transform m_BankRootBone = null;
        [SerializeField] private Transform[] m_SpineBones = null;
        [SerializeField] private Transform[] m_HeadBones = null;

        [Header("Auto Sampling")]
        [SerializeField] private bool m_AutoSampleInLateUpdate = false;
        [Tooltip("强制每次先复位捕获的绑定姿态再叠加侧倾。通常无需开启：未被动画重写的骨骼会自动撤销上一帧偏移，不会累积漂移。")]
        [SerializeField] private bool m_RestoreBindPoseBeforeApply = false;

        private TurnBankingState m_State;
        private Vector3 m_LastSampledWorldPos;
        private bool m_HasSampledWorldPos;
        private bool m_IsGrounded = true;

        private Vector3 m_RootBindLocalPos;
        private Quaternion m_RootBindLocalRot = Quaternion.identity;
        private Quaternion[] m_SpineBindLocalRots;
        private Quaternion[] m_HeadBindLocalRots;
        private bool m_BindCaptured;

        public ref TurnBankingSettings Settings => ref m_Settings;
        public float BankAmount => m_State.BankAmount;
        public float SmoothedYawRateDegPerSec => m_State.SmoothedYawRateDegPerSec;
        public Vector3 CurrentRootPositionOffset => m_Settings.PositionOffsetPerUnit * m_State.BankAmount;
        public Vector3 CurrentLeanEulerDegrees => m_Settings.RotationDegreesPerUnit * m_State.BankAmount;

        public bool AutoSampleInLateUpdate
        {
            get => m_AutoSampleInLateUpdate;
            set => m_AutoSampleInLateUpdate = value;
        }

        public bool RestoreBindPoseBeforeApply
        {
            get => m_RestoreBindPoseBeforeApply;
            set
            {
                m_RestoreBindPoseBeforeApply = value;
                if (value && !m_BindCaptured)
                {
                    CaptureBindPoses();
                }
            }
        }

        public bool IsGrounded
        {
            get => m_IsGrounded;
            set => m_IsGrounded = value;
        }

        private void Awake()
        {
            CaptureBindPoses();
        }

        private void LateUpdate()
        {
            if (!m_AutoSampleInLateUpdate) return;

            float dt = Time.deltaTime;
            if (dt <= 1e-6f) return;

            Vector3 currentPos = transform.position;
            Vector3 velocity = m_HasSampledWorldPos ? (currentPos - m_LastSampledWorldPos) / dt : Vector3.zero;
            m_LastSampledWorldPos = currentPos;
            m_HasSampledWorldPos = true;

            Evaluate(velocity, transform.eulerAngles.y, m_IsGrounded, dt);
        }

        /// <summary>配置受侧倾驱动的根/骨盆骨骼、脊柱链与头部反向补偿骨骼，并记录初始绑定姿态。</summary>
        public void ConfigureBones(
            Transform bankRootBone,
            Transform[] spineBones = null,
            Transform[] headBones = null,
            bool restoreBindPoseBeforeApply = false)
        {
            m_BankRootBone = bankRootBone;
            m_SpineBones = spineBones;
            m_HeadBones = headBones;
            m_RestoreBindPoseBeforeApply = restoreBindPoseBeforeApply;
            ClearOffsetRecords();
            CaptureBindPoses();
        }

        public void CaptureBindPoses()
        {
            if (m_BankRootBone != null)
            {
                m_RootBindLocalPos = m_BankRootBone.localPosition;
                m_RootBindLocalRot = m_BankRootBone.localRotation;
            }

            if (m_SpineBones != null && m_SpineBones.Length > 0)
            {
                m_SpineBindLocalRots = new Quaternion[m_SpineBones.Length];
                for (int i = 0; i < m_SpineBones.Length; i++)
                {
                    m_SpineBindLocalRots[i] = m_SpineBones[i] != null ? m_SpineBones[i].localRotation : Quaternion.identity;
                }
            }
            else
            {
                m_SpineBindLocalRots = null;
            }

            if (m_HeadBones != null && m_HeadBones.Length > 0)
            {
                m_HeadBindLocalRots = new Quaternion[m_HeadBones.Length];
                for (int i = 0; i < m_HeadBones.Length; i++)
                {
                    m_HeadBindLocalRots[i] = m_HeadBones[i] != null ? m_HeadBones[i].localRotation : Quaternion.identity;
                }
            }
            else
            {
                m_HeadBindLocalRots = null;
            }

            m_BindCaptured = true;
        }

        public void ResetFilter()
        {
            m_State.Reset();
            m_HasSampledWorldPos = false;
            if (m_RestoreBindPoseBeforeApply)
            {
                RestoreCapturedBindPoses();
                ClearOffsetRecords();
            }
            else
            {
                UndoPreviousOffsets();
            }
        }

        /// <summary>按世界速度向量与角色偏航角更新滤波并将侧倾姿态施加到骨骼链。</summary>
        public float Evaluate(Vector3 worldVelocity, float characterYawDeg, bool isGrounded, float deltaTime)
        {
            m_IsGrounded = isGrounded;
            float bank = m_State.Step(in m_Settings, worldVelocity, characterYawDeg, isGrounded, deltaTime);
            ApplyBankToBones(bank);
            return bank;
        }

        /// <summary>按平面速率与显式转向角速度（度/秒）更新滤波并将侧倾姿态施加到骨骼链。</summary>
        public float EvaluateWithAngularVelocity(
            float planarSpeed,
            float yawRateDegPerSec,
            bool isGrounded,
            float deltaTime,
            float moveDirectionFactor = 1f)
        {
            m_IsGrounded = isGrounded;
            float bank = m_State.StepWithAngularVelocity(
                in m_Settings,
                planarSpeed,
                yawRateDegPerSec,
                moveDirectionFactor,
                isGrounded,
                deltaTime);
            ApplyBankToBones(bank);
            return bank;
        }

        public void ApplyBankToBones(float bankAmount)
        {
            if (m_RestoreBindPoseBeforeApply)
            {
                if (!m_BindCaptured) CaptureBindPoses();
                RestoreCapturedBindPoses();
                ClearOffsetRecords();
            }
            else
            {
                // Drift guard: if nothing (e.g. an Animator) rewrote a bone since our last write, remove the
                // previously applied lean first so offsets never accumulate frame over frame.
                UndoPreviousOffsets();
            }

            if (Mathf.Abs(bankAmount) < 1e-4f) return;

            float spineShare = (m_SpineBones != null && m_SpineBones.Length > 0) ? m_Settings.SpineMultiplier : 0f;
            float rootShare = 1f - spineShare;

            if (m_BankRootBone != null)
            {
                Vector3 posOffset = m_Settings.PositionOffsetPerUnit * bankAmount;
                Quaternion rootBankRot = Quaternion.Euler(m_Settings.RotationDegreesPerUnit * (bankAmount * rootShare));
                ApplyOffset(m_BankRootBone, posOffset, rootBankRot, ref m_RootOffset);
            }

            if (m_SpineBones != null && m_SpineBones.Length > 0 && Mathf.Abs(spineShare) > 1e-4f)
            {
                int validSpines = CountValidTransforms(m_SpineBones);
                if (validSpines > 0)
                {
                    EnsureOffsetArray(ref m_SpineOffsets, m_SpineBones.Length);
                    Quaternion perSpineRot = Quaternion.Euler(
                        m_Settings.RotationDegreesPerUnit * (bankAmount * spineShare / validSpines));
                    for (int i = 0; i < m_SpineBones.Length; i++)
                    {
                        if (m_SpineBones[i] != null)
                        {
                            ApplyOffset(m_SpineBones[i], Vector3.zero, perSpineRot, ref m_SpineOffsets[i]);
                        }
                    }
                }
            }

            if (m_HeadBones != null && m_HeadBones.Length > 0 && Mathf.Abs(m_Settings.HeadCounterMultiplier) > 1e-4f)
            {
                int validHeads = CountValidTransforms(m_HeadBones);
                if (validHeads > 0)
                {
                    EnsureOffsetArray(ref m_HeadOffsets, m_HeadBones.Length);
                    Quaternion perHeadRot = Quaternion.Euler(
                        m_Settings.RotationDegreesPerUnit * (bankAmount * m_Settings.HeadCounterMultiplier / validHeads));
                    for (int i = 0; i < m_HeadBones.Length; i++)
                    {
                        if (m_HeadBones[i] != null)
                        {
                            ApplyOffset(m_HeadBones[i], Vector3.zero, perHeadRot, ref m_HeadOffsets[i]);
                        }
                    }
                }
            }
        }

        private struct BoneOffsetRecord
        {
            public bool Has;
            public Vector3 WrittenPos;
            public Quaternion WrittenRot;
            public Vector3 PosOffset;
            public Quaternion RotOffset;
        }

        private BoneOffsetRecord m_RootOffset;
        private BoneOffsetRecord[] m_SpineOffsets;
        private BoneOffsetRecord[] m_HeadOffsets;

        private static void ApplyOffset(Transform bone, Vector3 posOffset, Quaternion rotOffset, ref BoneOffsetRecord rec)
        {
            bone.localPosition += posOffset;
            bone.localRotation *= rotOffset;
            rec.Has = true;
            rec.PosOffset = posOffset;
            rec.RotOffset = rotOffset;
            rec.WrittenPos = bone.localPosition;
            rec.WrittenRot = bone.localRotation;
        }

        private static void UndoOffset(Transform bone, ref BoneOffsetRecord rec)
        {
            if (!rec.Has) return;
            rec.Has = false;
            if (bone == null) return;
            // Unity's Vector3/Quaternion equality is tolerance-based, so this detects "untouched since our write".
            if (bone.localPosition == rec.WrittenPos && bone.localRotation == rec.WrittenRot)
            {
                bone.localRotation *= Quaternion.Inverse(rec.RotOffset);
                bone.localPosition -= rec.PosOffset;
            }
        }

        private void UndoPreviousOffsets()
        {
            UndoOffset(m_BankRootBone, ref m_RootOffset);
            if (m_SpineBones != null && m_SpineOffsets != null)
            {
                int n = Mathf.Min(m_SpineBones.Length, m_SpineOffsets.Length);
                for (int i = 0; i < n; i++) UndoOffset(m_SpineBones[i], ref m_SpineOffsets[i]);
            }
            if (m_HeadBones != null && m_HeadOffsets != null)
            {
                int n = Mathf.Min(m_HeadBones.Length, m_HeadOffsets.Length);
                for (int i = 0; i < n; i++) UndoOffset(m_HeadBones[i], ref m_HeadOffsets[i]);
            }
        }

        private void ClearOffsetRecords()
        {
            m_RootOffset.Has = false;
            if (m_SpineOffsets != null) System.Array.Clear(m_SpineOffsets, 0, m_SpineOffsets.Length);
            if (m_HeadOffsets != null) System.Array.Clear(m_HeadOffsets, 0, m_HeadOffsets.Length);
        }

        private static void EnsureOffsetArray(ref BoneOffsetRecord[] arr, int length)
        {
            if (arr == null || arr.Length != length) arr = new BoneOffsetRecord[length];
        }

        private void RestoreCapturedBindPoses()
        {
            if (m_BankRootBone != null)
            {
                m_BankRootBone.localPosition = m_RootBindLocalPos;
                m_BankRootBone.localRotation = m_RootBindLocalRot;
            }

            if (m_SpineBones != null && m_SpineBindLocalRots != null)
            {
                int count = Mathf.Min(m_SpineBones.Length, m_SpineBindLocalRots.Length);
                for (int i = 0; i < count; i++)
                {
                    if (m_SpineBones[i] != null)
                    {
                        m_SpineBones[i].localRotation = m_SpineBindLocalRots[i];
                    }
                }
            }

            if (m_HeadBones != null && m_HeadBindLocalRots != null)
            {
                int count = Mathf.Min(m_HeadBones.Length, m_HeadBindLocalRots.Length);
                for (int i = 0; i < count; i++)
                {
                    if (m_HeadBones[i] != null)
                    {
                        m_HeadBones[i].localRotation = m_HeadBindLocalRots[i];
                    }
                }
            }
        }

        private static int CountValidTransforms(Transform[] arr)
        {
            int count = 0;
            for (int i = 0; i < arr.Length; i++)
            {
                if (arr[i] != null) count++;
            }
            return count;
        }
    }
}
