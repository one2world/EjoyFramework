//------------------------------------------------------------
// EjoyGame Framework — GamePlay
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;

namespace EjoyFramework.GamePlay.ThreeC
{
    /// <summary>
    /// 三维阻尼弹簧求解器（无引擎依赖，子步进防大帧长发散，供第一人称后坐力、受击晃动与武器摆动复用）。
    /// </summary>
    public sealed class ProceduralSpring3D
    {
        private readonly float m_Stiffness;
        private readonly float m_Damping;
        private readonly float m_MaxDisplacement;

        private ThreeCVector3 m_Value;
        private ThreeCVector3 m_Velocity;
        private ThreeCVector3 m_Target;

        public ThreeCVector3 Value => m_Value;
        public ThreeCVector3 Velocity => m_Velocity;
        public ThreeCVector3 Target => m_Target;

        public ProceduralSpring3D(float stiffness = 180f, float damping = 22f, float maxDisplacement = 45f)
        {
            m_Stiffness = Math.Max(1f, stiffness);
            m_Damping = Math.Max(0.1f, damping);
            m_MaxDisplacement = Math.Max(0.01f, maxDisplacement);
        }

        public void SetTarget(in ThreeCVector3 target)
        {
            m_Target = ClampMagnitude(in target, m_MaxDisplacement);
        }

        public void AddImpulse(float x, float y, float z)
        {
            m_Velocity = new ThreeCVector3(m_Velocity.X + x, m_Velocity.Y + y, m_Velocity.Z + z);
        }

        public void AddImpulse(in ThreeCVector3 impulse)
        {
            AddImpulse(impulse.X, impulse.Y, impulse.Z);
        }

        public ThreeCVector3 Step(float deltaSeconds)
        {
            if (deltaSeconds <= 0f || float.IsNaN(deltaSeconds) || float.IsInfinity(deltaSeconds))
                return m_Value;

            float clampedDt = Math.Min(deltaSeconds, 0.25f);
            const float kMaxSubStep = 1f / 120f;
            int steps = Math.Max(1, (int)Math.Ceiling(clampedDt / kMaxSubStep));
            float h = clampedDt / steps;

            float vx = m_Velocity.X, vy = m_Velocity.Y, vz = m_Velocity.Z;
            float px = m_Value.X, py = m_Value.Y, pz = m_Value.Z;

            for (int i = 0; i < steps; i++)
            {
                float ax = (m_Target.X - px) * m_Stiffness - vx * m_Damping;
                float ay = (m_Target.Y - py) * m_Stiffness - vy * m_Damping;
                float az = (m_Target.Z - pz) * m_Stiffness - vz * m_Damping;

                vx += ax * h;
                vy += ay * h;
                vz += az * h;

                px += vx * h;
                py += vy * h;
                pz += vz * h;
            }

            m_Velocity = new ThreeCVector3(vx, vy, vz);
            var raw = new ThreeCVector3(px, py, pz);
            m_Value = ClampMagnitude(in raw, m_MaxDisplacement);
            return m_Value;
        }

        public void Reset()
        {
            m_Value = default;
            m_Velocity = default;
            m_Target = default;
        }

        private static ThreeCVector3 ClampMagnitude(in ThreeCVector3 v, float maxMag)
        {
            float sq = v.X * v.X + v.Y * v.Y + v.Z * v.Z;
            if (sq <= maxMag * maxMag || sq < 1e-8f) return v;
            float scale = maxMag / (float)Math.Sqrt(sq);
            return new ThreeCVector3(v.X * scale, v.Y * scale, v.Z * scale);
        }
    }

    public readonly struct FirstPersonCameraState
    {
        public float BaseYaw { get; }
        public float BasePitch { get; }
        public float EffectiveYaw { get; }
        public float EffectivePitch { get; }
        public float EffectiveRoll { get; }
        public ThreeCVector3 LocalPositionOffset { get; }
        public float FieldOfView { get; }

        public FirstPersonCameraState(
            float baseYaw,
            float basePitch,
            float effectiveYaw,
            float effectivePitch,
            float effectiveRoll,
            in ThreeCVector3 localPositionOffset,
            float fieldOfView)
        {
            BaseYaw = baseYaw;
            BasePitch = basePitch;
            EffectiveYaw = effectiveYaw;
            EffectivePitch = effectivePitch;
            EffectiveRoll = effectiveRoll;
            LocalPositionOffset = localPositionOffset;
            FieldOfView = fieldOfView;
        }
    }

