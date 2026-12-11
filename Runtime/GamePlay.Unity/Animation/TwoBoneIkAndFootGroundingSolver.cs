//------------------------------------------------------------
// EjoyGame Framework — GamePlay.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using UnityEngine;

namespace EjoyFramework.GamePlay.Unity.Animation
{
    /// <summary>
    /// 精确四元数半角双骨骼 IK（含锁骨前伸补偿）+ 双足地形射线探测、骨盆下沉阻尼与着地膝盖缓冲（Landing Squash）解算器：
    /// <list type="bullet">
    /// <item><b>双骨骼解析 IK</b>：基于余弦定理与四元数半角公式 <c>(axis * sin(Δθ/2), cos(Δθ/2))</c> 直接在世界空间旋转关节，零欧拉角万向节死锁，支持直肢极向量（Pole Vector）回退；</item>
    /// <item><b>锁骨前伸补偿</b>：当手部目标超出舒适臂展阈值时，按比例与最大角度上限平滑驱动锁骨前伸，避免双手持枪大俯仰/换弹时肘部锁死或脱手；</item>
    /// <item><b>双足接地与着地缓冲</b>：向下探测左右足地形高度与法线倾角，平滑阻尼骨盆下沉量（<c>min(leftOffset, rightOffset, 0)</c>）并叠加着地冲击弹簧压缩（Landing Squash），在保持双足锁地的同时自然屈膝缓冲。</item>
    /// </list>
    /// </summary>
    [DefaultExecutionOrder(250)]
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/GamePlay/Animation/Two-Bone IK And Foot Grounding Solver")]
    public sealed class TwoBoneIkAndFootGroundingSolver : MonoBehaviour
    {
        /// <summary>自定义地形射线查询委托（用于确定性物理世界或无碰撞体单元测试覆盖）。</summary>
        public delegate bool GroundRaycastHandler(
            Vector3 origin,
            Vector3 direction,
            float maxDistance,
            int layerMask,
            out Vector3 hitPoint,
            out Vector3 hitNormal);

        [Header("Character & Pelvis")]
        [SerializeField] private Transform m_CharacterRoot = null;
        [SerializeField] private Transform m_PelvisBone = null;
        [SerializeField] private bool m_SolveInLateUpdate = true;

        [Header("Legs (Thigh -> Calf -> Foot)")]
        [SerializeField] private Transform m_LeftThigh = null;
        [SerializeField] private Transform m_LeftCalf = null;
        [SerializeField] private Transform m_LeftFoot = null;
        [SerializeField] private Transform m_LeftKneePole = null;

        [SerializeField] private Transform m_RightThigh = null;
        [SerializeField] private Transform m_RightCalf = null;
        [SerializeField] private Transform m_RightFoot = null;
        [SerializeField] private Transform m_RightKneePole = null;
        [SerializeField] private Vector3 m_DefaultLocalKneePoleOffset = new Vector3(0f, 0.5f, 1.0f);

        [Header("Foot Raycast & Pelvis Grounding")]
        [SerializeField] private bool m_EnableFootGrounding = true;
        [SerializeField] private LayerMask m_GroundLayers = ~0;
        [SerializeField] private float m_RaycastUpOffset = 0.5f;
        [SerializeField] private float m_RaycastDownDistance = 0.85f;
        [SerializeField] private float m_MaxStepHeight = 0.45f;
        [SerializeField] private float m_MaxStepDepth = 0.45f;
        [SerializeField] private float m_MaxFootSlopeDegrees = 35f;
        [SerializeField] private float m_FootDampSpeed = 18f;
        [SerializeField] private float m_PelvisSinkDampSpeed = 12f;
        [SerializeField] private float m_GroundingWeightBlendSpeed = 10f;

        [Header("Landing Knee Squash")]
        [SerializeField] private bool m_EnableLandingSquash = true;
        [SerializeField] private float m_MinLandingSpeed = 2.0f;
        [SerializeField] private float m_MaxLandingSpeed = 8.5f;
        [SerializeField] private float m_MaxLandingSquashDepth = 0.18f;
        [SerializeField] private float m_LandingCompressSpeed = 24f;
        [SerializeField] private float m_LandingRecoverSpeed = 8f;

