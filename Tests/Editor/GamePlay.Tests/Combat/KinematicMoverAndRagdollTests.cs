//------------------------------------------------------------
// EjoyGame Framework — GamePlay Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using EjoyFramework.Core.ObjectPool;
using EjoyFramework.GamePlay.Combat;
using EjoyFramework.GamePlay.Unity.Combat;
using NUnit.Framework;
using UnityEngine;
using V3 = System.Numerics.Vector3;

namespace EjoyFramework.GamePlay.Tests.Combat
{
    [TestFixture]
    public sealed class KinematicMoverAndRagdollTests
    {
        [Test]
        public void KinematicMover_CapturesHistoricalOcclusion_AndComputesRigidPointDisplacement()
        {
            var go = new GameObject("ElevatorMover");
            try
            {
                var box = go.AddComponent<BoxCollider>();
                box.size = new Vector3(4f, 0.5f, 4f);
                var mover = go.AddComponent<KinematicMoverComponent>();
                mover.OwnerId = 5001UL;
                mover.Generation = 1u;
                mover.CategoryMask = 1u << 2;
                mover.CacheColliders();

                mover.ApplyKinematicPose(new Vector3(0f, 0f, 5f), Quaternion.identity);
                var world = new HistoricalHitWorld(historyTicks: 8, maxColliders: 16);
                world.Reset(1UL);

                var capturer = new KinematicMoverHistoricalCapture(maxFrameColliders: 16);
                Assert.IsTrue(capturer.RegisterMover(mover));
                Assert.AreEqual(1, capturer.CaptureWorldTick(world, tick: 1));

                // Move platform up to y=10 on tick 2
                mover.ApplyKinematicPose(new Vector3(0f, 10f, 5f), Quaternion.Euler(0f, 90f, 0f));
                Assert.AreEqual(1, capturer.CaptureWorldTick(world, tick: 2));

                // Historical rewind sweep at tick=1 hits platform at y=0, z=5
                var s1 = world.Sweep(1UL, 1u, new V3(0f, 0f, 0f), new V3(0f, 0f, 1f), 20f, 0f, 1u << 2, 0UL, out var hit1);
                Assert.AreEqual(HistoricalQueryStatus.Hit, s1);
                Assert.AreEqual(5001UL, hit1.Collider.Owner);

                // Same ray at tick=2 misses y=0 because mover rose to y=10
                var s2 = world.Sweep(1UL, 2u, new V3(0f, 0f, 0f), new V3(0f, 0f, 1f), 20f, 0f, 1u << 2, 0UL, out _);
                Assert.AreEqual(HistoricalQueryStatus.Miss, s2);

                // Point displacement includes translation (0, +10, 0) + 90 deg yaw rotation around (0, y, 5)
                Vector3 disp = mover.ComputePointDisplacement(new Vector3(1f, 0f, 5f));
                Assert.AreEqual(-1f, disp.x, 1e-4f);
                Assert.AreEqual(10f, disp.y, 1e-4f);
                Assert.AreEqual(-1f, disp.z, 1e-4f);
                Assert.AreEqual(90f, mover.ComputeYawDeltaDegrees(), 1e-3f);
            }
            finally
            {
                Object.DestroyImmediate(go);
            }
        }

        [Test]
        public void PooledRagdoll_TransitionsPoseSampledToActive_AndRecyclesIntoObjectPool()
        {
            var srcRoot = new GameObject("SourceCharacter");
            var srcSpine = new GameObject("Spine");
            srcSpine.transform.SetParent(srcRoot.transform, false);
            srcRoot.transform.SetPositionAndRotation(new Vector3(3f, 1f, -2f), Quaternion.Euler(0f, 45f, 0f));
            srcSpine.transform.localPosition = new Vector3(0f, 1.2f, 0f);
            srcSpine.transform.localRotation = Quaternion.Euler(15f, 0f, -10f);

            var ragRoot = new GameObject("RagdollInstance");
            var ragSpine = new GameObject("Spine");
            ragSpine.transform.SetParent(ragRoot.transform, false);
            var rb = ragSpine.AddComponent<Rigidbody>();
            ragSpine.AddComponent<CapsuleCollider>();
            var ragdoll = ragRoot.AddComponent<PooledRagdollComponent>();

            IObjectPoolManager poolMgr = new ObjectPoolManager();
            var pool = poolMgr.CreateSingleSpawnObjectPool<RagdollPoolObject>("Ragdolls", 60f, 16, 60f, 0);
            ragdoll.BindPool(pool);
            pool.Register(RagdollPoolObject.Create("Ragdoll_0", ragdoll), spawned: true);

            try
            {
                ragdoll.EnsureInitialized();
                Assert.AreEqual(RagdollState.Inactive, ragdoll.State);
                Assert.IsTrue(rb.isKinematic);

                int matched = ragdoll.SamplePoseFrom(srcRoot.transform);
                Assert.GreaterOrEqual(matched, 2);
                Assert.AreEqual(RagdollState.PoseSampled, ragdoll.State);
                Assert.AreEqual(srcSpine.transform.localPosition, ragSpine.transform.localPosition);
                Assert.Less(Quaternion.Angle(srcSpine.transform.localRotation, ragSpine.transform.localRotation), 0.01f);

                ragdoll.ActivatePhysics(new Vector3(2f, 0f, 0f));
                Assert.AreEqual(RagdollState.Active, ragdoll.State);
                Assert.IsFalse(rb.isKinematic);
                Assert.IsTrue(ragdoll.ApplyHitImpulse("Spine", new Vector3(0f, 5f, 10f), ragSpine.transform.position));

                ragdoll.Recycle();
                Assert.AreEqual(RagdollState.Inactive, ragdoll.State);
                Assert.IsTrue(rb.isKinematic);
                Assert.IsFalse(ragRoot.activeSelf);
            }
            finally
            {
                ((EjoyFramework.Core.FrameworkModule)poolMgr).Shutdown();
                Object.DestroyImmediate(srcRoot);
                if (ragRoot != null) Object.DestroyImmediate(ragRoot);
            }
        }
    }
}
