//------------------------------------------------------------
// EjoyGame Framework — Core.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using UnityEngine;
using UnityEngine.Rendering;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 固定容量环形淘汰表面贴花池（弹孔/焦痕/泼溅贴花）：
    /// <list type="bullet">
    /// <item>严格受限于 <see cref="Capacity"/>（默认 128），超出容量时 O(1) 环形覆盖最老贴花槽位，绝不无限增长；</item>
    /// <item>全局共享单张程序化单位 Quad <see cref="Mesh"/>，零 Collider、关闭阴影投射以最小化渲染开销；</item>
    /// <item>沿受击表面法线微移 <c>normalOffset</c> 防止与墙面/地面 Z-Fighting，并在到期后自动隐藏。</item>
    /// </list>
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/Core/Pool/Surface Decal Pool")]
    public sealed class SurfaceDecalPool : MonoBehaviour
    {
        [SerializeField] private int m_MaxDecals = 128;
        [SerializeField] private bool m_PrewarmOnAwake = false;
        [SerializeField] private bool m_UseUnscaledTime = false;

        private struct DecalSlot
        {
            public GameObject GameObject;
            public Transform Transform;
            public MeshRenderer Renderer;
            public float RemainingLifetime;
            public bool HasFiniteLifetime;
            public bool Active;
        }

        private DecalSlot[] m_Slots;
        private Mesh m_SharedQuadMesh;
        private int m_WriteCursor;
        private int m_ActiveCount;
        private ulong m_TotalSpawnedCount;

        public int Capacity => m_Slots != null ? m_Slots.Length : Mathf.Max(1, m_MaxDecals);
        public int ActiveCount => m_ActiveCount;
        public ulong TotalSpawnedCount => m_TotalSpawnedCount;
        public int WriteCursor => m_WriteCursor;

        private void Awake()
        {
            EnsureInitialized();
            if (m_PrewarmOnAwake)
            {
                PrewarmAll();
            }
        }

        private void Update()
        {
            float dt = m_UseUnscaledTime ? Time.unscaledDeltaTime : Time.deltaTime;
            if (dt > 0f)
            {
                Tick(dt);
            }
        }

        private void OnDestroy()
        {
            m_Slots = null;
            m_ActiveCount = 0;
            if (m_SharedQuadMesh != null)
            {
                if (Application.isPlaying)
                {
                    Destroy(m_SharedQuadMesh);
                }
                else
                {
                    DestroyImmediate(m_SharedQuadMesh);
                }
                m_SharedQuadMesh = null;
            }
        }

        /// <summary>配置环形贴花池最大容量（重建内部槽位数组并清理已有贴花）。</summary>
        public void Configure(int maxDecals, bool prewarmAll = false)
        {
            if (maxDecals <= 0)
                throw new ArgumentOutOfRangeException(nameof(maxDecals), "maxDecals must be > 0.");

            DestroyExistingSlotObjects();
            m_MaxDecals = maxDecals;
            m_Slots = new DecalSlot[maxDecals];
            m_WriteCursor = 0;
            m_ActiveCount = 0;
            EnsureQuadMesh();

            if (prewarmAll)
            {
                PrewarmAll();
            }
        }

        /// <summary>预先创建全部容量槽位，避免战斗运行期首次实例化开销。</summary>
        public void PrewarmAll()
        {
            EnsureInitialized();
            for (int i = 0; i < m_Slots.Length; i++)
            {
                if (m_Slots[i].GameObject == null)
                {
                    CreateSlotObject(ref m_Slots[i], i);
                }
            }
        }

        /// <summary>
        /// 在受击表面放置一张贴花；当活跃数已满 <see cref="Capacity"/> 时自动环形复用最老槽位。
        /// </summary>
        /// <param name="mat">贴花共享材质。</param>
        /// <param name="hitPoint">射线/投射物命中的世界坐标。</param>
        /// <param name="hitNormal">受击表面外法线。</param>
        /// <param name="size">贴花世界尺寸（宽高，米）。</param>
        /// <param name="normalOffset">沿法线向外的微偏移（米），防止 Z-Fighting。</param>
        /// <param name="lifetime">存活秒数（&lt;= 0 表示常驻直到被环形容量淘汰）。</param>
        /// <param name="rollDegrees">绕表面法线的随机旋转角度（度）。</param>
        public GameObject SpawnDecal(
            Material mat,
            Vector3 hitPoint,
            Vector3 hitNormal,
            float size,
            float normalOffset = 0.005f,
            float lifetime = 15f,
            float rollDegrees = 0f)
        {
            EnsureInitialized();

            int slotIndex = m_WriteCursor;
            m_WriteCursor = (m_WriteCursor + 1) % m_Slots.Length;

            ref DecalSlot slot = ref m_Slots[slotIndex];
            if (slot.GameObject == null)
            {
                CreateSlotObject(ref slot, slotIndex);
            }

            Vector3 normal = hitNormal.sqrMagnitude > 1e-8f ? hitNormal.normalized : Vector3.up;
            Vector3 position = hitPoint + normal * normalOffset;

            // Quad front face points along local -Z, so LookRotation(-normal) aligns front normal to +hitNormal.
            Vector3 upHint = Mathf.Abs(Vector3.Dot(normal, Vector3.up)) > 0.999f ? Vector3.forward : Vector3.up;
            Quaternion rotation = Quaternion.LookRotation(-normal, upHint);
            if (Mathf.Abs(rollDegrees) > 1e-4f)
            {
                rotation *= Quaternion.Euler(0f, 0f, rollDegrees);
            }

            float clampedSize = Mathf.Max(0.001f, size);
            slot.Transform.SetPositionAndRotation(position, rotation);
            slot.Transform.localScale = new Vector3(clampedSize, clampedSize, 1f);
            slot.Renderer.sharedMaterial = mat;

            if (!slot.Active)
            {
                slot.Active = true;
                m_ActiveCount++;
            }
            slot.HasFiniteLifetime = lifetime > 0f;
            slot.RemainingLifetime = lifetime > 0f ? lifetime : 0f;
            if (!slot.GameObject.activeSelf)
            {
                slot.GameObject.SetActive(true);
            }

            m_TotalSpawnedCount++;
            return slot.GameObject;
        }

        /// <summary>隐藏所有活跃贴花并重置环形写指针。</summary>
        public void ClearAll()
        {
            if (m_Slots == null) return;
            for (int i = 0; i < m_Slots.Length; i++)
            {
                ref DecalSlot slot = ref m_Slots[i];
                slot.Active = false;
                slot.HasFiniteLifetime = false;
                slot.RemainingLifetime = 0f;
                if (slot.GameObject != null && slot.GameObject.activeSelf)
                {
                    slot.GameObject.SetActive(false);
                }
            }
            m_ActiveCount = 0;
            m_WriteCursor = 0;
        }

        /// <summary>确定性推进贴花生命周期（EditMode 测试可直接手动调用）。</summary>
        public void Tick(float deltaSeconds)
        {
            if (deltaSeconds <= 0f || m_Slots == null || m_ActiveCount == 0) return;

            for (int i = 0; i < m_Slots.Length; i++)
            {
                ref DecalSlot slot = ref m_Slots[i];
                if (!slot.Active || !slot.HasFiniteLifetime) continue;

                slot.RemainingLifetime -= deltaSeconds;
                if (slot.RemainingLifetime <= 0f)
                {
                    slot.Active = false;
                    slot.HasFiniteLifetime = false;
                    slot.RemainingLifetime = 0f;
                    m_ActiveCount--;
                    if (slot.GameObject != null)
                    {
                        slot.GameObject.SetActive(false);
                    }
                }
            }
        }

        private void EnsureInitialized()
        {
            if (m_MaxDecals <= 0) m_MaxDecals = 128;
            if (m_Slots == null || m_Slots.Length != m_MaxDecals)
            {
                m_Slots = new DecalSlot[m_MaxDecals];
                m_WriteCursor = 0;
                m_ActiveCount = 0;
            }
            EnsureQuadMesh();
        }

        private void EnsureQuadMesh()
        {
            if (m_SharedQuadMesh != null) return;

            m_SharedQuadMesh = new Mesh
            {
                name = "__SurfaceDecalSharedQuad",
            };
            m_SharedQuadMesh.vertices = new[]
            {
                new Vector3(-0.5f, -0.5f, 0f),
                new Vector3(-0.5f,  0.5f, 0f),
                new Vector3( 0.5f,  0.5f, 0f),
                new Vector3( 0.5f, -0.5f, 0f),
            };
            m_SharedQuadMesh.uv = new[]
            {
                new Vector2(0f, 0f),
                new Vector2(0f, 1f),
                new Vector2(1f, 1f),
                new Vector2(1f, 0f),
            };
            m_SharedQuadMesh.normals = new[]
            {
                Vector3.back,
                Vector3.back,
                Vector3.back,
                Vector3.back,
            };
            m_SharedQuadMesh.triangles = new[] { 0, 1, 2, 0, 2, 3 };
            m_SharedQuadMesh.RecalculateBounds();
        }

        private void CreateSlotObject(ref DecalSlot slot, int index)
        {
            var go = new GameObject("Decal_" + index);
            go.transform.SetParent(transform, false);
            go.SetActive(false);

            var filter = go.AddComponent<MeshFilter>();
            filter.sharedMesh = m_SharedQuadMesh;

            var renderer = go.AddComponent<MeshRenderer>();
            renderer.shadowCastingMode = ShadowCastingMode.Off;
            renderer.receiveShadows = true;
            renderer.lightProbeUsage = LightProbeUsage.BlendProbes;
            renderer.reflectionProbeUsage = ReflectionProbeUsage.Off;
            renderer.motionVectorGenerationMode = MotionVectorGenerationMode.ForceNoMotion;

            slot.GameObject = go;
            slot.Transform = go.transform;
            slot.Renderer = renderer;
            slot.Active = false;
            slot.HasFiniteLifetime = false;
            slot.RemainingLifetime = 0f;
        }

        private void DestroyExistingSlotObjects()
        {
            if (m_Slots == null) return;
            for (int i = 0; i < m_Slots.Length; i++)
            {
                var go = m_Slots[i].GameObject;
                if (go == null) continue;
                if (Application.isPlaying)
                {
                    Destroy(go);
                }
                else
                {
                    DestroyImmediate(go);
                }
            }
        }
    }
}