        [Header("Optional Off-Hand / Arm IK With Clavicle Reach")]
        [SerializeField] private Transform m_LeftClavicle = null;
        [SerializeField] private Transform m_LeftUpperArm = null;
        [SerializeField] private Transform m_LeftForearm = null;
        [SerializeField] private Transform m_LeftHand = null;
        [SerializeField] private Transform m_LeftHandTarget = null;
        [SerializeField] private Transform m_LeftElbowPole = null;
        [Range(0f, 1f)]
        [SerializeField] private float m_LeftHandIkWeight = 0f;
        [Range(0.5f, 1f)]
        [SerializeField] private float m_ClavicleEngageRatio = 0.8f;
        [Range(0f, 1f)]
        [SerializeField] private float m_ClavicleWeight = 0.65f;
        [Range(0f, 45f)]
        [SerializeField] private float m_MaxClavicleDegrees = 20f;

        private GroundRaycastHandler m_RaycastOverride;
        private bool m_IsGrounded = true;
        private bool m_WasGrounded = true;
        private float m_VerticalVelocity;

        private float m_GroundingWeight = 1f;
        private float m_LeftFootOffsetY;
        private float m_RightFootOffsetY;
        private Vector3 m_LeftFootNormal = Vector3.up;
        private Vector3 m_RightFootNormal = Vector3.up;
        private float m_CurrentPelvisSinkY;

        private float m_LandingEnvelopeTargetY;
        private float m_CurrentLandingSquashY;

        public GroundRaycastHandler RaycastOverride
        {
            get => m_RaycastOverride;
            set => m_RaycastOverride = value;
        }

        public bool SolveInLateUpdate
        {
            get => m_SolveInLateUpdate;
            set => m_SolveInLateUpdate = value;
        }

        public bool EnableFootGrounding
        {
            get => m_EnableFootGrounding;
            set => m_EnableFootGrounding = value;
        }

        public bool EnableLandingSquash
        {
            get => m_EnableLandingSquash;
            set => m_EnableLandingSquash = value;
        }

        public float LeftHandIkWeight
        {
            get => m_LeftHandIkWeight;
            set => m_LeftHandIkWeight = Mathf.Clamp01(value);
        }

        public Transform LeftHandTarget
        {
            get => m_LeftHandTarget;
            set => m_LeftHandTarget = value;
        }

        public float GroundingWeight => m_GroundingWeight;
        public float LeftFootOffsetY => m_LeftFootOffsetY;
        public float RightFootOffsetY => m_RightFootOffsetY;
        public Vector3 LeftFootNormal => m_LeftFootNormal;
        public Vector3 RightFootNormal => m_RightFootNormal;
        public float CurrentPelvisSinkY => m_CurrentPelvisSinkY;
        public float CurrentLandingSquashY => m_CurrentLandingSquashY;
        public float TotalPelvisVerticalOffset => m_CurrentPelvisSinkY + m_CurrentLandingSquashY;
        public float LandingSquashNormalized01
            => m_MaxLandingSquashDepth > 1e-5f ? Mathf.Clamp01(-m_CurrentLandingSquashY / m_MaxLandingSquashDepth) : 0f;

        private void Awake()
        {
            if (m_CharacterRoot == null)
            {
                m_CharacterRoot = transform;
            }
        }

        private void LateUpdate()
        {
            if (m_SolveInLateUpdate)
            {
                Solve(m_IsGrounded, m_VerticalVelocity, Time.deltaTime);
            }
        }

