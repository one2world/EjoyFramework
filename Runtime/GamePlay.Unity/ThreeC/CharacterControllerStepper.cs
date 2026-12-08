using System;
using EjoyFramework.GamePlay.Unity.Combat;
using UnityEngine;

namespace EjoyFramework.GamePlay.Unity.ThreeC
{
    /// <summary>Explicit-clock CharacterController adapter for tick simulation and correction replay.
    /// Does not own the controller or rewind other physics objects. Replay must restore the collision
    /// world separately; Unity physics is not claimed to be bitwise deterministic across machines.</summary>
    public sealed class CharacterControllerStepper
    {
        private readonly CharacterController m_Controller;
        public CharacterControllerStepper(CharacterController controller)
        {
            m_Controller = controller != null ? controller : throw new ArgumentNullException(nameof(controller));
        }

        public CharacterControllerStep Move(Vector3 start, Vector3 displacement, float deltaSeconds)
        {
            return MoveWithPlatform(start, displacement, Vector3.zero, deltaSeconds);
        }

        /// <summary>
        /// 带运动学移动平台位移继承的角色步进（COM05）：
        /// 先叠加脚下平台的本帧世界位移 <paramref name="platformDisplacement"/> 与角色自身局部步进 <paramref name="localDisplacement"/>，
        /// 输出的 <see cref="CharacterControllerStep.Velocity"/> 保持相对于支撑面的角色自身速度，避免离开平台或预测和解时叠加虚假惯性。
        /// </summary>
        public CharacterControllerStep MoveWithPlatform(
            Vector3 start,
            Vector3 localDisplacement,
            Vector3 platformDisplacement,
            float deltaSeconds)
        {
            Validate(start, nameof(start));
            Validate(localDisplacement, nameof(localDisplacement));
            Validate(platformDisplacement, nameof(platformDisplacement));
            if (float.IsNaN(deltaSeconds) || float.IsInfinity(deltaSeconds) || deltaSeconds <= 0)
                throw new ArgumentOutOfRangeException(nameof(deltaSeconds));
            RequireActive();

            var current = m_Controller.transform.position;
            if (current.x != start.x || current.y != start.y || current.z != start.z) RestorePosition(start);

            CollisionFlags flags = CollisionFlags.None;
            if (platformDisplacement.sqrMagnitude > 0f)
            {
                flags |= m_Controller.Move(platformDisplacement);
            }
            Vector3 afterPlatform = m_Controller.transform.position;
            flags |= m_Controller.Move(localDisplacement);
            Vector3 finalPos = m_Controller.transform.position;
            Vector3 relativeVelocity = (finalPos - afterPlatform) / deltaSeconds;
            return new CharacterControllerStep(finalPos, relativeVelocity, flags, finalPos - afterPlatform == Vector3.zero ? Vector3.zero : (afterPlatform - start));
        }

        /// <summary>
        /// 探测角色脚下支撑碰撞体是否挂载 <see cref="KinematicMoverComponent"/>，并计算接触点的平台继承位移与偏航角增量。
        /// </summary>
        public bool TrySampleGroundPlatform(
            PhysicsScene scene,
            int layerMask,
            float probeDistance,
            out Vector3 platformDisplacement,
            out float platformYawDeltaDegrees,
            out KinematicMoverComponent mover)
        {
            platformDisplacement = Vector3.zero;
            platformYawDeltaDegrees = 0f;
            mover = null;
            if (!scene.IsValid() || m_Controller == null || layerMask == 0 || probeDistance <= 0f)
                return false;

            Transform t = m_Controller.transform;
            float radius = Mathf.Max(0.02f, m_Controller.radius * 0.9f);
            float halfHeight = Mathf.Max(radius, m_Controller.height * 0.5f);
            Vector3 centerWorld = t.TransformPoint(m_Controller.center);
            Vector3 bottomSphere = centerWorld + Vector3.down * Mathf.Max(0f, halfHeight - radius - 0.05f);

            if (!scene.SphereCast(bottomSphere, radius, Vector3.down, out RaycastHit hit, probeDistance + 0.06f, layerMask, QueryTriggerInteraction.Ignore))
                return false;

            mover = hit.collider != null ? hit.collider.GetComponentInParent<KinematicMoverComponent>() : null;
            if (mover == null || !mover.isActiveAndEnabled)
            {
                mover = null;
                return false;
            }

            platformDisplacement = mover.ComputePointDisplacement(hit.point);
            platformYawDeltaDegrees = mover.ComputeYawDeltaDegrees();
            return true;
        }

        public void RestorePosition(Vector3 position)
        {
            Validate(position, nameof(position)); RequireActive();
            m_Controller.enabled = false;
            try { m_Controller.transform.position = position; }
            finally { m_Controller.enabled = true; }
            Physics.SyncTransforms();
        }

        private void RequireActive()
        {
            if (m_Controller == null || !m_Controller.enabled || !m_Controller.gameObject.activeInHierarchy)
                throw new InvalidOperationException("An active enabled CharacterController is required.");
        }
        private static void Validate(Vector3 value, string name)
        {
            if (float.IsNaN(value.x) || float.IsInfinity(value.x) || float.IsNaN(value.y) ||
                float.IsInfinity(value.y) || float.IsNaN(value.z) || float.IsInfinity(value.z))
                throw new ArgumentOutOfRangeException(name);
        }
    }

    public readonly struct CharacterControllerStep
    {
        public CharacterControllerStep(Vector3 position, Vector3 velocity, CollisionFlags collisions, Vector3 platformDisplacement = default)
        {
            Position = position; Velocity = velocity; Collisions = collisions; PlatformDisplacement = platformDisplacement;
        }
        public Vector3 Position { get; }
        public Vector3 Velocity { get; }
        public Vector3 PlatformDisplacement { get; }
        public CollisionFlags Collisions { get; }
        public bool IsGrounded => (Collisions & CollisionFlags.Below) != 0;
        public bool HitCeiling => (Collisions & CollisionFlags.Above) != 0;
    }
}