    /// <summary>
    /// 第一人称相机纯逻辑求解器（对齐 CAM01 / ART04）：
    /// 集成偏航/俯仰钳制、冲刺/瞄准（ADS）FOV 临界阻尼过渡，以及程序化武器后坐力/受击晃动双弹簧。
    /// </summary>
    public sealed class FirstPersonCameraController
    {
        private readonly float m_MinPitch;
        private readonly float m_MaxPitch;
        private readonly float m_BaseFov;
        private readonly float m_SprintFovMultiplier;
        private readonly float m_DefaultAdsFov;
        private readonly float m_FovSmoothTime;

        private readonly ProceduralSpring3D m_AngularSpring;
        private readonly ProceduralSpring3D m_PositionSpring;

        private float m_Yaw;
        private float m_Pitch;
        private float m_CurrentFov;
        private float m_FovVelocity;

        public float BaseFov => m_BaseFov;
        public float CurrentFov => m_CurrentFov;
        public ProceduralSpring3D AngularSpring => m_AngularSpring;
        public ProceduralSpring3D PositionSpring => m_PositionSpring;

        public FirstPersonCameraController(
            float baseFov = 90f,
            float sprintFovMultiplier = 1.08f,
            float defaultAdsFov = 65f,
            float fovSmoothTime = 0.08f,
            float minPitch = -89f,
            float maxPitch = 89f,
            float angularSpringStiffness = 200f,
            float angularSpringDamping = 24f,
            float positionSpringStiffness = 220f,
            float positionSpringDamping = 26f)
        {
            m_BaseFov = Clamp(baseFov, 30f, 150f);
            m_SprintFovMultiplier = Clamp(sprintFovMultiplier, 1f, 1.5f);
            m_DefaultAdsFov = Clamp(defaultAdsFov, 15f, m_BaseFov);
            m_FovSmoothTime = Math.Max(0.005f, fovSmoothTime);
            m_MinPitch = Math.Min(minPitch, maxPitch);
            m_MaxPitch = Math.Max(minPitch, maxPitch);

            m_CurrentFov = m_BaseFov;
            m_AngularSpring = new ProceduralSpring3D(angularSpringStiffness, angularSpringDamping, maxDisplacement: 35f);
            m_PositionSpring = new ProceduralSpring3D(positionSpringStiffness, positionSpringDamping, maxDisplacement: 0.5f);
        }

        public void SetAngles(float yawDegrees, float pitchDegrees)
        {
            m_Yaw = Repeat(yawDegrees, 360f);
            m_Pitch = Clamp(pitchDegrees, m_MinPitch, m_MaxPitch);
        }

        public void ApplyRecoilImpulse(float pitchUpDegrees, float yawSideDegrees, float rollDegrees = 0f, float kickbackZ = -0.04f)
        {
            // Unity Euler X 负向为抬头
            m_AngularSpring.AddImpulse(-pitchUpDegrees, yawSideDegrees, rollDegrees);
            m_PositionSpring.AddImpulse(0f, 0f, kickbackZ);
        }

        public void ApplyDamageFlinch(float pitchImpulseDegrees, float rollImpulseDegrees)
        {
            m_AngularSpring.AddImpulse(pitchImpulseDegrees, 0f, rollImpulseDegrees);
        }

        public FirstPersonCameraState Step(
            float lookYawDeltaDegrees,
            float lookPitchDeltaDegrees,
            bool isSprinting,
            bool isAiming,
            float deltaSeconds,
            float customAdsFov = 0f)
        {
            float dt = deltaSeconds > 0f && !float.IsNaN(deltaSeconds) && !float.IsInfinity(deltaSeconds) ? deltaSeconds : 0f;

            if ( !float.IsNaN(lookYawDeltaDegrees) && !float.IsInfinity(lookYawDeltaDegrees))
                m_Yaw = Repeat(m_Yaw + lookYawDeltaDegrees, 360f);
            if (!float.IsNaN(lookPitchDeltaDegrees) && !float.IsInfinity(lookPitchDeltaDegrees))
                m_Pitch = Clamp(m_Pitch - lookPitchDeltaDegrees, m_MinPitch, m_MaxPitch);

            ThreeCVector3 angOffset = m_AngularSpring.Step(dt);
            ThreeCVector3 posOffset = m_PositionSpring.Step(dt);

            float targetFov = m_BaseFov;
            if (isAiming)
            {
                targetFov = customAdsFov > 10f ? Clamp(customAdsFov, 10f, 150f) : m_DefaultAdsFov;
            }
            else if (isSprinting)
            {
                targetFov = Clamp(m_BaseFov * m_SprintFovMultiplier, 30f, 160f);
            }

            m_CurrentFov = SmoothDampScalar(m_CurrentFov, targetFov, ref m_FovVelocity, m_FovSmoothTime, dt);

            float effPitch = Clamp(m_Pitch + angOffset.X, m_MinPitch, m_MaxPitch);
            float effYaw = Repeat(m_Yaw + angOffset.Y, 360f);
            float effRoll = angOffset.Z;

            return new FirstPersonCameraState(m_Yaw, m_Pitch, effYaw, effPitch, effRoll, in posOffset, m_CurrentFov);
        }