        /// <summary>配置角色骨盆与左右双腿骨骼链。</summary>
        public void ConfigureLegRig(
            Transform characterRoot,
            Transform pelvisBone,
            Transform leftThigh,
            Transform leftCalf,
            Transform leftFoot,
            Transform rightThigh,
            Transform rightCalf,
            Transform rightFoot,
            Transform leftKneePole = null,
            Transform rightKneePole = null)
        {
            m_CharacterRoot = characterRoot != null ? characterRoot : transform;
            m_PelvisBone = pelvisBone;
            m_LeftThigh = leftThigh;
            m_LeftCalf = leftCalf;
            m_LeftFoot = leftFoot;
            m_RightThigh = rightThigh;
            m_RightCalf = rightCalf;
            m_RightFoot = rightFoot;
            m_LeftKneePole = leftKneePole;
            m_RightKneePole = rightKneePole;
        }

        /// <summary>配置带锁骨前伸补偿的手臂双骨骼 IK（如副手握持武器护木 Off-Hand IK）。</summary>
        public void ConfigureLeftArmRig(
            Transform clavicle,
            Transform upperArm,
            Transform forearm,
            Transform hand,
            Transform target = null,
            Transform elbowPole = null,
            float weight = 1f)
        {
            m_LeftClavicle = clavicle;
            m_LeftUpperArm = upperArm;
            m_LeftForearm = forearm;
            m_LeftHand = hand;
            m_LeftHandTarget = target;
            m_LeftElbowPole = elbowPole;
            m_LeftHandIkWeight = Mathf.Clamp01(weight);
        }

        /// <summary>由移动控制器每帧写入最新接地状态与垂直速度（供 <see cref="LateUpdate"/> 自动解算）。</summary>
        public void SetMotionState(bool isGrounded, float verticalVelocity)
        {
            m_IsGrounded = isGrounded;
            m_VerticalVelocity = verticalVelocity;
        }

        /// <summary>显式注入一次着地冲击（按向下落速触发骨盆下压与双膝屈曲缓冲）。</summary>
        public void TriggerLanding(float downwardImpactSpeed)
        {
            if (!m_EnableLandingSquash || downwardImpactSpeed < m_MinLandingSpeed) return;

            float span = Mathf.Max(0.01f, m_MaxLandingSpeed - m_MinLandingSpeed);
            float t = Mathf.Clamp01((downwardImpactSpeed - m_MinLandingSpeed) / span);
            float squashDepth = -m_MaxLandingSquashDepth * t;
            if (squashDepth < m_LandingEnvelopeTargetY)
            {
                m_LandingEnvelopeTargetY = squashDepth;
            }
        }

        /// <summary>重置所有平滑滤波器与着地缓冲状态（角色重生或对象池复用时调用）。</summary>
        public void ResetState(bool grounded = true)
        {
            m_IsGrounded = grounded;
            m_WasGrounded = grounded;
            m_VerticalVelocity = 0f;
            m_GroundingWeight = grounded ? 1f : 0f;
            m_LeftFootOffsetY = 0f;
            m_RightFootOffsetY = 0f;
            m_LeftFootNormal = Vector3.up;
            m_RightFootNormal = Vector3.up;
            m_CurrentPelvisSinkY = 0f;
            m_LandingEnvelopeTargetY = 0f;
            m_CurrentLandingSquashY = 0f;
        }

