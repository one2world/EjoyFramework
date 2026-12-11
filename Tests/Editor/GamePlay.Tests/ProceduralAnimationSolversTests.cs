//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Collections.Generic;
using EjoyFramework.GamePlay.Unity.Animation;
using EjoyFramework.GamePlay.Unity.Editor.Animation;
using NUnit.Framework;
using UnityEngine;

namespace EjoyFramework.GamePlay.Tests
{
    public sealed class ProceduralAnimationSolversTests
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

        private GameObject CreateTrackedRoot(string name)
        {
            var go = new GameObject(name);
            m_Cleanup.Add(go);
            return go;
        }

        private static Transform CreateBone(string name, Transform parent, Vector3 localPos)
        {
            var go = new GameObject(name);
            go.transform.SetParent(parent, false);
            go.transform.localPosition = localPos;
            go.transform.localRotation = Quaternion.identity;
            go.transform.localScale = Vector3.one;
            return go.transform;
        }

        [Test]
        public void ProceduralSkeletonDeformer_BindsFbxJsonAndSolvesUnclampedTwistFanAndTranslateScale()
        {
            Assert.IsTrue(ProceduralSkeletonFbxProperties.IsSupportedPropertyName("ejoy_skeletonDeformer", includeLegacyNames: false));
            Assert.IsFalse(ProceduralSkeletonFbxProperties.IsSupportedPropertyName("sampleGame_compData", includeLegacyNames: false),
                "FPSSample's property must not be claimed unless legacy aliases are explicitly enabled.");
            Assert.IsTrue(ProceduralSkeletonFbxProperties.IsSupportedPropertyName("sampleGame_compData", includeLegacyNames: true));
            Assert.IsFalse(ProceduralSkeletonFbxProperties.IsSupportedPropertyName("unrelated_prop", includeLegacyNames: true));

            var modelRoot = CreateTrackedRoot("HeroModel");
            var skeleton = CreateBone("Skeleton", modelRoot.transform, Vector3.zero);
            var upperArm = CreateBone("UpperArm", skeleton, new Vector3(0.2f, 1.4f, 0f));
            var upperTwist = CreateBone("UpperArm_Twist", upperArm, new Vector3(0f, 0.15f, 0f));
            var forearm = CreateBone("Forearm", upperArm, new Vector3(0f, 0.3f, 0f));
            var forearmTwist = CreateBone("Forearm_Twist", forearm, new Vector3(0f, 0.15f, 0f));
            var wrist = CreateBone("Wrist", forearm, new Vector3(0f, 0.3f, 0f));
            var elbowFan = CreateBone("Elbow_Fan", forearm, Vector3.zero);
            var pistonDriver = CreateBone("Piston_End", upperArm, new Vector3(0f, 0.4f, 0f));
            var muscleBone = CreateBone("Bicep_Muscle", upperArm, new Vector3(0f, 0.2f, 0.04f));

            const string fbxJson = @"{
                ""twistConfig"": [
                    {
                        ""driver"": ""Wrist"",
                        ""aimAxis"": ""Y"",
                        ""twistJoints"": [""UpperArm_Twist"", ""Forearm_Twist""],
                        ""twistFactors"": [-0.5, 0.5]
                    }
                ],
                ""fanConfig"": [
                    {
                        ""driverA"": ""UpperArm"",
                        ""driverB"": ""Forearm"",
                        ""driven"": ""Elbow_Fan"",
                        ""halfAngleBias"": 0.0,
                        ""volumeScaleFactor"": 0.4
                    }
                ],
                ""translateScaleConfig"": [
                    {
                        ""driver"": ""Piston_End"",
                        ""aimAxis"": ""Y"",
                        ""stretchBones"": [""Bicep_Muscle""],
                        ""stretchFactors"": [0.5],
                        ""scaleFactors"": [0.5]
                    }
                ]
            }";

            Assert.IsTrue(ProceduralSkeletonJsonBinder.TryBindFromJson(modelRoot, fbxJson, out var deformer));
            Assert.NotNull(deformer);
            Assert.AreEqual(1, deformer.TwistChains.Count);
            Assert.AreEqual(1, deformer.FanConstraints.Count);
            Assert.AreEqual(1, deformer.TranslateScaleChains.Count);
            Assert.AreSame(wrist, deformer.FindBone("Wrist"));

            // 1. Apply 80-deg axial Y twist combined with orthogonal X swing on Wrist (and negate quaternion to verify antipodal safety)
            Quaternion pureSwingX = Quaternion.AngleAxis(30f, Vector3.right);
            Quaternion twistY = Quaternion.AngleAxis(80f, Vector3.up);
            Quaternion combined = pureSwingX * twistY;
            wrist.localRotation = new Quaternion(-combined.x, -combined.y, -combined.z, -combined.w);

