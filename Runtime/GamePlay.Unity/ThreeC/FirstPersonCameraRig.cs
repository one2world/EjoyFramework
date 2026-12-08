//------------------------------------------------------------
// EjoyGame Framework — GamePlay.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using EjoyFramework.GamePlay.ThreeC;
using UnityEngine;

namespace EjoyFramework.GamePlay.Unity.ThreeC
{
    /// <summary>
    /// 第一人称相机支架组件（对齐 CAM01 / ART04）：
    /// 驱动视角偏航/俯仰、冲刺/瞄准 FOV 阻尼过渡，以及程序化后坐力/受击弹簧偏移。
    /// </summary>
    [DefaultExecutionOrder(200)]
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/GamePlay/ThreeC/First Person Camera Rig")]
    public sealed class FirstPersonCameraRig : MonoBehaviour
    {
        [SerializeField] private Transform m_EyeAnchor = null;
        [SerializeField] private Transform m_CharacterYawRoot = null;
        [SerializeField] private Transform m_WeaponPivot = null;
        [SerializeField] private Camera m_Camera = null;
        [SerializeField] private float m_BaseFov = 90f;
        [SerializeField] private float m_SprintFovMultiplier = 1.08f;
        [SerializeField] private float m_DefaultAdsFov = 65f;
        [SerializeField] private float m_FovSmoothTime = 0.08f;

        private FirstPersonCameraController m_Controller;
        private Vector2 m_PendingLookDelta;
        private bool m_IsSprinting;
        private bool m_IsAiming;
        private float m_AdsFovOverride;

        public FirstPersonCameraController Controller => m_Controller ?? EnsureController();
        public FirstPersonCameraState LastState { get; private set; }

        private void Awake()
        {
            EnsureController();
            if (m_Camera == null) m_Camera = GetComponentInChildren<Camera>();
        }

        public void AddLookDelta(Vector2 yawPitchDegrees)
        {
            m_PendingLookDelta += yawPitchDegrees;
        }

        public void SetMoveState(bool isSprinting, bool isAiming, float adsFovOverride = 0f)
        {
            m_IsSprinting = isSprinting;
            m_IsAiming = isAiming;
            m_AdsFovOverride = adsFovOverride;
        }

        public void ApplyRecoil(float pitchUpDegrees, float yawSideDegrees, float rollDegrees = 0f, float kickbackZ = -0.04f)
        {
            Controller.ApplyRecoilImpulse(pitchUpDegrees, yawSideDegrees, rollDegrees, kickbackZ);
        }

        public void ApplyDamageFlinch(float pitchDegrees, float rollDegrees)
        {
            Controller.ApplyDamageFlinch(pitchDegrees, rollDegrees);
        }

        private void LateUpdate()
        {
            StepRig(Time.unscaledDeltaTime);
        }

        public FirstPersonCameraState StepRig(float deltaSeconds)
        {
            using (ThreeCPerformanceCounters.Camera.Measure())
            {
                var ctrl = EnsureController();
                var state = ctrl.Step(
                    m_PendingLookDelta.x,
                    m_PendingLookDelta.y,
                    m_IsSprinting,
                    m_IsAiming,
                    deltaSeconds,
                    m_AdsFovOverride);
                m_PendingLookDelta = Vector2.zero;
                LastState = state;

                Vector3 posOffset = new Vector3(
                    state.LocalPositionOffset.X,
                    state.LocalPositionOffset.Y,
                    state.LocalPositionOffset.Z);

                if (m_CharacterYawRoot != null)
                {
                    m_CharacterYawRoot.rotation = Quaternion.Euler(0f, state.BaseYaw, 0f);
                }

                if (m_EyeAnchor != null)
                {
                    transform.position = m_EyeAnchor.TransformPoint(posOffset);
                }

                transform.rotation = Quaternion.Euler(state.EffectivePitch, state.EffectiveYaw, state.EffectiveRoll);

                if (m_WeaponPivot != null)
                {
                    m_WeaponPivot.localPosition = posOffset;
                }

                if (m_Camera != null)
                {
                    m_Camera.fieldOfView = state.FieldOfView;
                }

                return state;
            }
        }

        private FirstPersonCameraController EnsureController()
        {
            if (m_Controller == null)
            {
                m_Controller = new FirstPersonCameraController(
                    m_BaseFov,
                    m_SprintFovMultiplier,
                    m_DefaultAdsFov,
                    m_FovSmoothTime);
                Vector3 euler = transform.eulerAngles;
                float pitch = euler.x > 180f ? euler.x - 360f : euler.x;
                m_Controller.SetAngles(euler.y, pitch);
            }
            return m_Controller;
        }
    }
}
