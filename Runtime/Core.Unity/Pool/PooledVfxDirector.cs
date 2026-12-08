//------------------------------------------------------------
// EjoyGame Framework — Core.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 池化限时粒子/视觉特效导演组件：
    /// <list type="bullet">
    /// <item>支持按 Prefab 预热粒子对象池（一次性预缓存 <see cref="ParticleSystem"/>、<see cref="TrailRenderer"/> 与自然生命周期，复用时零 <c>GetComponents</c>、零 GC）；</item>
    /// <item><see cref="Spawn"/> 自动清理历史残影、播放粒子系统，支持无层级挂载跟随（避免跟随目标销毁时连带销毁池中特效）；</item>
    /// <item>生命周期到期后在紧凑列表中 O(1) 尾部交换回收并归还对应 Prefab 空闲栈。</item>
    /// </list>
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/Core/Pool/Pooled VFX Director")]
    public sealed class PooledVfxDirector : MonoBehaviour
    {
        [SerializeField] private float m_DefaultFallbackDuration = 1.0f;
        [SerializeField] private int m_MaxIdlePerPrefab = 128;
        [SerializeField] private bool m_UseUnscaledTime = false;

        private sealed class VfxInstanceRecord
        {
            public PrefabPool OwnerPool;
            public GameObject Instance;
            public Transform Transform;
            public ParticleSystem[] ParticleSystems;
            public TrailRenderer[] Trails;
            public ISpawnCallback[] Callbacks;
            public float NaturalDuration;
            public bool InActiveList;
        }

        private sealed class PrefabPool
        {
            public readonly GameObject Prefab;
            public readonly Stack<VfxInstanceRecord> IdleStack;

            public PrefabPool(GameObject prefab, int initialCapacity)
            {
                Prefab = prefab;
                IdleStack = new Stack<VfxInstanceRecord>(Mathf.Max(4, initialCapacity));
            }
        }

        private struct ActiveEntry
        {
            public VfxInstanceRecord Record;
            public float RemainingSeconds;
            public bool HasFollowTarget;
            public Transform FollowTarget;
            public Vector3 FollowLocalPosition;
            public Quaternion FollowLocalRotation;
            public bool MatchFollowRotation;
        }

        private readonly Dictionary<GameObject, PrefabPool> m_PoolsByPrefab = new Dictionary<GameObject, PrefabPool>();
        private readonly Dictionary<GameObject, VfxInstanceRecord> m_RecordByInstance = new Dictionary<GameObject, VfxInstanceRecord>();
        private readonly List<ActiveEntry> m_ActiveEntries = new List<ActiveEntry>(64);

        private Transform m_IdleRoot;
        private Transform m_ActiveRoot;

        public int ActiveCount => m_ActiveEntries.Count;
        public int RegisteredPrefabCount => m_PoolsByPrefab.Count;

        public float DefaultFallbackDuration
        {
            get => m_DefaultFallbackDuration;
            set => m_DefaultFallbackDuration = Mathf.Max(0.01f, value);
        }

        public int MaxIdlePerPrefab
        {
            get => m_MaxIdlePerPrefab;
            set => m_MaxIdlePerPrefab = Mathf.Max(1, value);
        }

        private void Awake()
        {
            EnsureRoots();
        }

        private void LateUpdate()
        {
            float dt = m_UseUnscaledTime ? Time.unscaledDeltaTime : Time.deltaTime;
            if (dt > 0f)
            {
                Tick(dt);
            }
        }

        private void OnDestroy()
        {
            m_ActiveEntries.Clear();
            m_PoolsByPrefab.Clear();
            m_RecordByInstance.Clear();
        }

        /// <summary>按指定 Prefab 预热 <paramref name="count"/> 个空闲特效实例。</summary>
        public void Prewarm(GameObject prefab, int count)
        {
            if (prefab == null) throw new ArgumentNullException(nameof(prefab));
            if (count <= 0) return;

            EnsureRoots();
            var pool = GetOrCreatePool(prefab, count);
            int target = Mathf.Min(count, m_MaxIdlePerPrefab);
            while (pool.IdleStack.Count < target)
            {
                var record = CreateInstanceRecord(pool);
                record.Instance.SetActive(false);
                record.Transform.SetParent(m_IdleRoot, false);
                pool.IdleStack.Push(record);
            }
        }

        /// <summary>
        /// 从对象池取出特效实例并自动播放 <see cref="ParticleSystem"/>，在生命周期结束后无 GC 自动归还池中。
        /// </summary>
        /// <param name="prefab">特效源 Prefab。</param>
        /// <param name="pos">初始世界坐标。</param>
        /// <param name="rot">初始世界旋转。</param>
        /// <param name="durationOverride">显式存活时长（秒）；&lt;= 0 时自动采用预计算的粒子系统自然总时长。</param>
        /// <param name="follow">可选跟随骨骼/挂点（不改父子节点层级，防止挂点销毁时误毁池实例）。</param>
        /// <param name="matchFollowRotation">跟随移动时是否同步跟随旋转。</param>
        public GameObject Spawn(
            GameObject prefab,
            Vector3 pos,
            Quaternion rot,
            float durationOverride = 0f,
            Transform follow = null,
            bool matchFollowRotation = false)
        {
            if (prefab == null) throw new ArgumentNullException(nameof(prefab));

            EnsureRoots();
            var pool = GetOrCreatePool(prefab, 8);
            VfxInstanceRecord record = PopValidIdleRecord(pool) ?? CreateInstanceRecord(pool);

            record.Transform.SetParent(m_ActiveRoot, false);
            record.Transform.SetPositionAndRotation(pos, rot);
            record.Instance.SetActive(true);
            record.InActiveList = true;

            for (int i = 0; i < record.Trails.Length; i++)
            {
                var trail = record.Trails[i];
                if (trail != null) trail.Clear();
            }

            for (int i = 0; i < record.ParticleSystems.Length; i++)
            {
                var ps = record.ParticleSystems[i];
                if (ps == null) continue;
                ps.Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
                ps.Play(false);
            }

            for (int i = 0; i < record.Callbacks.Length; i++)
            {
                record.Callbacks[i]?.OnSpawn();
            }

            float duration = durationOverride > 0f
                ? durationOverride
                : (record.NaturalDuration > 0f ? record.NaturalDuration : Mathf.Max(0.05f, m_DefaultFallbackDuration));

            bool hasFollow = follow != null;
            Vector3 localOffset = hasFollow ? follow.InverseTransformPoint(pos) : Vector3.zero;
            Quaternion localRot = hasFollow ? Quaternion.Inverse(follow.rotation) * rot : Quaternion.identity;

            m_ActiveEntries.Add(new ActiveEntry
            {
                Record = record,
                RemainingSeconds = duration,
                HasFollowTarget = hasFollow,
                FollowTarget = follow,
                FollowLocalPosition = localOffset,
                FollowLocalRotation = localRot,
                MatchFollowRotation = matchFollowRotation,
            });

            return record.Instance;
        }

        /// <summary>提前手动回收正在播放的池化特效实例。</summary>
        public bool Despawn(GameObject instance)
        {
            if (instance == null) return false;
            if (!m_RecordByInstance.TryGetValue(instance, out var record) || !record.InActiveList)
            {
                return false;
            }

            for (int i = 0; i < m_ActiveEntries.Count; i++)
            {
                if (ReferenceEquals(m_ActiveEntries[i].Record, record))
                {
                    RemoveAndRecycleAt(i);
                    return true;
                }
            }
            return false;
        }

        /// <summary>立即停止并归还当前所有活跃特效。</summary>
        public void DespawnAll()
        {
            for (int i = m_ActiveEntries.Count - 1; i >= 0; i--)
            {
                RemoveAndRecycleAt(i);
            }
        }

        /// <summary>查询指定 Prefab 当前池中空闲实例数。</summary>
        public int GetIdleCount(GameObject prefab)
        {
            if (prefab == null || !m_PoolsByPrefab.TryGetValue(prefab, out var pool)) return 0;
            return pool.IdleStack.Count;
        }

        /// <summary>确定性推进所有活跃特效计时与挂点跟随（EditMode 测试可直接手动调用）。</summary>
        public void Tick(float deltaSeconds)
        {
            if (deltaSeconds < 0f || m_ActiveEntries.Count == 0) return;

            for (int i = m_ActiveEntries.Count - 1; i >= 0; i--)
            {
                var entry = m_ActiveEntries[i];
                var record = entry.Record;
                if (record == null || record.Instance == null)
                {
                    RemoveActiveAtSwapBack(i);
                    continue;
                }

                if (entry.HasFollowTarget && entry.FollowTarget != null)
                {
                    Vector3 worldPos = entry.FollowTarget.TransformPoint(entry.FollowLocalPosition);
                    if (entry.MatchFollowRotation)
                    {
                        Quaternion worldRot = entry.FollowTarget.rotation * entry.FollowLocalRotation;
                        record.Transform.SetPositionAndRotation(worldPos, worldRot);
                    }
                    else
                    {
                        record.Transform.position = worldPos;
                    }
                }

                entry.RemainingSeconds -= deltaSeconds;
                if (entry.RemainingSeconds <= 0f)
                {
                    RemoveAndRecycleAt(i);
                }
                else
                {
                    m_ActiveEntries[i] = entry;
                }
            }
        }

        private void EnsureRoots()
        {
            if (m_IdleRoot == null)
            {
                var idleGo = new GameObject("__PooledVfxIdle");
                idleGo.transform.SetParent(transform, false);
                idleGo.SetActive(false);
                m_IdleRoot = idleGo.transform;
            }
            if (m_ActiveRoot == null)
            {
                var activeGo = new GameObject("__PooledVfxActive");
                activeGo.transform.SetParent(transform, false);
                m_ActiveRoot = activeGo.transform;
            }
        }

        private PrefabPool GetOrCreatePool(GameObject prefab, int initialCapacity)
        {
            if (!m_PoolsByPrefab.TryGetValue(prefab, out var pool))
            {
                pool = new PrefabPool(prefab, initialCapacity);
                m_PoolsByPrefab.Add(prefab, pool);
            }
            return pool;
        }

        private static VfxInstanceRecord PopValidIdleRecord(PrefabPool pool)
        {
            while (pool.IdleStack.Count > 0)
            {
                var candidate = pool.IdleStack.Pop();
                if (candidate != null && candidate.Instance != null)
                {
                    return candidate;
                }
            }
            return null;
        }

        private VfxInstanceRecord CreateInstanceRecord(PrefabPool pool)
        {
            var go = Instantiate(pool.Prefab, m_IdleRoot);
            var systems = go.GetComponentsInChildren<ParticleSystem>(includeInactive: true);
            var trails = go.GetComponentsInChildren<TrailRenderer>(includeInactive: true);
            var callbacks = go.GetComponentsInChildren<ISpawnCallback>(includeInactive: true);

            var record = new VfxInstanceRecord
            {
                OwnerPool = pool,
                Instance = go,
                Transform = go.transform,
                ParticleSystems = systems ?? Array.Empty<ParticleSystem>(),
                Trails = trails ?? Array.Empty<TrailRenderer>(),
                Callbacks = callbacks ?? Array.Empty<ISpawnCallback>(),
                NaturalDuration = ComputeNaturalDuration(systems, m_DefaultFallbackDuration),
                InActiveList = false,
            };
            m_RecordByInstance[go] = record;
            return record;
        }

        private void RemoveAndRecycleAt(int activeIndex)
        {
            var record = m_ActiveEntries[activeIndex].Record;
            RemoveActiveAtSwapBack(activeIndex);

            if (record == null || record.Instance == null) return;
            record.InActiveList = false;

            for (int i = 0; i < record.Callbacks.Length; i++)
            {
                record.Callbacks[i]?.OnDespawn();
            }

            for (int i = 0; i < record.ParticleSystems.Length; i++)
            {
                var ps = record.ParticleSystems[i];
                if (ps != null)
                {
                    ps.Stop(false, ParticleSystemStopBehavior.StopEmittingAndClear);
                }
            }

            var pool = record.OwnerPool;
            if (pool != null && pool.IdleStack.Count < m_MaxIdlePerPrefab && m_IdleRoot != null)
            {
                record.Instance.SetActive(false);
                record.Transform.SetParent(m_IdleRoot, false);
                pool.IdleStack.Push(record);
            }
            else
            {
                m_RecordByInstance.Remove(record.Instance);
                if (Application.isPlaying)
                {
                    Destroy(record.Instance);
                }
                else
                {
                    DestroyImmediate(record.Instance);
                }
            }
        }

        private void RemoveActiveAtSwapBack(int index)
        {
            int last = m_ActiveEntries.Count - 1;
            if (index < last)
            {
                m_ActiveEntries[index] = m_ActiveEntries[last];
            }
            m_ActiveEntries.RemoveAt(last);
        }

        private static float ComputeNaturalDuration(ParticleSystem[] systems, float fallbackSeconds)
        {
            if (systems == null || systems.Length == 0)
            {
                return Mathf.Max(0.05f, fallbackSeconds);
            }

            float maxDuration = 0f;
            for (int i = 0; i < systems.Length; i++)
            {
                var ps = systems[i];
                if (ps == null) continue;
                var main = ps.main;
                float delay = EvaluateMaxCurveSeconds(main.startDelay);
                float lifetime = EvaluateMaxCurveSeconds(main.startLifetime);
                float total = delay + main.duration + lifetime;
                if (total > maxDuration)
                {
                    maxDuration = total;
                }
            }

            return maxDuration > 0.01f ? maxDuration : Mathf.Max(0.05f, fallbackSeconds);
        }

        private static float EvaluateMaxCurveSeconds(ParticleSystem.MinMaxCurve curve)
        {
            switch (curve.mode)
            {
                case ParticleSystemCurveMode.Constant:
                    return Mathf.Max(0f, curve.constant);
                case ParticleSystemCurveMode.TwoConstants:
                    return Mathf.Max(0f, curve.constantMax);
                default:
                    return Mathf.Max(0f, curve.curveMultiplier);
            }
        }
    }
}