        /// <summary>
        /// 在基础动画采样完成后执行完整接地探测、骨盆阻尼/着地缓冲偏移以及双腿/手臂双骨骼 IK 解算。
        /// </summary>
        public void Solve(bool isGrounded, float verticalVelocity, float deltaTime)
        {
            m_IsGrounded = isGrounded;
            m_VerticalVelocity = verticalVelocity;

            if (!m_WasGrounded && isGrounded && verticalVelocity < 0f)
            {
                TriggerLanding(-verticalVelocity);
            }
            m_WasGrounded = isGrounded;

            float dt = Mathf.Max(0f, deltaTime);
            Transform rootTf = m_CharacterRoot != null ? m_CharacterRoot : transform;

            // Capture pre-IK animated foot poses before lowering pelvis so planted feet stay locked to ground during squash/sink!
            bool hasLeftLeg = m_LeftThigh != null && m_LeftCalf != null && m_LeftFoot != null;
            bool hasRightLeg = m_RightThigh != null && m_RightCalf != null && m_RightFoot != null;

            Vector3 animLeftFootPos = hasLeftLeg ? m_LeftFoot.position : Vector3.zero;
            Quaternion animLeftFootRot = hasLeftLeg ? m_LeftFoot.rotation : Quaternion.identity;
            Vector3 animRightFootPos = hasRightLeg ? m_RightFoot.position : Vector3.zero;
            Quaternion animRightFootRot = hasRightLeg ? m_RightFoot.rotation : Quaternion.identity;

            // 1. Update landing squash spring-damper envelope
            if (m_EnableLandingSquash)
            {
                m_LandingEnvelopeTargetY = DampFloat(m_LandingEnvelopeTargetY, 0f, m_LandingRecoverSpeed, dt);
                float squashSpeed = m_LandingEnvelopeTargetY < m_CurrentLandingSquashY
                    ? m_LandingCompressSpeed
                    : m_LandingRecoverSpeed;
                m_CurrentLandingSquashY = DampFloat(m_CurrentLandingSquashY, m_LandingEnvelopeTargetY, squashSpeed, dt);
                if (Mathf.Abs(m_CurrentLandingSquashY) < 1e-5f && Mathf.Abs(m_LandingEnvelopeTargetY) < 1e-5f)
                {
                    m_CurrentLandingSquashY = 0f;
                    m_LandingEnvelopeTargetY = 0f;
                }
            }
            else
            {
                m_LandingEnvelopeTargetY = 0f;
                m_CurrentLandingSquashY = 0f;
            }

            // 2. Dual-foot terrain raycast probing & pelvis sink damping
            float targetGroundingWeight = (m_EnableFootGrounding && isGrounded) ? 1f : 0f;
            m_GroundingWeight = DampFloat(m_GroundingWeight, targetGroundingWeight, m_GroundingWeightBlendSpeed, dt);

            float targetLeftOffset = 0f;
            float targetRightOffset = 0f;
            Vector3 targetLeftNormal = Vector3.up;
            Vector3 targetRightNormal = Vector3.up;

            if (m_EnableFootGrounding && isGrounded)
            {
                float rootY = rootTf.position.y;
                if (hasLeftLeg)
                {
                    ProbeFootGround(rootTf, animLeftFootPos, rootY, out targetLeftOffset, out targetLeftNormal);
                }
                if (hasRightLeg)
                {
                    ProbeFootGround(rootTf, animRightFootPos, rootY, out targetRightOffset, out targetRightNormal);
                }

                // Enforce maximum differential step span between left and right feet
                float maxSpan = m_MaxStepHeight + m_MaxStepDepth;
                float diff = Mathf.Abs(targetLeftOffset - targetRightOffset);
                if (diff > maxSpan && diff > 1e-5f)
                {
                    float scale = maxSpan / diff;
                    targetLeftOffset *= scale;
                    targetRightOffset *= scale;
                }
            }

            m_LeftFootOffsetY = DampFloat(m_LeftFootOffsetY, targetLeftOffset, m_FootDampSpeed, dt);
            m_RightFootOffsetY = DampFloat(m_RightFootOffsetY, targetRightOffset, m_FootDampSpeed, dt);

            float normalBlend = ExponentialFactor(m_FootDampSpeed, dt);
            m_LeftFootNormal = Vector3.Slerp(m_LeftFootNormal, targetLeftNormal, normalBlend).normalized;
            m_RightFootNormal = Vector3.Slerp(m_RightFootNormal, targetRightNormal, normalBlend).normalized;

            float targetPelvisSink = (m_EnableFootGrounding && isGrounded)
                ? Mathf.Min(0f, Mathf.Min(m_LeftFootOffsetY, m_RightFootOffsetY)) * m_GroundingWeight
                : 0f;
            m_CurrentPelvisSinkY = DampFloat(m_CurrentPelvisSinkY, targetPelvisSink, m_PelvisSinkDampSpeed, dt);

            // 3. Apply combined vertical pelvis offset (terrain sink + landing knee squash)
            float totalPelvisOffsetY = m_CurrentPelvisSinkY + m_CurrentLandingSquashY;
            if (m_PelvisBone != null && Mathf.Abs(totalPelvisOffsetY) > 1e-6f)
            {
                m_PelvisBone.position += new Vector3(0f, totalPelvisOffsetY, 0f);
            }

            // 4. Solve Leg Two-Bone IK whenever grounding or landing squash is active
            float effectiveLegIkWeight = Mathf.Clamp01(Mathf.Max(
                m_GroundingWeight,
                Mathf.Abs(m_CurrentLandingSquashY) > 1e-4f ? 1f : 0f));

            if (effectiveLegIkWeight > 1e-4f)
            {
                if (hasLeftLeg)
                {
                    Vector3 leftPole = m_LeftKneePole != null
                        ? m_LeftKneePole.position
                        : m_LeftThigh.position + rootTf.TransformVector(m_DefaultLocalKneePoleOffset);
                    Vector3 leftGoalPos = animLeftFootPos + new Vector3(0f, m_LeftFootOffsetY * m_GroundingWeight, 0f);
                    Quaternion leftSlopeDelta = ComputeClampedSlopeRotation(m_LeftFootNormal, m_MaxFootSlopeDegrees * m_GroundingWeight);
                    Quaternion leftGoalRot = leftSlopeDelta * animLeftFootRot;

                    SolveTwoBoneIk(
                        m_LeftThigh,
                        m_LeftCalf,
                        m_LeftFoot,
                        leftGoalPos,
                        leftGoalRot,
                        effectiveLegIkWeight,
                        m_GroundingWeight,
                        leftPole,
                        effectiveLegIkWeight);
                }

                if (hasRightLeg)
                {
                    Vector3 rightPole = m_RightKneePole != null
                        ? m_RightKneePole.position
                        : m_RightThigh.position + rootTf.TransformVector(m_DefaultLocalKneePoleOffset);
                    Vector3 rightGoalPos = animRightFootPos + new Vector3(0f, m_RightFootOffsetY * m_GroundingWeight, 0f);
                    Quaternion rightSlopeDelta = ComputeClampedSlopeRotation(m_RightFootNormal, m_MaxFootSlopeDegrees * m_GroundingWeight);
                    Quaternion rightGoalRot = rightSlopeDelta * animRightFootRot;

                    SolveTwoBoneIk(
                        m_RightThigh,
                        m_RightCalf,
                        m_RightFoot,
                        rightGoalPos,
                        rightGoalRot,
                        effectiveLegIkWeight,
                        m_GroundingWeight,
                        rightPole,
                        effectiveLegIkWeight);
                }
            }

            // 5. Optional Left Arm / Off-Hand IK with Clavicle Reach Compensation
            if (m_LeftHandTarget != null &&
                m_LeftHandIkWeight > 1e-4f &&
                m_LeftUpperArm != null &&
                m_LeftForearm != null &&
                m_LeftHand != null)
            {
                Vector3? elbowPole = m_LeftElbowPole != null ? m_LeftElbowPole.position : (Vector3?)null;
                SolveTwoBoneIkWithClavicleReach(
                    m_LeftClavicle,
                    m_LeftUpperArm,
                    m_LeftForearm,
                    m_LeftHand,
                    m_LeftHandTarget.position,
                    m_LeftHandTarget.rotation,
                    m_LeftHandIkWeight,
                    m_LeftHandIkWeight,
                    elbowPole,
                    elbowPole.HasValue ? m_LeftHandIkWeight : 0f,
                    m_ClavicleEngageRatio,
                    m_ClavicleWeight,
                    m_MaxClavicleDegrees);
            }
        }

