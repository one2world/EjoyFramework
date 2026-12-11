//------------------------------------------------------------
// EjoyGame Framework — GamePlay.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.Core;
using EjoyFramework.Core.ObjectPool;
using UnityEngine;

namespace EjoyFramework.GamePlay.Unity.Combat
{
    public enum RagdollState : byte
    {
        Inactive = 0,
        PoseSampled = 1,
        Active = 2,
    }

    /// <summary>
    /// 通用骨骼姿态传递与池化物理布娃娃组件（对齐 COM06）：
    /// <list type="bullet">
    /// <item>预缓存骨骼相对路径与刚体/碰撞体表，零运行时反射/GetComponents GC；</item>
    /// <item>从源角色 <see cref="Animator"/> 或骨骼根 <see cref="Transform"/> 采样骨骼姿态（<c>Inactive -&gt; PoseSampled</c>）；</item>
    /// <item>开启物理并继承速度（<c>PoseSampled -&gt; Active</c>），支持按骨骼名、刚体或世界最近受击点施加受击冲量；</item>
    /// <item>回收时清零所有刚体线速度/角速度、切回运动学静默态并归还 <see cref="IObjectPool{RagdollPoolObject}"/>。</item>
    /// </list>
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/GamePlay/Combat/Pooled Ragdoll")]
    public sealed class PooledRagdollComponent : MonoBehaviour
    {
        [SerializeField] private Transform m_PelvisOrRootBone = null;
        [SerializeField] private float m_AutoRecycleSeconds = 0f;

        private readonly Dictionary<string, Transform> m_BonesByRelativePath = new Dictionary<string, Transform>(StringComparer.Ordinal);
        private readonly Dictionary<string, Rigidbody> m_BodiesByBoneName = new Dictionary<string, Rigidbody>(StringComparer.Ordinal);
        private Rigidbody[] m_Rigidbodies = Array.Empty<Rigidbody>();
        private Collider[] m_Colliders = Array.Empty<Collider>();
        private IObjectPool<RagdollPoolObject> m_BoundPool;
        private float m_ActiveElapsed;
        private bool m_Initialized;

        public RagdollState State { get; private set; } = RagdollState.Inactive;
        public int RigidbodyCount => m_Rigidbodies.Length;
        public int BoneCount => m_BonesByRelativePath.Count;

        public float AutoRecycleSeconds
        {
            get => m_AutoRecycleSeconds;
            set => m_AutoRecycleSeconds = Mathf.Max(0f, value);
        }

        private void Awake()
        {
            EnsureInitialized();
        }

        private void Update()
        {
            if (State != RagdollState.Active || m_AutoRecycleSeconds <= 0f) return;
            m_ActiveElapsed += Time.deltaTime;
            if (m_ActiveElapsed >= m_AutoRecycleSeconds)
            {
                Recycle();
            }
        }

        public void EnsureInitialized()
        {
            if (m_Initialized) return;
            m_Initialized = true;

            Transform boneRoot = m_PelvisOrRootBone != null ? m_PelvisOrRootBone : transform;
            m_BonesByRelativePath.Clear();
            m_BodiesByBoneName.Clear();

            var allTransforms = boneRoot.GetComponentsInChildren<Transform>(includeInactive: true);
            for (int i = 0; i < allTransforms.Length; i++)
            {
                Transform t = allTransforms[i];
                string relPath = BuildRelativePath(boneRoot, t);
                m_BonesByRelativePath[relPath] = t;
            }

            m_Rigidbodies = GetComponentsInChildren<Rigidbody>(includeInactive: true);
            m_Colliders = GetComponentsInChildren<Collider>(includeInactive: true);
            for (int i = 0; i < m_Rigidbodies.Length; i++)
            {
                var rb = m_Rigidbodies[i];
                if (rb != null && !m_BodiesByBoneName.ContainsKey(rb.name))
                {
                    m_BodiesByBoneName.Add(rb.name, rb);
                }
            }

            // State starts as Inactive; enforce the matching kinematic/collider-off physics state on first
            // initialization so the contract holds even when Awake has not run (inactive prefab, EditMode).
            SetPhysicsActive(false, Vector3.zero, Vector3.zero);
        }

        public void BindPool(IObjectPool<RagdollPoolObject> pool)
        {
            m_BoundPool = pool;
        }