            // 2. Bend Forearm 90 deg around Z relative to UpperArm for Fan test
            forearm.localRotation = Quaternion.AngleAxis(90f, Vector3.forward);

            // 3. Stretch Piston_End from y=0.4 to y=0.6 (+0.2 offset, stretchRatio=1.5)
            pistonDriver.localPosition = new Vector3(0f, 0.6f, 0f);

            deformer.Evaluate();

            // Negative counter-twist (-0.5 * 80 = -40 deg) must NOT be clamped to 0!
            float upperTwistSigned = ProceduralSkeletonDeformer.DecomposeAxialTwistDegrees(
                Quaternion.identity, upperTwist.localRotation, SkeletonDeformAxis.Y);
            float forearmTwistSigned = ProceduralSkeletonDeformer.DecomposeAxialTwistDegrees(
                Quaternion.identity, forearmTwist.localRotation, SkeletonDeformAxis.Y);
            Assert.AreEqual(-40f, upperTwistSigned, 1.5f);
            Assert.AreEqual(40f, forearmTwistSigned, 1.5f);

            // Fan bone bisects UpperArm (0 deg) and Forearm (90 deg) -> 45 deg, with volume preservation bulge 1 + 0.4 * sin(45 deg)
            Assert.AreEqual(45f, Quaternion.Angle(upperArm.rotation, elbowFan.rotation), 0.1f);
            float expectedBulge = 1f + 0.4f * Mathf.Sin(45f * Mathf.Deg2Rad);
            Assert.AreEqual(expectedBulge, elbowFan.localScale.x, 1e-4f);

            // TranslateScale: y = 0.2 + 0.2 * 0.5 = 0.3; volumeScale = -0.5 * 1.5 + 1 + 0.5 = 0.75 on X and Z
            Assert.AreEqual(0.3f, muscleBone.localPosition.y, 1e-4f);
            Assert.AreEqual(0.75f, muscleBone.localScale.x, 1e-4f);
            Assert.AreEqual(1.0f, muscleBone.localScale.y, 1e-4f);
            Assert.AreEqual(0.75f, muscleBone.localScale.z, 1e-4f);