        /// <summary>
        /// 含锁骨前伸补偿的双骨骼手臂 IK：当目标超出 <paramref name="clavicleEngageRatio"/> 臂展比例时，
        /// 先在 <paramref name="maxClavicleDegrees"/> 角度上限内平滑旋转锁骨前伸，再执行精确四元数半角双骨骼 IK。
        /// </summary>
        public static void SolveTwoBoneIkWithClavicleReach(
            Transform clavicle,
            Transform upperArm,
            Transform forearm,
            Transform hand,
            Vector3 targetPosition,
            Quaternion targetRotation,
            float positionWeight = 1f,
            float rotationWeight = 1f,
            Vector3? elbowPolePosition = null,
            float poleWeight = 1f,
            float clavicleEngageRatio = 0.8f,
            float clavicleWeight = 0.65f,
            float maxClavicleDegrees = 20f)
        {
            if (upperArm == null || forearm == null || hand == null) return;

            float posW = Mathf.Clamp01(positionWeight);
            if (clavicle != null && posW > 1e-5f && clavicleWeight > 1e-5f && maxClavicleDegrees > 1e-4f)
            {
                float upperLen = Vector3.Distance(upperArm.position, forearm.position);
                float lowerLen = Vector3.Distance(forearm.position, hand.position);
                float totalArmLen = upperLen + lowerLen;
                float shoulderToTargetDist = Vector3.Distance(upperArm.position, targetPosition);
                float engageThreshold = totalArmLen * Mathf.Clamp(clavicleEngageRatio, 0.1f, 1.0f);

                if (totalArmLen > 1e-5f && shoulderToTargetDist > engageThreshold)
                {
                    float rampSpan = Mathf.Max(1e-4f, totalArmLen * 0.35f);
                    float excess01 = Mathf.Clamp01((shoulderToTargetDist - engageThreshold) / rampSpan);

                    Vector3 clavToShoulder = upperArm.position - clavicle.position;
                    Vector3 clavToTarget = targetPosition - clavicle.position;
                    if (clavToShoulder.sqrMagnitude > 1e-8f && clavToTarget.sqrMagnitude > 1e-8f)
                    {
                        Quaternion fullSwing = Quaternion.FromToRotation(clavToShoulder.normalized, clavToTarget.normalized);
                        float swingAngleDeg = Quaternion.Angle(Quaternion.identity, fullSwing);
                        if (swingAngleDeg > 1e-4f)
                        {
                            float desiredDeg = Mathf.Min(
                                swingAngleDeg * excess01 * Mathf.Clamp01(clavicleWeight),
                                maxClavicleDegrees) * posW;
                            clavicle.rotation = Quaternion.Slerp(Quaternion.identity, fullSwing, desiredDeg / swingAngleDeg) * clavicle.rotation;
                        }
                    }
                }
            }

            SolveTwoBoneIk(
                upperArm,
                forearm,
                hand,
                targetPosition,
                targetRotation,
                positionWeight,
                rotationWeight,
                elbowPolePosition,
                poleWeight);
        }