        /// <summary>
        /// 从源 <see cref="Animator"/> 采样当前骨骼树姿态同步到本布娃娃，进入 <see cref="RagdollState.PoseSampled"/>。
        /// </summary>
        public int SamplePoseFrom(Animator sourceAnimator, Transform sourceBoneRoot = null)
        {
            if (sourceAnimator == null) throw new ArgumentNullException(nameof(sourceAnimator));
            return SamplePoseFrom(sourceBoneRoot != null ? sourceBoneRoot : sourceAnimator.transform, sourceAnimator.transform);
        }

        /// <summary>
        /// 从源骨骼层级同步根世界位姿与全部匹配子骨骼局部姿态，进入 <see cref="RagdollState.PoseSampled"/>。
        /// 返回成功对齐的骨骼数量。
        /// </summary>
        public int SamplePoseFrom(Transform sourceBoneRoot, Transform sourceEntityRoot = null)
        {
            if (sourceBoneRoot == null) throw new ArgumentNullException(nameof(sourceBoneRoot));
            EnsureInitialized();

            if (State == RagdollState.Active)
            {
                SetPhysicsActive(false, Vector3.zero, Vector3.zero);
            }

            Transform entityRoot = sourceEntityRoot != null ? sourceEntityRoot : sourceBoneRoot;
            transform.SetPositionAndRotation(entityRoot.position, entityRoot.rotation);

            Transform targetBoneRoot = m_PelvisOrRootBone != null ? m_PelvisOrRootBone : transform;
            if (!ReferenceEquals(targetBoneRoot, transform))
            {
                targetBoneRoot.SetPositionAndRotation(sourceBoneRoot.position, sourceBoneRoot.rotation);
            }

            int matched = 0;
            matched += CopyBoneSubtreeRecursive(sourceBoneRoot, string.Empty);
            State = RagdollState.PoseSampled;
            return matched;
        }

        /// <summary>
        /// 激活全部布娃娃刚体与碰撞体（<c>Inactive / PoseSampled -&gt; Active</c>），并赋予初始继承线速度与角速度。
        /// </summary>
        public void ActivatePhysics(Vector3 inheritedVelocity = default, Vector3 inheritedAngularVelocity = default)
        {
            EnsureInitialized();
            if (!gameObject.activeSelf)
            {
                gameObject.SetActive(true);
            }
            SetPhysicsActive(true, inheritedVelocity, inheritedAngularVelocity);
            Physics.SyncTransforms();
            m_ActiveElapsed = 0f;
            State = RagdollState.Active;
        }

        /// <summary>
        /// 按骨骼刚体名称施加受击点冲量。
        /// </summary>
        public bool ApplyHitImpulse(string boneName, Vector3 impulse, Vector3 worldHitPoint, ForceMode mode = ForceMode.Impulse)
        {
            EnsureInitialized();
            if (State != RagdollState.Active || string.IsNullOrEmpty(boneName)) return false;
            if (!m_BodiesByBoneName.TryGetValue(boneName, out var rb) || rb == null || rb.isKinematic)
                return false;
            rb.AddForceAtPosition(impulse, worldHitPoint, mode);
            return true;
        }

        /// <summary>
        /// 自动寻找离受击点最近的非运动学布娃娃刚体并施加受击冲量。
        /// </summary>
        public bool ApplyHitImpulseAtClosestBone(Vector3 impulse, Vector3 worldHitPoint, ForceMode mode = ForceMode.Impulse)
        {
            Rigidbody closest = FindClosestRigidbody(worldHitPoint);
            if (closest == null || closest.isKinematic) return false;
            closest.AddForceAtPosition(impulse, worldHitPoint, mode);
            return true;
        }

        public Rigidbody FindClosestRigidbody(Vector3 worldPoint)
        {
            EnsureInitialized();
            Rigidbody best = null;
            float bestDistSq = float.PositiveInfinity;
            for (int i = 0; i < m_Rigidbodies.Length; i++)
            {
                var rb = m_Rigidbodies[i];
                if (rb == null) continue;
                float dSq = (rb.worldCenterOfMass - worldPoint).sqrMagnitude;
                if (dSq < bestDistSq)
                {
                    bestDistSq = dSq;
                    best = rb;
                }
            }
            return best;
        }