            // Restore bind pose resets all bones cleanly
            deformer.RestoreBindPoses();
            Assert.AreEqual(0.2f, muscleBone.localPosition.y, 1e-5f);
            Assert.AreEqual(Vector3.one, muscleBone.localScale);
            Assert.AreEqual(0f, Quaternion.Angle(Quaternion.identity, upperTwist.localRotation), 1e-4f);
        }

        [Test]
        public void TwoBoneIk_SolvesStraightLimbTowardPole_AndAppliesClavicleReachCompensation()
        {
            var rootGo = CreateTrackedRoot("IkTestRig");

            // 1. Completely straight vertical leg: Hip(0,2,0) -> Knee(0,1,0) -> Foot(0,0,0), pole forward (+Z)
            var hip = CreateBone("Hip", rootGo.transform, new Vector3(0f, 2f, 0f));
            var knee = CreateBone("Knee", hip, new Vector3(0f, -1f, 0f));
            var foot = CreateBone("Foot", knee, new Vector3(0f, -1f, 0f));

            Vector3 footGoal = new Vector3(0f, 0.6f, 0.2f);
            Quaternion footRotGoal = Quaternion.Euler(15f, 0f, 0f);
            Vector3 kneePole = new Vector3(0f, 1.2f, 2.0f);

            TwoBoneIkAndFootGroundingSolver.SolveTwoBoneIk(
                hip, knee, foot, footGoal, footRotGoal, 1f, 1f, kneePole, 1f);

            Assert.AreEqual(0f, Vector3.Distance(foot.position, footGoal), 1e-3f);
            Assert.AreEqual(1f, Vector3.Distance(hip.position, knee.position), 1e-4f);
            Assert.AreEqual(1f, Vector3.Distance(knee.position, foot.position), 1e-4f);
            Assert.Greater(knee.position.z, 0.35f, "Straight leg must bend forward toward knee pole (+Z).");
            Assert.AreEqual(0f, Quaternion.Angle(foot.rotation, footRotGoal), 1e-2f);

            // 2. Arm IK with Clavicle Reach Compensation
            var clavicle = CreateBone("Clavicle", rootGo.transform, new Vector3(-0.05f, 1.5f, 0f));
            var upperArm = CreateBone("UpperArm", clavicle, new Vector3(-0.15f, 0f, 0f));
            var forearm = CreateBone("Forearm", upperArm, new Vector3(-0.30f, 0f, 0f));
            var hand = CreateBone("Hand", forearm, new Vector3(-0.30f, 0f, 0f));

            Quaternion initialClavicleRot = clavicle.rotation;
            // Place off-hand rifle foregrip target across chest at distance 0.56m from shoulder (> 0.8 * 0.60m = 0.48m)
            Vector3 foregripPos = upperArm.position + new Vector3(0.25f, -0.05f, 0.50f);

            TwoBoneIkAndFootGroundingSolver.SolveTwoBoneIkWithClavicleReach(
                clavicle,
                upperArm,
                forearm,
                hand,
                foregripPos,
                Quaternion.identity,
                positionWeight: 1f,
                rotationWeight: 1f,
                clavicleEngageRatio: 0.8f,
                clavicleWeight: 0.75f,
                maxClavicleDegrees: 20f);

            float clavicleTurnDeg = Quaternion.Angle(initialClavicleRot, clavicle.rotation);
            Assert.Greater(clavicleTurnDeg, 1.0f, "Clavicle must pitch/yaw forward to assist extended reach.");
            Assert.LessOrEqual(clavicleTurnDeg, 20.1f, "Clavicle rotation must respect maxClavicleDegrees.");
            Assert.AreEqual(0f, Vector3.Distance(hand.position, foregripPos), 1e-3f);
        }

        [Test]
        public void TwoBoneIk_StraightTPoseArmWithoutPole_ReachesOffAxisAndOnAxisTargets()
        {
            var rootGo = CreateTrackedRoot("TPoseArmRig");
            var upperArm = CreateBone("UpperArm", rootGo.transform, new Vector3(-0.2f, 1.5f, 0f));
            var forearm = CreateBone("Forearm", upperArm, new Vector3(-0.30f, 0f, 0f));
            var hand = CreateBone("Hand", forearm, new Vector3(-0.30f, 0f, 0f));

            // Off-axis target with no pole: bend plane must come from the target direction.
            Vector3 offAxis = upperArm.position + new Vector3(-0.30f, -0.10f, 0.35f);
            TwoBoneIkAndFootGroundingSolver.SolveTwoBoneIk(upperArm, forearm, hand, offAxis, hand.rotation, 1f, 0f, null, 0f);
            Assert.AreEqual(0f, Vector3.Distance(hand.position, offAxis), 1e-3f);

            // Reset to a straight T-pose and pull the target straight in along the limb axis (fully colinear).
            upperArm.localRotation = Quaternion.identity;
            forearm.localRotation = Quaternion.identity;
            Vector3 onAxis = upperArm.position + new Vector3(-0.40f, 0f, 0f);
            TwoBoneIkAndFootGroundingSolver.SolveTwoBoneIk(upperArm, forearm, hand, onAxis, hand.rotation, 1f, 0f, null, 0f);
            Assert.AreEqual(0f, Vector3.Distance(hand.position, onAxis), 1e-3f);
            Assert.Greater(Vector3.Distance(forearm.position, upperArm.position + new Vector3(-0.30f, 0f, 0f)), 0.05f,
                "Elbow must actually bend out of the limb axis.");
        }

        [Test]
        public void FootGroundingAndLandingSquash_AdaptsToUnevenStairsAndAbsorbsLandingImpact()
        {
            var charRoot = CreateTrackedRoot("CharacterGroundingRig");
            var pelvis = CreateBone("Pelvis", charRoot.transform, new Vector3(0f, 1.0f, 0f));

            var lThigh = CreateBone("L_Thigh", pelvis, new Vector3(-0.2f, 0f, 0f));
            var lCalf = CreateBone("L_Calf", lThigh, new Vector3(0f, -0.5f, 0.02f));
            var lFoot = CreateBone("L_Foot", lCalf, new Vector3(0f, -0.5f, -0.02f));

            var rThigh = CreateBone("R_Thigh", pelvis, new Vector3(0.2f, 0f, 0f));
            var rCalf = CreateBone("R_Calf", rThigh, new Vector3(0f, -0.5f, 0.02f));
            var rFoot = CreateBone("R_Foot", rCalf, new Vector3(0f, -0.5f, -0.02f));

            var solver = charRoot.AddComponent<TwoBoneIkAndFootGroundingSolver>();
            solver.SolveInLateUpdate = false;
            solver.ConfigureLegRig(charRoot.transform, pelvis, lThigh, lCalf, lFoot, rThigh, rCalf, rFoot);

            // Simulate uneven terrain: left foot step +0.15m, right foot step -0.12m with sloped normal
            Vector3 slopedNormal = Quaternion.Euler(18f, 0f, 0f) * Vector3.up;
            solver.RaycastOverride = (Vector3 origin, Vector3 dir, float maxDist, int mask, out Vector3 hitPt, out Vector3 hitNrm) =>
            {
                if (origin.x < 0f)
                {
                    hitPt = new Vector3(origin.x, 0.15f, origin.z);
                    hitNrm = Vector3.up;
                }
                else
                {
                    hitPt = new Vector3(origin.x, -0.12f, origin.z);
                    hitNrm = slopedNormal;
                }
                return true;
            };

            for (int step = 0; step < 30; step++)
            {
                // Reset pre-IK animated pose before each Solve (simulating Animator/PlayableGraph evaluation)
                ResetStandingLegPose(pelvis, lThigh, lCalf, lFoot, rThigh, rCalf, rFoot);
                solver.Solve(isGrounded: true, verticalVelocity: 0f, deltaTime: 0.02f);
            }

            Assert.AreEqual(0.15f, solver.LeftFootOffsetY, 0.01f);
            Assert.AreEqual(-0.12f, solver.RightFootOffsetY, 0.01f);
            Assert.AreEqual(-0.12f, solver.CurrentPelvisSinkY, 0.01f, "Pelvis must sink to match lower foot (-0.12m).");
            Assert.AreEqual(0.15f, lFoot.position.y, 0.01f);
            Assert.AreEqual(-0.12f, rFoot.position.y, 0.01f);

            // Now test airborne -> hard landing (-7.5 m/s) on flat floor (y = 0)
            solver.RaycastOverride = (Vector3 origin, Vector3 dir, float maxDist, int mask, out Vector3 hitPt, out Vector3 hitNrm) =>
            {
                hitPt = new Vector3(origin.x, 0f, origin.z);
                hitNrm = Vector3.up;
                return true;
            };

            ResetStandingLegPose(pelvis, lThigh, lCalf, lFoot, rThigh, rCalf, rFoot);
            solver.Solve(isGrounded: false, verticalVelocity: -7.5f, deltaTime: 0.05f);

            // Touchdown frame + 3 compression frames
            float peakSquash = 0f;
            for (int i = 0; i < 4; i++)
            {
                ResetStandingLegPose(pelvis, lThigh, lCalf, lFoot, rThigh, rCalf, rFoot);
                solver.Solve(isGrounded: true, verticalVelocity: i == 0 ? -7.5f : 0f, deltaTime: 0.02f);
                if (solver.CurrentLandingSquashY < peakSquash)
                {
                    peakSquash = solver.CurrentLandingSquashY;
                }
            }

            Assert.Less(peakSquash, -0.05f, "Hard landing must compress pelvis downward for knee-squash absorption.");
            Assert.AreEqual(0f, lFoot.position.y, 0.015f, "Feet must stay planted on floor during landing knee squash.");
            Assert.Greater(lCalf.position.z, 0.10f, "Knees must flex forward during landing squash.");

            // Recover back to neutral standing height
            for (int i = 0; i < 60; i++)
            {
                ResetStandingLegPose(pelvis, lThigh, lCalf, lFoot, rThigh, rCalf, rFoot);
                solver.Solve(isGrounded: true, verticalVelocity: 0f, deltaTime: 0.03f);
            }
            Assert.AreEqual(0f, solver.CurrentLandingSquashY, 0.005f);
        }

        [Test]
        public void TurnBankingFilter_IgnoresInPlaceSpin_LeansIntoRunningCurve_AndRecoversSmoothly()
        {
            var rootGo = CreateTrackedRoot("TurnBankingRig");
            var pelvis = CreateBone("Pelvis", rootGo.transform, new Vector3(0f, 1f, 0f));
            var spine = CreateBone("Spine", pelvis, new Vector3(0f, 0.3f, 0f));
            var head = CreateBone("Head", spine, new Vector3(0f, 0.4f, 0f));

            var filter = rootGo.AddComponent<TurnBankingFilter>();
            filter.ConfigureBones(pelvis, new[] { spine }, new[] { head }, restoreBindPoseBeforeApply: true);

            // 1. Turning in place (speed = 0) must produce zero banking
            for (int i = 0; i < 10; i++)
            {
                float bank = filter.EvaluateWithAngularVelocity(0f, yawRateDegPerSec: 180f, isGrounded: true, deltaTime: 0.02f);
                Assert.AreEqual(0f, bank, 1e-5f);
            }

            // 2. Running forward along a clockwise right-hand curve (5.5 m/s, +150 deg/s)
            float currentYaw = 0f;
            for (int i = 0; i < 20; i++)
            {
                currentYaw += 150f * 0.02f;
                Vector3 vel = Quaternion.Euler(0f, currentYaw, 0f) * Vector3.forward * 5.5f;
                filter.Evaluate(vel, currentYaw, isGrounded: true, deltaTime: 0.02f);
            }

            Assert.Less(filter.BankAmount, -0.3f, "Right-hand running curve must produce negative BankAmount (rightward lean).");
            Assert.Less(filter.CurrentLeanEulerDegrees.z, -4f);
            Assert.AreNotEqual(Quaternion.identity, pelvis.localRotation);
            Assert.AreNotEqual(Quaternion.identity, spine.localRotation);
            Assert.AreNotEqual(Quaternion.identity, head.localRotation);

            // 3. Airborne / straight recovery returns smoothly to zero bank and restores bind rotations
            for (int i = 0; i < 60; i++)
            {
                filter.Evaluate(Vector3.forward * 5.5f, currentYaw, isGrounded: false, deltaTime: 0.03f);
            }
            Assert.AreEqual(0f, filter.BankAmount, 0.005f);
        }

        [Test]
        public void TurnBankingFilter_UnanimatedBonesDoNotAccumulateLean_AndAnimatedBaseIsPreserved()
        {
            var rootGo = CreateTrackedRoot("BankingDriftRig");
            var pelvis = CreateBone("Pelvis", rootGo.transform, new Vector3(0f, 1f, 0f));
            var filter = rootGo.AddComponent<TurnBankingFilter>();
            filter.ConfigureBones(pelvis, restoreBindPoseBeforeApply: false);

            filter.ApplyBankToBones(-0.5f);
            Quaternion afterFirst = pelvis.localRotation;
            Vector3 posAfterFirst = pelvis.localPosition;
            for (int i = 0; i < 50; i++) filter.ApplyBankToBones(-0.5f);
            Assert.AreEqual(0f, Quaternion.Angle(afterFirst, pelvis.localRotation), 1e-3f, "Constant bank must not accumulate on unanimated bones.");
            Assert.AreEqual(0f, Vector3.Distance(posAfterFirst, pelvis.localPosition), 1e-5f);

            filter.ApplyBankToBones(0f);
            Assert.AreEqual(0f, Quaternion.Angle(Quaternion.identity, pelvis.localRotation), 1e-3f, "Zero bank must remove the previous lean.");
            Assert.AreEqual(0f, Vector3.Distance(new Vector3(0f, 1f, 0f), pelvis.localPosition), 1e-5f);

            // Simulate an Animator writing a new base pose: the lean must be applied on top of it, not undone into it.
            filter.ApplyBankToBones(-0.5f);
            Quaternion animatedBase = Quaternion.Euler(0f, 30f, 0f);
            pelvis.localRotation = animatedBase;
            filter.ApplyBankToBones(-0.5f);
            float expectedLean = Mathf.Abs(TurnBankingSettings.Default.RotationDegreesPerUnit.z * 0.5f);
            Assert.AreEqual(expectedLean, Quaternion.Angle(animatedBase, pelvis.localRotation), 0.05f);
        }

        private static void ResetStandingLegPose(
            Transform pelvis,
            Transform lThigh,
            Transform lCalf,
            Transform lFoot,
            Transform rThigh,
            Transform rCalf,
            Transform rFoot)
        {
            pelvis.localPosition = new Vector3(0f, 1.0f, 0f);
            pelvis.localRotation = Quaternion.identity;

            lThigh.localPosition = new Vector3(-0.2f, 0f, 0f);
            lThigh.localRotation = Quaternion.identity;
            lCalf.localPosition = new Vector3(0f, -0.5f, 0.02f);
            lCalf.localRotation = Quaternion.identity;
            lFoot.localPosition = new Vector3(0f, -0.5f, -0.02f);
            lFoot.localRotation = Quaternion.identity;

            rThigh.localPosition = new Vector3(0.2f, 0f, 0f);
            rThigh.localRotation = Quaternion.identity;
            rCalf.localPosition = new Vector3(0f, -0.5f, 0.02f);
            rCalf.localRotation = Quaternion.identity;
            rFoot.localPosition = new Vector3(0f, -0.5f, -0.02f);
            rFoot.localRotation = Quaternion.identity;
        }
    }
}
