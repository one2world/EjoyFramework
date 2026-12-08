//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Collections.Generic;
using EjoyFramework.GamePlay.Unity.Animation;
using NUnit.Framework;
using UnityEngine;

namespace EjoyFramework.GamePlay.Tests
{
    public sealed class DeterministicCharacterPoseSamplerTests
    {
        private readonly List<Object> m_Cleanup = new List<Object>();

        [TearDown]
        public void TearDown()
        {
            for (int i = m_Cleanup.Count - 1; i >= 0; i--)
            {
                if (m_Cleanup[i] != null)
                {
                    Object.DestroyImmediate(m_Cleanup[i]);
                }
            }
            m_Cleanup.Clear();
        }

        [Test]
        public void ComputeDirectionalWeights8_Interpolates8Way_AndDegradesCleanlyTo4Way()
        {
            var weights = new float[8];

            // Full 8-way at +22.5 deg -> 0.5 N + 0.5 NE
            DeterministicCharacterPoseSampler.ComputeDirectionalWeights8(
                22.5f, true, true, true, true, true, true, true, weights);
            Assert.AreEqual(0.5f, weights[(int)MoveDirection8.N], 1e-4f);
            Assert.AreEqual(0.5f, weights[(int)MoveDirection8.NE], 1e-4f);

            // 4-way fallback (no diagonals) at +45 deg -> 0.5 N + 0.5 E
            DeterministicCharacterPoseSampler.ComputeDirectionalWeights8(
                45f, false, true, false, true, false, true, false, weights);
            Assert.AreEqual(0.5f, weights[(int)MoveDirection8.N], 1e-4f);
            Assert.AreEqual(0f, weights[(int)MoveDirection8.NE], 1e-4f);
            Assert.AreEqual(0.5f, weights[(int)MoveDirection8.E], 1e-4f);

            // 4-way fallback at -135 deg (SW) -> 0.5 S + 0.5 W
            DeterministicCharacterPoseSampler.ComputeDirectionalWeights8(
                -135f, false, true, false, true, false, true, false, weights);
            Assert.AreEqual(0.5f, weights[(int)MoveDirection8.S], 1e-4f);
            Assert.AreEqual(0.5f, weights[(int)MoveDirection8.W], 1e-4f);
        }