        public void Reset()
        {
            m_AngularSpring.Reset();
            m_PositionSpring.Reset();
            m_CurrentFov = m_BaseFov;
            m_FovVelocity = 0f;
        }

        private static float SmoothDampScalar(float current, float target, ref float velocity, float smoothTime, float dt)
        {
            if (dt <= 0f) return current;
            float omega = 2f / Math.Max(0.0001f, smoothTime);
            float x = omega * dt;
            float exp = 1f / (1f + x + 0.48f * x * x + 0.235f * x * x * x);
            float change = current - target;
            float temp = (velocity + omega * change) * dt;
            velocity = (velocity - omega * temp) * exp;
            return target + (change + temp) * exp;
        }

        private static float Clamp(float v, float min, float max) => v < min ? min : (v > max ? max : v);

        private static float Repeat(float v, float len) => v - (float)Math.Floor(v / len) * len;
    }

    public readonly struct SpectatorCameraPose
    {
        public ThreeCVector3 Position { get; }
        public float Yaw { get; }
        public float Pitch { get; }
        public float FieldOfView { get; }

        public SpectatorCameraPose(in ThreeCVector3 position, float yaw, float pitch, float fov = 90f)
        {
            Position = position;
            Yaw = yaw;
            Pitch = pitch;
            FieldOfView = fov;
        }
    }

    /// <summary>
    /// 通用 6-DOF 自由飞行观战相机求解器（CAM01）。
    /// </summary>
    public sealed class SpectatorFreeFlyMotor
    {
        private readonly float m_BaseSpeed;
        private readonly float m_BoostMultiplier;
        private readonly float m_Acceleration;
        private readonly float m_Damping;

        private ThreeCVector3 m_Position;
        private ThreeCVector3 m_Velocity;
        private float m_Yaw;
        private float m_Pitch;

        public SpectatorCameraPose CurrentPose => new SpectatorCameraPose(in m_Position, m_Yaw, m_Pitch);

        public SpectatorFreeFlyMotor(
            float baseSpeed = 12f,
            float boostMultiplier = 2.5f,
            float acceleration = 40f,
            float damping = 12f)
        {
            m_BaseSpeed = Math.Max(0.1f, baseSpeed);
            m_BoostMultiplier = Math.Max(1f, boostMultiplier);
            m_Acceleration = Math.Max(1f, acceleration);
            m_Damping = Math.Max(0.1f, damping);
        }

        public void SetPose(in ThreeCVector3 position, float yawDegrees, float pitchDegrees)
        {
            m_Position = position;
            m_Yaw = yawDegrees - (float)Math.Floor(yawDegrees / 360f) * 360f;
            m_Pitch = Math.Max(-89f, Math.Min(89f, pitchDegrees));
            m_Velocity = default;
        }