        /// <summary>
        /// 精确四元数半角解析双骨骼 IK（对齐 <c>FPSSample AnimJobUtilities.SolveTwoBoneIK</c> 并扩展直肢极向量对齐）。
        /// </summary>
        public static void SolveTwoBoneIk(
            Transform root,
            Transform mid,
            Transform tip,
            Vector3 targetPosition,
            Quaternion targetRotation,
            float positionWeight = 1f,
            float rotationWeight = 1f,
            Vector3? polePosition = null,
            float poleWeight = 1f)
        {
            if (root == null || mid == null || tip == null) return;

            float posW = Mathf.Clamp01(positionWeight);
            float rotW = Mathf.Clamp01(rotationWeight);

            Quaternion cOriginalRotation = tip.rotation;

            if (posW > 1e-6f)
            {
                Vector3 aPos = root.position;
                Vector3 bPos = mid.position;
                Vector3 cPos = tip.position;

                Vector3 ab = bPos - aPos;
                Vector3 bc = cPos - bPos;
                Vector3 ac = cPos - aPos;

                float len1 = ab.magnitude;
                float len2 = bc.magnitude;

                if (len1 > 1e-6f && len2 > 1e-6f)
                {
                    Vector3 blendedGoal = Vector3.Lerp(cPos, targetPosition, posW);
                    Vector3 ad = blendedGoal - aPos;
                    float adLen = ad.magnitude;

                    float oldAbcAngle = TriangleInteriorAngle(ac.magnitude, len1, len2);
                    float newAbcAngle = TriangleInteriorAngle(adLen, len1, len2);

                    Vector3 bendAxis = Vector3.Cross(ab, bc);
                    if (bendAxis.sqrMagnitude < 1e-8f)
                    {
                        bendAxis = ComputeStraightLimbBendAxis(aPos, ab, ad, ac, mid.rotation, polePosition);
                    }
                    bendAxis.Normalize();

                    float halfDelta = 0.5f * (oldAbcAngle - newAbcAngle);
                    float sinHalf = Mathf.Sin(halfDelta);
                    float cosHalf = Mathf.Cos(halfDelta);
                    Quaternion midDeltaQuat = new Quaternion(
                        bendAxis.x * sinHalf,
                        bendAxis.y * sinHalf,
                        bendAxis.z * sinHalf,
                        cosHalf);

                    mid.rotation = midDeltaQuat * mid.rotation;

                    Vector3 newAc = tip.position - aPos;
                    if (newAc.sqrMagnitude > 1e-10f && ad.sqrMagnitude > 1e-10f)
                    {
                        Quaternion swingRoot = Quaternion.FromToRotation(newAc, ad);
                        root.rotation = swingRoot * root.rotation;
                    }

                    // Align mid-joint bend plane toward optional pole vector around ad axis
                    float clampedPoleW = Mathf.Clamp01(poleWeight);
                    if (polePosition.HasValue && clampedPoleW > 1e-5f && adLen > 1e-5f)
                    {
                        Vector3 limbDir = ad / adLen;
                        Vector3 currentMidProj = Vector3.ProjectOnPlane(mid.position - aPos, limbDir);
                        Vector3 desiredPoleProj = Vector3.ProjectOnPlane(polePosition.Value - aPos, limbDir);
                        if (currentMidProj.sqrMagnitude > 1e-8f && desiredPoleProj.sqrMagnitude > 1e-8f)
                        {
                            float twistDeg = Vector3.SignedAngle(currentMidProj, desiredPoleProj, limbDir);
                            root.rotation = Quaternion.AngleAxis(twistDeg * clampedPoleW, limbDir) * root.rotation;
                        }
                    }
                }
            }

            if (rotW > 1e-6f)
            {
                tip.rotation = Quaternion.Slerp(cOriginalRotation, targetRotation, rotW);
            }
        }