        [Test]
        public void EvaluatePose_BlendsMultiLayerPlayableGraphAndProducesBitExactHistoricalRewind()
        {
            var root = new GameObject("TestCharacterRig");
            m_Cleanup.Add(root);
            var legs = new GameObject("Legs").transform;
            legs.SetParent(root.transform, false);
            var spine = new GameObject("Spine").transform;
            spine.SetParent(root.transform, false);
            var arms = new GameObject("Arms").transform;
            arms.SetParent(spine, false);

            var animator = root.AddComponent<Animator>();

            var idleClip = CreatePositionXClip("Idle", "Legs", 0f, 0f, 1f);
            var moveNClip = CreatePositionXClip("MoveN", "Legs", 0f, 2f, 1f);
            var moveEClip = CreatePositionXClip("MoveE", "Legs", 0f, 4f, 1f);
            var moveSClip = CreatePositionXClip("MoveS", "Legs", 0f, -2f, 1f);
            var moveWClip = CreatePositionXClip("MoveW", "Legs", 0f, -4f, 1f);
            var reloadClip = CreatePositionYClip("ReloadUpper", "Spine/Arms", 0f, 3f, 1f);

            var upperMask = new AvatarMask();
            m_Cleanup.Add(upperMask);
            upperMask.AddTransformPath(root.transform, recursive: true);
            for (int i = 0; i < upperMask.transformCount; i++)
            {
                string path = upperMask.GetTransformPath(i);
                bool isUpper = path.Contains("Arms");
                upperMask.SetTransformActive(i, isUpper);
            }

            var clipSet = CharacterLocomotionClipSet.From4Way(idleClip, moveNClip, moveEClip, moveSClip, moveWClip);
            clipSet.UpperBodyMask = upperMask;

            var sampler = root.AddComponent<DeterministicCharacterPoseSampler>();
            sampler.Initialize(animator, in clipSet);
            sampler.ConfigureProceduralAimSpine(new[] { spine }, minPitchDeg: -40f, maxPitchDeg: 40f, localPitchAxis: Vector3.right);
            sampler.RegisterUpperBodyAction(actionId: 10, clip: reloadClip, loop: false);

            // Pose A (tick 100): strafe NE (45 deg -> 0.5 MoveN + 0.5 MoveE) at t=0.5s, pitch up (0.75 -> +20 deg), reload at t=0.5s
            var poseTick100 = new CharacterPoseInput
            {
                LocomotionPhase = CharacterLocomotionPhase.Move,
                LocalMoveAngleDeg = 45f,
                MoveSpeed01 = 1f,
                AimPitch01 = 0.75f,
                PhaseElapsedSec = 0.5f,
                UpperBodyActionId = 10,
                UpperBodyElapsedSec = 0.5f,
            };

            sampler.EvaluatePose(in poseTick100);
            Vector3 legsTick100 = legs.localPosition;
            Quaternion spineTick100 = spine.localRotation;
            Vector3 armsTick100 = arms.localPosition;

            // MoveN(0.5)=1.0, MoveE(0.5)=2.0 -> 0.5*1 + 0.5*2 = 1.5 on Legs.x (unmasked by upper-body reload!)
            Assert.AreEqual(1.5f, legsTick100.x, 0.02f);
            // ReloadUpper(0.5)=1.5 on Arms.y
            Assert.AreEqual(1.5f, armsTick100.y, 0.02f);
            // Spine pitched +20 deg around local X
            Assert.AreEqual(20f, Quaternion.Angle(Quaternion.identity, spineTick100), 0.1f);

            // Pose B (rewound tick 42): Idle, pitch down (0.0 -> -40 deg), no upper-body action
            var poseTick42 = new CharacterPoseInput
            {
                LocomotionPhase = CharacterLocomotionPhase.Idle,
                MoveSpeed01 = 0f,
                AimPitch01 = 0f,
                PhaseElapsedSec = 0.2f,
                UpperBodyActionId = 0,
            };
            sampler.EvaluatePose(in poseTick42);
            Assert.AreEqual(0f, legs.localPosition.x, 0.01f);
            Assert.AreEqual(40f, Quaternion.Angle(Quaternion.identity, spine.localRotation), 0.1f);

            // Re-evaluating tick 100 after arbitrary historical rewind must yield bit-exact bone transforms (zero state drift)
            sampler.EvaluatePose(in poseTick100);
            Assert.AreEqual(legsTick100.x, legs.localPosition.x, 1e-6f);
            Assert.AreEqual(armsTick100.y, arms.localPosition.y, 1e-6f);
            Assert.AreEqual(0f, Quaternion.Angle(spineTick100, spine.localRotation), 1e-5f);
        }

        private AnimationClip CreatePositionXClip(string name, string relativePath, float v0, float v1, float duration)
        {
            var clip = new AnimationClip { name = name };
            clip.SetCurve(relativePath, typeof(Transform), "localPosition.x", AnimationCurve.Linear(0f, v0, duration, v1));
            clip.SetCurve(relativePath, typeof(Transform), "localPosition.y", AnimationCurve.Constant(0f, duration, 0f));
            clip.SetCurve(relativePath, typeof(Transform), "localPosition.z", AnimationCurve.Constant(0f, duration, 0f));
            m_Cleanup.Add(clip);
            return clip;
        }

        private AnimationClip CreatePositionYClip(string name, string relativePath, float v0, float v1, float duration)
        {
            var clip = new AnimationClip { name = name };
            clip.SetCurve(relativePath, typeof(Transform), "localPosition.x", AnimationCurve.Constant(0f, duration, 0f));
            clip.SetCurve(relativePath, typeof(Transform), "localPosition.y", AnimationCurve.Linear(0f, v0, duration, v1));
            clip.SetCurve(relativePath, typeof(Transform), "localPosition.z", AnimationCurve.Constant(0f, duration, 0f));
            m_Cleanup.Add(clip);
            return clip;
        }
    }
}
