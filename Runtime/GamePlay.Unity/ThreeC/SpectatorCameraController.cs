//------------------------------------------------------------
// EjoyGame Framework — GamePlay.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Collections.Generic;
using EjoyFramework.GamePlay.ThreeC;
using UnityEngine;

namespace EjoyFramework.GamePlay.Unity.ThreeC
{
    public enum SpectatorCameraMode : byte
    {
        FreeFly = 0,
        FixedCarousel = 1,
    }

    /// <summary>
    /// 通用自由飞行与固定机位轮播观战相机组件（对齐 CAM01）。
    /// </summary>
    [DefaultExecutionOrder(200)]
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/GamePlay/ThreeC/Spectator Camera Controller")]
    public sealed class SpectatorCameraController : MonoBehaviour
    {
        [SerializeField] private SpectatorCameraMode m_Mode = SpectatorCameraMode.FreeFly;
        [SerializeField] private Camera m_Camera = null;
        [SerializeField] private Transform[] m_FixedVantageTransforms = null;
        [SerializeField] private float m_FreeFlySpeed = 12f;
        [SerializeField] private float m_BoostMultiplier = 2.5f;
        [SerializeField] private float m_AutoCycleSeconds = 0f;

        private SpectatorFreeFlyMotor m_FreeFly;
        private readonly SpectatorFixedPointCarousel m_Carousel = new SpectatorFixedPointCarousel();

        public SpectatorCameraMode Mode
        {
            get => m_Mode;
            set
            {
                if (m_Mode == value) return;
                m_Mode = value;
                if (m_Mode == SpectatorCameraMode.FreeFly)
                {
                    SyncFreeFlyFromTransform();
                }
            }
        }

        public SpectatorFreeFlyMotor FreeFly => EnsureFreeFly();
        public SpectatorFixedPointCarousel Carousel => m_Carousel;

        private void Awake()
        {
            EnsureFreeFly();
            if (m_Camera == null) m_Camera = GetComponentInChildren<Camera>();
            m_Carousel.AutoCycleIntervalSeconds = m_AutoCycleSeconds;
            RebuildVantagePointsFromTransforms();
        }

        public void RebuildVantagePointsFromTransforms()
        {
            if (m_FixedVantageTransforms == null || m_FixedVantageTransforms.Length == 0) return;
            var list = new List<SpectatorCameraPose>(m_FixedVantageTransforms.Length);
            for (int i = 0; i < m_FixedVantageTransforms.Length; i++)
            {
                var t = m_FixedVantageTransforms[i];
                if (t == null) continue;
                Vector3 p = t.position;
                Vector3 e = t.eulerAngles;
                float pitch = e.x > 180f ? e.x - 360f : e.x;
                list.Add(new SpectatorCameraPose(new ThreeCVector3(p.x, p.y, p.z), e.y, pitch, m_Camera != null ? m_Camera.fieldOfView : 90f));
            }
            m_Carousel.SetPoints(list);
        }

        public void StepFreeFly(Vector3 moveInput, Vector2 lookDeltaDegrees, bool boostHeld, float deltaSeconds)
        {
            var pose = EnsureFreeFly().Step(
                moveInput.x,
                moveInput.z,
                moveInput.y,
                lookDeltaDegrees.x,
                lookDeltaDegrees.y,
                boostHeld,
                deltaSeconds);
            ApplyPose(in pose);
        }

        public void StepCarousel(float deltaSeconds)
        {
            if (m_Carousel.Count == 0) return;
            var pose = m_Carousel.Step(deltaSeconds);
            ApplyPose(in pose);
        }

        public void NextVantagePoint()
        {
            if (m_Carousel.Count == 0) return;
            var pose = m_Carousel.Next();
            ApplyPose(in pose);
        }

        public void PreviousVantagePoint()
        {
            if (m_Carousel.Count == 0) return;
            var pose = m_Carousel.Previous();
            ApplyPose(in pose);
        }

        private void ApplyPose(in SpectatorCameraPose pose)
        {
            transform.SetPositionAndRotation(
                new Vector3(pose.Position.X, pose.Position.Y, pose.Position.Z),
                Quaternion.Euler(pose.Pitch, pose.Yaw, 0f));
            if (m_Camera != null && pose.FieldOfView > 10f)
            {
                m_Camera.fieldOfView = pose.FieldOfView;
            }
        }

        private SpectatorFreeFlyMotor EnsureFreeFly()
        {
            if (m_FreeFly == null)
            {
                m_FreeFly = new SpectatorFreeFlyMotor(m_FreeFlySpeed, m_BoostMultiplier);
                SyncFreeFlyFromTransform();
            }
            return m_FreeFly;
        }

        private void SyncFreeFlyFromTransform()
        {
            if (m_FreeFly == null) return;
            Vector3 p = transform.position;
            Vector3 e = transform.eulerAngles;
            float pitch = e.x > 180f ? e.x - 360f : e.x;
            m_FreeFly.SetPose(new ThreeCVector3(p.x, p.y, p.z), e.y, pitch);
        }
    }
}