        /// <summary>
        /// 共线（完全伸直，如 T-Pose 绑定姿态）肢体的弯曲轴回退：
        /// 1) 有极向量时取 (pole - root) × 目标方向；2) 否则取肢体方向 × 目标方向（目标所在平面）；
        /// 3) 目标也共线时，取中关节局部三轴中与肢体方向最正交者，并对肢体方向做 Gram-Schmidt 正交化。
        /// 保证返回轴始终与肢体方向正交，避免旋转退化为绕肢体自身轴的无效旋转。
        /// </summary>
        internal static Vector3 ComputeStraightLimbBendAxis(
            Vector3 rootPos,
            Vector3 ab,
            Vector3 ad,
            Vector3 ac,
            Quaternion midRotation,
            Vector3? polePosition)
        {
            Vector3 aimDir = ad.sqrMagnitude > 1e-8f ? ad : ac;

            if (polePosition.HasValue)
            {
                Vector3 poleAxis = Vector3.Cross(polePosition.Value - rootPos, aimDir);
                if (poleAxis.sqrMagnitude > 1e-8f) return poleAxis;
            }

            Vector3 targetPlaneAxis = Vector3.Cross(ab, ad);
            if (targetPlaneAxis.sqrMagnitude > 1e-8f) return targetPlaneAxis;

            Vector3 limbDir = ab.normalized;
            Vector3 best = Vector3.zero;
            float bestOrthogonality = -1f;
            Vector3 c0 = midRotation * Vector3.right;
            Vector3 c1 = midRotation * Vector3.forward;
            Vector3 c2 = midRotation * Vector3.up;
            SelectMostOrthogonal(c0, limbDir, ref best, ref bestOrthogonality);
            SelectMostOrthogonal(c1, limbDir, ref best, ref bestOrthogonality);
            SelectMostOrthogonal(c2, limbDir, ref best, ref bestOrthogonality);

            Vector3 orthogonal = best - Vector3.Dot(best, limbDir) * limbDir;
            return orthogonal.sqrMagnitude > 1e-8f ? orthogonal : Vector3.Cross(limbDir, Vector3.up);
        }