        public SpectatorCameraPose Step(
            float moveRight,
            float moveForward,
            float moveUp,
            float lookYawDeltaDegrees,
            float lookPitchDeltaDegrees,
            bool boostHeld,
            float deltaSeconds)
        {
            if (deltaSeconds <= 0f || float.IsNaN(deltaSeconds) || float.IsInfinity(deltaSeconds))
                return CurrentPose;

            m_Yaw = (m_Yaw + lookYawDeltaDegrees) - (float)Math.Floor((m_Yaw + lookYawDeltaDegrees) / 360f) * 360f;
            m_Pitch = Math.Max(-89f, Math.Min(89f, m_Pitch - lookPitchDeltaDegrees));

            float yawRad = m_Yaw * ((float)Math.PI / 180f);
            float pitchRad = m_Pitch * ((float)Math.PI / 180f);

            float sinYaw = (float)Math.Sin(yawRad), cosYaw = (float)Math.Cos(yawRad);
            float sinPitch = (float)Math.Sin(pitchRad), cosPitch = (float)Math.Cos(pitchRad);

            // Unity 左手坐标系前向 (cosPitch*sinYaw, -sinPitch, cosPitch*cosYaw) 与右向 (cosYaw, 0, -sinYaw)
            float fwdX = cosPitch * sinYaw, fwdY = -sinPitch, fwdZ = cosPitch * cosYaw;
            float rightX = cosYaw, rightZ = -sinYaw;

            float wishX = rightX * moveRight + fwdX * moveForward;
            float wishY = fwdY * moveForward + moveUp;
            float wishZ = rightZ * moveRight + fwdZ * moveForward;

            float wishSq = wishX * wishX + wishY * wishY + wishZ * wishZ;
            if (wishSq > 1f)
            {
                float inv = 1f / (float)Math.Sqrt(wishSq);
                wishX *= inv; wishY *= inv; wishZ *= inv;
            }

            float maxSpd = boostHeld ? m_BaseSpeed * m_BoostMultiplier : m_BaseSpeed;
            float targetVx = wishX * maxSpd;
            float targetVy = wishY * maxSpd;
            float targetVz = wishZ * maxSpd;

            float blend = Math.Min(1f, (wishSq > 1e-4f ? m_Acceleration : m_Damping) * deltaSeconds);
            float vx = m_Velocity.X + (targetVx - m_Velocity.X) * blend;
            float vy = m_Velocity.Y + (targetVy - m_Velocity.Y) * blend;
            float vz = m_Velocity.Z + (targetVz - m_Velocity.Z) * blend;

            m_Velocity = new ThreeCVector3(vx, vy, vz);
            m_Position = new ThreeCVector3(
                m_Position.X + vx * deltaSeconds,
                m_Position.Y + vy * deltaSeconds,
                m_Position.Z + vz * deltaSeconds);

            return new SpectatorCameraPose(in m_Position, m_Yaw, m_Pitch);
        }
    }

    /// <summary>
    /// 固定观战机位轮播器（支持手动前后切换与定时自动轮播）。
    /// </summary>
    public sealed class SpectatorFixedPointCarousel
    {
        private readonly List<SpectatorCameraPose> m_Points = new List<SpectatorCameraPose>();
        private int m_CurrentIndex;
        private float m_AutoCycleSeconds;
        private float m_Timer;

        public int Count => m_Points.Count;
        public int CurrentIndex => m_Points.Count == 0 ? -1 : m_CurrentIndex;

        public float AutoCycleIntervalSeconds
        {
            get => m_AutoCycleSeconds;
            set => m_AutoCycleSeconds = Math.Max(0f, value);
        }

        public void SetPoints(IEnumerable<SpectatorCameraPose> points)
        {
            m_Points.Clear();
            if (points != null) m_Points.AddRange(points);
            m_CurrentIndex = 0;
            m_Timer = 0f;
        }

        public void AddPoint(in SpectatorCameraPose point) => m_Points.Add(point);

        public SpectatorCameraPose Next()
        {
            if (m_Points.Count == 0) return default;
            m_CurrentIndex = (m_CurrentIndex + 1) % m_Points.Count;
            m_Timer = 0f;
            return m_Points[m_CurrentIndex];
        }

        public SpectatorCameraPose Previous()
        {
            if (m_Points.Count == 0) return default;
            m_CurrentIndex = (m_CurrentIndex - 1 + m_Points.Count) % m_Points.Count;
            m_Timer = 0f;
            return m_Points[m_CurrentIndex];
        }

        public SpectatorCameraPose Step(float deltaSeconds)
        {
            if (m_Points.Count == 0) return default;
            if (m_AutoCycleSeconds > 0f && deltaSeconds > 0f)
            {
                m_Timer += deltaSeconds;
                if (m_Timer >= m_AutoCycleSeconds)
                {
                    m_Timer = 0f;
                    m_CurrentIndex = (m_CurrentIndex + 1) % m_Points.Count;
                }
            }
            return m_Points[m_CurrentIndex];
        }
    }
}