        /// <summary>
        /// 重置刚体速度、切回运动学休眠态；若绑定了 <see cref="IObjectPool{RagdollPoolObject}"/> 则自动归还对象池。
        /// </summary>
        public void Recycle()
        {
            ResetToInactive();
            if (m_BoundPool != null)
            {
                m_BoundPool.Unspawn(this);
            }
            else
            {
                gameObject.SetActive(false);
            }
        }

        public void ResetToInactive()
        {
            EnsureInitialized();
            SetPhysicsActive(false, Vector3.zero, Vector3.zero);
            m_ActiveElapsed = 0f;
            State = RagdollState.Inactive;
        }

        private int CopyBoneSubtreeRecursive(Transform src, string currentRelPath)
        {
            int count = 0;
            if (m_BonesByRelativePath.TryGetValue(currentRelPath, out var dst) && dst != null)
            {
                if (currentRelPath.Length > 0)
                {
                    dst.localPosition = src.localPosition;
                    dst.localRotation = src.localRotation;
                }
                count++;
            }

            int childCount = src.childCount;
            for (int i = 0; i < childCount; i++)
            {
                Transform child = src.GetChild(i);
                string childPath = currentRelPath.Length == 0 ? child.name : (currentRelPath + "/" + child.name);
                count += CopyBoneSubtreeRecursive(child, childPath);
            }
            return count;
        }

        private void SetPhysicsActive(bool active, Vector3 linearVelocity, Vector3 angularVelocity)
        {
            for (int i = 0; i < m_Colliders.Length; i++)
            {
                var col = m_Colliders[i];
                if (col != null) col.enabled = active;
            }

            for (int i = 0; i < m_Rigidbodies.Length; i++)
            {
                var rb = m_Rigidbodies[i];
                if (rb == null) continue;

                if (!active)
                {
                    if (!rb.isKinematic)
                    {
                        SetLinearVelocity(rb, Vector3.zero);
                        rb.angularVelocity = Vector3.zero;
                    }
                    rb.isKinematic = true;
                    rb.detectCollisions = false;
                }
                else
                {
                    rb.isKinematic = false;
                    rb.detectCollisions = true;
                    SetLinearVelocity(rb, linearVelocity);
                    rb.angularVelocity = angularVelocity;
                    rb.WakeUp();
                }
            }
        }

        private static void SetLinearVelocity(Rigidbody rb, Vector3 v)
        {
#if UNITY_6000_0_OR_NEWER
            rb.linearVelocity = v;
#else
            rb.velocity = v;
#endif
        }

        private static string BuildRelativePath(Transform root, Transform node)
        {
            if (ReferenceEquals(root, node)) return string.Empty;
            var stack = new Stack<string>(8);
            Transform cur = node;
            while (cur != null && !ReferenceEquals(cur, root))
            {
                stack.Push(cur.name);
                cur = cur.parent;
            }
            return string.Join("/", stack);
        }
    }

    /// <summary>
    /// 供 <see cref="IObjectPoolManager"/> 管理的池化布娃娃包装对象。
    /// </summary>
    public sealed class RagdollPoolObject : ObjectBase
    {
        public static RagdollPoolObject Create(string name, PooledRagdollComponent ragdoll)
        {
            if (ragdoll == null) throw new ArgumentNullException(nameof(ragdoll));
            var wrapper = ReferencePool.Acquire<RagdollPoolObject>();
            wrapper.Initialize(name ?? string.Empty, ragdoll);
            return wrapper;
        }

        protected override void OnSpawn()
        {
            var ragdoll = Target as PooledRagdollComponent;
            if (ragdoll != null)
            {
                ragdoll.gameObject.SetActive(true);
            }
        }

        protected override void OnUnspawn()
        {
            var ragdoll = Target as PooledRagdollComponent;
            if (ragdoll != null)
            {
                ragdoll.ResetToInactive();
                ragdoll.gameObject.SetActive(false);
            }
        }

        protected override void Release(bool isShutdown)
        {
            var ragdoll = Target as PooledRagdollComponent;
            if (ragdoll != null && ragdoll.gameObject != null)
            {
                if (Application.isPlaying)
                {
                    UnityEngine.Object.Destroy(ragdoll.gameObject);
                }
                else
                {
                    // Pools can be released by editor tooling / EditMode tests, where Destroy is not allowed.
                    UnityEngine.Object.DestroyImmediate(ragdoll.gameObject);
                }
            }
            ReferencePool.Release(this);
        }
    }
}