        private static void SelectMostOrthogonal(Vector3 candidate, Vector3 limbDir, ref Vector3 best, ref float bestOrthogonality)
        {
            float orthogonality = 1f - Mathf.Abs(Vector3.Dot(candidate.normalized, limbDir));
            if (orthogonality > bestOrthogonality)
            {
                bestOrthogonality = orthogonality;
                best = candidate;
            }
        }

        private void ProbeFootGround(
            Transform rootTf,
            Vector3 animatedFootWorldPos,
            float characterRootY,
            out float clampedOffsetY,
            out Vector3 groundNormal)
        {
            Vector3 rayOrigin = new Vector3(
                animatedFootWorldPos.x,
                characterRootY + m_RaycastUpOffset,
                animatedFootWorldPos.z);
            float maxDist = m_RaycastUpOffset + m_RaycastDownDistance;

            bool hitFound;
            Vector3 hitPoint;
            Vector3 hitNormal;

            if (m_RaycastOverride != null)
            {
                hitFound = m_RaycastOverride(rayOrigin, Vector3.down, maxDist, m_GroundLayers.value, out hitPoint, out hitNormal);
            }
            else
            {
                var scene = rootTf.gameObject.scene.IsValid()
                    ? rootTf.gameObject.scene.GetPhysicsScene()
                    : Physics.defaultPhysicsScene;
                if (scene.Raycast(rayOrigin, Vector3.down, out RaycastHit hit, maxDist, m_GroundLayers.value, QueryTriggerInteraction.Ignore))
                {
                    hitFound = true;
                    hitPoint = hit.point;
                    hitNormal = hit.normal;
                }
                else
                {
                    hitFound = false;
                    hitPoint = default;
                    hitNormal = Vector3.up;
                }
            }

            if (!hitFound)
            {
                clampedOffsetY = 0f;
                groundNormal = Vector3.up;
                return;
            }

            clampedOffsetY = Mathf.Clamp(hitPoint.y - characterRootY, -m_MaxStepDepth, m_MaxStepHeight);
            groundNormal = hitNormal.sqrMagnitude > 1e-6f ? hitNormal.normalized : Vector3.up;
        }

        private static Quaternion ComputeClampedSlopeRotation(Vector3 normal, float maxSlopeDegrees)
        {
            if (maxSlopeDegrees <= 1e-4f || normal.sqrMagnitude < 1e-6f)
            {
                return Quaternion.identity;
            }

            Quaternion fullSlope = Quaternion.FromToRotation(Vector3.up, normal.normalized);
            float angle = Quaternion.Angle(Quaternion.identity, fullSlope);
            if (angle <= maxSlopeDegrees || angle < 1e-4f)
            {
                return fullSlope;
            }
            return Quaternion.Slerp(Quaternion.identity, fullSlope, maxSlopeDegrees / angle);
        }

        private static float TriangleInteriorAngle(float oppositeLen, float side1Len, float side2Len)
        {
            float denom = 2f * side1Len * side2Len;
            if (denom < 1e-8f) return 0f;
            float cosAngle = Mathf.Clamp(
                (side1Len * side1Len + side2Len * side2Len - oppositeLen * oppositeLen) / denom,
                -1f,
                1f);
            return Mathf.Acos(cosAngle);
        }

        private static float ExponentialFactor(float speed, float dt)
        {
            if (dt <= 0f) return 0f;
            if (speed <= 0f) return 1f;
            return 1f - Mathf.Exp(-speed * dt);
        }

        private static float DampFloat(float current, float target, float speed, float dt)
        {
            return Mathf.Lerp(current, target, ExponentialFactor(speed, dt));
        }
    }
}
