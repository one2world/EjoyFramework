//------------------------------------------------------------
// EjoyGame Framework — GamePlay.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using UnityEngine;

namespace EjoyFramework.GamePlay.Unity.Animation
{
    /// <summary>骨骼主轴方向（Maya/FPSSample 默认以局部 Y 轴为骨骼延伸轴）。</summary>
    public enum SkeletonDeformAxis : byte
    {
        X = 0,
        Y = 1,
        Z = 2,
    }

    /// <summary>
    /// 通用次级程序化骨骼变形后处理组件（支持 FBX 自定义属性自动装配）：
    /// <list type="number">
    /// <item><b>TranslateScale</b>：沿驱动骨骼主轴位移拉伸次级肌肉/液压杆骨骼，并按体积守恒反向缩放正交截面；</item>
    /// <item><b>Twist</b>：无钳制轴向 Swing-Twist 四元数分解（支持正负反向扭转系数 <c>Factor ∈ [-2, 2]</c>，无万向节死锁与超过 180° 糖果纸翻转）；</item>
    /// <item><b>Fan</b>：关节双驱动骨骼球面半角平分插值及弯曲保体积膨胀补偿。</item>
    /// </list>
    /// 默认在 <see cref="LateUpdate"/>（执行序 300，位于动画图与 IK 之后）自动解算，也可手动调用 <see cref="Evaluate"/> 确定性驱动。
    /// </summary>
    [DefaultExecutionOrder(300)]
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/GamePlay/Animation/Procedural Skeleton Deformer")]
    public sealed class ProceduralSkeletonDeformer : MonoBehaviour
    {
        [Serializable]
        public struct SkeletonBoneRecord
        {
            public Transform Bone;
            public int NameHash;
            public int ParentIndex;
            public Vector3 BindLocalPosition;
            public Quaternion BindLocalRotation;
            public Vector3 BindLocalScale;
        }

        [Serializable]
        public struct TranslateScaleJoint
        {
            public Transform Joint;
            public Vector3 BindLocalPosition;
            public Vector3 BindLocalScale;
            [Range(-2f, 2f)]
            public float StretchFactor;
            [Range(-2f, 2f)]
            public float ScaleFactor;
        }

        [Serializable]
        public struct TranslateScaleChain
        {
            public Transform Driver;
            public SkeletonDeformAxis AimAxis;
            public Vector3 DriverBindLocalPosition;
            public bool NegateAxis;
            public List<TranslateScaleJoint> DrivenJoints;

            public bool IsValid()
            {
                if (Driver == null || DrivenJoints == null || DrivenJoints.Count == 0) return false;
                for (int i = 0; i < DrivenJoints.Count; i++)
                {
                    if (DrivenJoints[i].Joint == null) return false;
                }
                return true;
            }
        }

        [Serializable]
        public struct TwistJoint
        {
            public Transform Joint;
            public Quaternion BindLocalRotation;
            [Tooltip("无钳制轴向扭转分配系数（支持负值反向补偿，如上臂肩部 -0.5、前臂手腕 +0.5）。")]
            public float Factor;
        }

        [Serializable]
        public struct TwistChain
        {
            public Transform Driver;
            public SkeletonDeformAxis AimAxis;
            public bool NegateAxis;
            public Quaternion DriverBindLocalRotation;
            public List<TwistJoint> TwistJoints;

            public bool IsValid()
            {
                if (Driver == null || TwistJoints == null || TwistJoints.Count == 0) return false;
                for (int i = 0; i < TwistJoints.Count; i++)
                {
                    if (TwistJoints[i].Joint == null) return false;
                }
                return true;
            }
        }

        [Serializable]
        public struct FanConstraint
        {
            public Transform Driven;
            public Transform DriverA;
            public Transform DriverB;
            [Tooltip("半角偏移量（0 表示严格 0.5 半角平分；范围 [-0.5, +0.5] 映射插值权重 [0, 1]）。")]
            [Range(-0.5f, 0.5f)]
            public float HalfAngleBias;
            [Tooltip("关节弯曲保体积截面补偿系数（0 表示不缩放；> 0 在肘/膝大角度弯曲时沿 sin(θ/2) 膨胀防塌陷）。")]
            [Range(0f, 2f)]
            public float VolumeScaleFactor;
            public Vector3 BindLocalScale;

            public float EffectiveWeight => Mathf.Clamp01(0.5f + HalfAngleBias);

            public bool IsValid() => Driven != null && DriverA != null && DriverB != null;
        }

        [SerializeField] private bool m_EvaluateInLateUpdate = true;
        [SerializeField] private Transform m_SkeletonRoot = null;
        [SerializeField] private SkeletonBoneRecord[] m_SkeletonBones = Array.Empty<SkeletonBoneRecord>();
        [SerializeField] private List<TranslateScaleChain> m_TranslateScaleChains = new List<TranslateScaleChain>();
        [SerializeField] private List<TwistChain> m_TwistChains = new List<TwistChain>();
        [SerializeField] private List<FanConstraint> m_FanConstraints = new List<FanConstraint>();

        public bool EvaluateInLateUpdate
        {
            get => m_EvaluateInLateUpdate;
            set => m_EvaluateInLateUpdate = value;
        }

        public Transform SkeletonRoot => m_SkeletonRoot;
        public IReadOnlyList<SkeletonBoneRecord> SkeletonBones => m_SkeletonBones;
        public List<TranslateScaleChain> TranslateScaleChains => m_TranslateScaleChains;
        public List<TwistChain> TwistChains => m_TwistChains;
        public List<FanConstraint> FanConstraints => m_FanConstraints;

        private void LateUpdate()
        {
            if (m_EvaluateInLateUpdate)
            {
                Evaluate();
            }
        }

        /// <summary>按当前骨骼姿态捕获骨架与全部次级变形链的绑定基准姿态（Bind Pose）。</summary>
        public void CaptureBindPoses(Transform skeletonRoot = null)
        {
            if (skeletonRoot != null)
            {
                m_SkeletonRoot = skeletonRoot;
            }
            else if (m_SkeletonRoot == null)
            {
                m_SkeletonRoot = ResolveDefaultSkeletonRoot(transform);
            }

            if (m_SkeletonRoot != null)
            {
                CaptureSkeletonTable(m_SkeletonRoot);
            }

            for (int i = 0; i < m_TranslateScaleChains.Count; i++)
            {
                var chain = m_TranslateScaleChains[i];
                if (chain.Driver != null)
                {
                    chain.DriverBindLocalPosition = chain.Driver.localPosition;
                }
                if (chain.DrivenJoints != null)
                {
                    for (int j = 0; j < chain.DrivenJoints.Count; j++)
                    {
                        var joint = chain.DrivenJoints[j];
                        if (joint.Joint != null)
                        {
                            joint.BindLocalPosition = joint.Joint.localPosition;
                            joint.BindLocalScale = joint.Joint.localScale;
                        }
                        chain.DrivenJoints[j] = joint;
                    }
                }
                m_TranslateScaleChains[i] = chain;
            }

            for (int i = 0; i < m_TwistChains.Count; i++)
            {
                var chain = m_TwistChains[i];
                if (chain.Driver != null)
                {
                    chain.DriverBindLocalRotation = chain.Driver.localRotation;
                }
                if (chain.TwistJoints != null)
                {
                    for (int j = 0; j < chain.TwistJoints.Count; j++)
                    {
                        var joint = chain.TwistJoints[j];
                        if (joint.Joint != null)
                        {
                            joint.BindLocalRotation = joint.Joint.localRotation;
                        }
                        chain.TwistJoints[j] = joint;
                    }
                }
                m_TwistChains[i] = chain;
            }

            for (int i = 0; i < m_FanConstraints.Count; i++)
            {
                var fan = m_FanConstraints[i];
                if (fan.Driven != null)
                {
                    fan.BindLocalScale = fan.Driven.localScale;
                }
                m_FanConstraints[i] = fan;
            }
        }

        /// <summary>将整套骨架及次级变形骨骼恢复至捕获的导入绑定姿态。</summary>
        public void RestoreBindPoses()
        {
            if (m_SkeletonBones != null)
            {
                for (int i = 0; i < m_SkeletonBones.Length; i++)
                {
                    ref readonly var rec = ref m_SkeletonBones[i];
                    if (rec.Bone == null) continue;
                    rec.Bone.localPosition = rec.BindLocalPosition;
                    rec.Bone.localRotation = NormalizeSafe(rec.BindLocalRotation);
                    rec.Bone.localScale = EffectiveScale(rec.BindLocalScale);
                }
            }

            for (int i = 0; i < m_TranslateScaleChains.Count; i++)
            {
                var chain = m_TranslateScaleChains[i];
                if (chain.Driver != null) chain.Driver.localPosition = chain.DriverBindLocalPosition;
                if (chain.DrivenJoints == null) continue;
                for (int j = 0; j < chain.DrivenJoints.Count; j++)
                {
                    var driven = chain.DrivenJoints[j];
                    if (driven.Joint == null) continue;
                    driven.Joint.localPosition = driven.BindLocalPosition;
                    driven.Joint.localScale = EffectiveScale(driven.BindLocalScale);
                }
            }

            for (int i = 0; i < m_TwistChains.Count; i++)
            {
                var chain = m_TwistChains[i];
                if (chain.Driver != null) chain.Driver.localRotation = NormalizeSafe(chain.DriverBindLocalRotation);
                if (chain.TwistJoints == null) continue;
                for (int j = 0; j < chain.TwistJoints.Count; j++)
                {
                    var joint = chain.TwistJoints[j];
                    if (joint.Joint != null)
                    {
                        joint.Joint.localRotation = NormalizeSafe(joint.BindLocalRotation);
                    }
                }
            }

            for (int i = 0; i < m_FanConstraints.Count; i++)
            {
                var fan = m_FanConstraints[i];
                if (fan.Driven != null)
                {
                    fan.Driven.localScale = EffectiveScale(fan.BindLocalScale);
                }
            }
        }

        /// <summary>按骨骼名在已缓存骨架表中查找骨骼（O(N) 哈希匹配，无字符串分配）。</summary>
        public Transform FindBone(string boneName)
        {
            if (string.IsNullOrEmpty(boneName)) return null;
            int hash = Animator.StringToHash(boneName);
            if (m_SkeletonBones != null)
            {
                for (int i = 0; i < m_SkeletonBones.Length; i++)
                {
                    if (m_SkeletonBones[i].NameHash == hash &&
                        m_SkeletonBones[i].Bone != null &&
                        string.Equals(m_SkeletonBones[i].Bone.name, boneName, StringComparison.Ordinal))
                    {
                        return m_SkeletonBones[i].Bone;
                    }
                }
            }
            return FindTransformRecursive(m_SkeletonRoot != null ? m_SkeletonRoot : transform, boneName);
        }

        /// <summary>
        /// 一次性无 GC 解算全部次级骨骼（顺序：TranslateScale -&gt; Twist -&gt; Fan）。
        /// </summary>
        public void Evaluate()
        {
            for (int i = 0; i < m_TranslateScaleChains.Count; i++)
            {
                EvaluateTranslateScaleChain(m_TranslateScaleChains[i]);
            }

            for (int i = 0; i < m_TwistChains.Count; i++)
            {
                EvaluateTwistChain(m_TwistChains[i]);
            }

            for (int i = 0; i < m_FanConstraints.Count; i++)
            {
                EvaluateFanConstraint(m_FanConstraints[i]);
            }
        }

        public static void EvaluateTranslateScaleChain(in TranslateScaleChain chain)
        {
            if (chain.Driver == null || chain.DrivenJoints == null) return;

            float bindCoord = GetAxisValue(chain.DriverBindLocalPosition, chain.AimAxis);
            float curCoord = GetAxisValue(chain.Driver.localPosition, chain.AimAxis);
            float stretchOffset = curCoord - bindCoord;
            float stretchRatio = Mathf.Abs(bindCoord) > 1e-6f ? (curCoord / bindCoord) : 1f;

            int count = chain.DrivenJoints.Count;
            for (int j = 0; j < count; j++)
            {
                var driven = chain.DrivenJoints[j];
                if (driven.Joint == null) continue;

                driven.Joint.localPosition = driven.BindLocalPosition + AxisVector(chain.AimAxis, stretchOffset * driven.StretchFactor);

                // Volume-preserving cross-section scaling: volumeScale = 1 + scaleFactor * (1 - stretchRatio)
                float volumeScale = Mathf.Max(0.01f, -driven.ScaleFactor * stretchRatio + 1f + driven.ScaleFactor);
                Vector3 baseScale = EffectiveScale(driven.BindLocalScale);
                switch (chain.AimAxis)
                {
                    case SkeletonDeformAxis.X:
                        driven.Joint.localScale = new Vector3(baseScale.x, baseScale.y * volumeScale, baseScale.z * volumeScale);
                        break;
                    case SkeletonDeformAxis.Z:
                        driven.Joint.localScale = new Vector3(baseScale.x * volumeScale, baseScale.y * volumeScale, baseScale.z);
                        break;
                    default:
                        driven.Joint.localScale = new Vector3(baseScale.x * volumeScale, baseScale.y, baseScale.z * volumeScale);
                        break;
                }
            }
        }

        public static void EvaluateTwistChain(in TwistChain chain)
        {
            if (chain.Driver == null || chain.TwistJoints == null) return;

            float signedTwistDeg = DecomposeAxialTwistDegrees(
                chain.DriverBindLocalRotation,
                chain.Driver.localRotation,
                chain.AimAxis,
                chain.NegateAxis);

            Vector3 axisVec = AxisUnitVector(chain.AimAxis, chain.NegateAxis);
            int count = chain.TwistJoints.Count;
            for (int j = 0; j < count; j++)
            {
                var twistJoint = chain.TwistJoints[j];
                if (twistJoint.Joint == null) continue;

                // Unclamped axial angle multiplication avoids Quaternion.Slerp's [0,1] clamp and supports negative counter-twist factors.
                Quaternion axialTwist = Quaternion.AngleAxis(signedTwistDeg * twistJoint.Factor, axisVec);
                Quaternion baseRot = NormalizeSafe(twistJoint.BindLocalRotation);
                twistJoint.Joint.localRotation = baseRot * axialTwist;
            }
        }

        public static void EvaluateFanConstraint(in FanConstraint fan)
        {
            if (!fan.IsValid()) return;

            Quaternion rotA = NormalizeSafe(fan.DriverA.rotation);
            Quaternion rotB = NormalizeSafe(fan.DriverB.rotation);

            // Shortest-arc hemisphere check before unclamped slerp
            if (Quaternion.Dot(rotA, rotB) < 0f)
            {
                rotB = new Quaternion(-rotB.x, -rotB.y, -rotB.z, -rotB.w);
            }

            float t = fan.EffectiveWeight;
            fan.Driven.rotation = Quaternion.SlerpUnclamped(rotA, rotB, t);

            if (fan.VolumeScaleFactor > 0f)
            {
                float bendDeg = Quaternion.Angle(rotA, rotB);
                float bulge = 1f + fan.VolumeScaleFactor * Mathf.Sin(bendDeg * 0.5f * Mathf.Deg2Rad);
                fan.Driven.localScale = EffectiveScale(fan.BindLocalScale) * bulge;
            }
        }

        /// <summary>
        /// 从驱动骨骼相对绑定姿态的局部旋转增量中做精确 Swing-Twist 轴向分解，返回带符号扭转角（[-180, 180] 度）。
        /// </summary>
        public static float DecomposeAxialTwistDegrees(
            Quaternion bindLocalRotation,
            Quaternion currentLocalRotation,
            SkeletonDeformAxis axis,
            bool negateAxis = false)
        {
            Quaternion bind = NormalizeSafe(bindLocalRotation);
            Quaternion curr = NormalizeSafe(currentLocalRotation);
            Quaternion delta = Quaternion.Inverse(bind) * curr;

            float axialComponent;
            switch (axis)
            {
                case SkeletonDeformAxis.X: axialComponent = delta.x; break;
                case SkeletonDeformAxis.Z: axialComponent = delta.z; break;
                default: axialComponent = delta.y; break;
            }
            if (negateAxis) axialComponent = -axialComponent;

            float w = delta.w;
            if (w < 0f)
            {
                axialComponent = -axialComponent;
                w = -w;
            }

            float normSq = axialComponent * axialComponent + w * w;
            if (normSq < 1e-12f)
            {
                // Pure 180-degree orthogonal swing with zero twist component
                return 0f;
            }

            float invNorm = 1f / Mathf.Sqrt(normSq);
            float sinHalf = axialComponent * invNorm;
            float cosHalf = w * invNorm;
            return 2f * Mathf.Atan2(sinHalf, cosHalf) * Mathf.Rad2Deg;
        }

        public static bool TryParseAxis(string aimAxisText, out SkeletonDeformAxis axis, out bool negate)
        {
            axis = SkeletonDeformAxis.Y;
            negate = false;
            if (string.IsNullOrWhiteSpace(aimAxisText)) return false;

            string trimmed = aimAxisText.Trim();
            int idx = 0;
            if (trimmed[0] == '-')
            {
                negate = true;
                idx = 1;
            }
            else if (trimmed[0] == '+')
            {
                idx = 1;
            }

            if (idx >= trimmed.Length) return false;
            switch (char.ToUpperInvariant(trimmed[idx]))
            {
                case 'X': axis = SkeletonDeformAxis.X; return true;
                case 'Y': axis = SkeletonDeformAxis.Y; return true;
                case 'Z': axis = SkeletonDeformAxis.Z; return true;
                default: return false;
            }
        }

        internal static Transform ResolveDefaultSkeletonRoot(Transform modelRoot)
        {
            if (modelRoot == null) return null;
            var explicitSkeleton = modelRoot.Find("Skeleton");
            if (explicitSkeleton != null) return explicitSkeleton;

            var animator = modelRoot.GetComponentInChildren<Animator>();
            if (animator != null && animator.isHuman)
            {
                var hips = animator.GetBoneTransform(HumanBodyBones.Hips);
                if (hips != null && hips.parent != null)
                {
                    return hips.parent;
                }
            }
            return modelRoot;
        }

        internal static Transform FindTransformRecursive(Transform root, string targetName)
        {
            if (root == null || string.IsNullOrEmpty(targetName)) return null;
            var direct = root.Find(targetName);
            if (direct != null) return direct;

            int childCount = root.childCount;
            for (int i = 0; i < childCount; i++)
            {
                var child = root.GetChild(i);
                if (string.Equals(child.name, targetName, StringComparison.Ordinal))
                {
                    return child;
                }
                var nested = FindTransformRecursive(child, targetName);
                if (nested != null) return nested;
            }
            return null;
        }

        private void CaptureSkeletonTable(Transform skeletonRoot)
        {
            var list = new List<Transform>(64);
            var queue = new Queue<Transform>(64);
            var indexByTransform = new Dictionary<Transform, int>(64);

            queue.Enqueue(skeletonRoot);
            while (queue.Count > 0)
            {
                var current = queue.Dequeue();
                indexByTransform[current] = list.Count;
                list.Add(current);

                int childCount = current.childCount;
                for (int i = 0; i < childCount; i++)
                {
                    queue.Enqueue(current.GetChild(i));
                }
            }

            m_SkeletonBones = new SkeletonBoneRecord[list.Count];
            for (int i = 0; i < list.Count; i++)
            {
                var b = list[i];
                int parentIdx = (b.parent != null && indexByTransform.TryGetValue(b.parent, out int pIdx)) ? pIdx : -1;
                m_SkeletonBones[i] = new SkeletonBoneRecord
                {
                    Bone = b,
                    NameHash = Animator.StringToHash(b.name),
                    ParentIndex = parentIdx,
                    BindLocalPosition = b.localPosition,
                    BindLocalRotation = b.localRotation,
                    BindLocalScale = b.localScale,
                };
            }
        }

        private static float GetAxisValue(Vector3 v, SkeletonDeformAxis axis)
        {
            switch (axis)
            {
                case SkeletonDeformAxis.X: return v.x;
                case SkeletonDeformAxis.Z: return v.z;
                default: return v.y;
            }
        }

        private static Vector3 AxisVector(SkeletonDeformAxis axis, float amount)
        {
            switch (axis)
            {
                case SkeletonDeformAxis.X: return new Vector3(amount, 0f, 0f);
                case SkeletonDeformAxis.Z: return new Vector3(0f, 0f, amount);
                default: return new Vector3(0f, amount, 0f);
            }
        }

        private static Vector3 AxisUnitVector(SkeletonDeformAxis axis, bool negate)
        {
            float s = negate ? -1f : 1f;
            switch (axis)
            {
                case SkeletonDeformAxis.X: return new Vector3(s, 0f, 0f);
                case SkeletonDeformAxis.Z: return new Vector3(0f, 0f, s);
                default: return new Vector3(0f, s, 0f);
            }
        }

        private static Quaternion NormalizeSafe(Quaternion q)
        {
            float magSq = q.x * q.x + q.y * q.y + q.z * q.z + q.w * q.w;
            if (magSq < 1e-8f) return Quaternion.identity;
            float inv = 1f / Mathf.Sqrt(magSq);
            return new Quaternion(q.x * inv, q.y * inv, q.z * inv, q.w * inv);
        }

        private static Vector3 EffectiveScale(Vector3 s)
        {
            return s.sqrMagnitude < 1e-10f ? Vector3.one : s;
        }
    }

    /// <summary>
    /// DCC/FBX 自定义用户属性（<c>ejoy_skeletonDeformer</c> / <c>skeletonDeformer</c> / <c>sampleGame_compData</c>）JSON 解析与骨骼绑定工具。
    /// 可在 Editor <c>AssetPostprocessor</c> 导入期或运行期动态模型装配时直接调用。
    /// </summary>
    public static class ProceduralSkeletonJsonBinder
    {
        [Serializable]
        public sealed class FbxComponentPayload
        {
            public List<FbxTwistConfig> twistConfig = new List<FbxTwistConfig>();
            public List<FbxFanConfig> fanConfig = new List<FbxFanConfig>();
            public List<FbxTranslateScaleConfig> translateScaleConfig = new List<FbxTranslateScaleConfig>();
        }

        [Serializable]
        public sealed class FbxTwistConfig
        {
            public string driver;
            public string aimAxis = "Y";
            public List<string> twistJoints = new List<string>();
            public List<float> twistFactors = new List<float>();
        }

        [Serializable]
        public sealed class FbxFanConfig
        {
            public string driverA;
            public string driverB;
            public string driven;
            public float halfAngleBias;
            public float volumeScaleFactor;
        }

        [Serializable]
        public sealed class FbxTranslateScaleConfig
        {
            public string driver;
            public string aimAxis = "Y";
            public List<string> stretchBones = new List<string>();
            public List<float> stretchFactors = new List<float>();
            public List<float> scaleFactors = new List<float>();
        }

        public static bool TryParsePayload(string json, out FbxComponentPayload payload)
        {
            payload = null;
            if (string.IsNullOrWhiteSpace(json)) return false;

            try
            {
                payload = JsonUtility.FromJson<FbxComponentPayload>(json);
                if (payload == null) return false;
                bool hasAny =
                    (payload.twistConfig != null && payload.twistConfig.Count > 0) ||
                    (payload.fanConfig != null && payload.fanConfig.Count > 0) ||
                    (payload.translateScaleConfig != null && payload.translateScaleConfig.Count > 0);
                return hasAny;
            }
            catch
            {
                payload = null;
                return false;
            }
        }

        public static bool TryBindFromJson(GameObject modelRoot, string json, out ProceduralSkeletonDeformer deformer)
        {
            deformer = null;
            if (modelRoot == null || !TryParsePayload(json, out var payload))
            {
                return false;
            }

            return TryBindPayloads(modelRoot, new[] { payload }, out deformer);
        }

        public static bool TryBindPayloads(
            GameObject modelRoot,
            IReadOnlyList<FbxComponentPayload> payloads,
            out ProceduralSkeletonDeformer deformer)
        {
            deformer = null;
            if (modelRoot == null || payloads == null || payloads.Count == 0) return false;

            Transform skeletonRoot = ProceduralSkeletonDeformer.ResolveDefaultSkeletonRoot(modelRoot.transform);
            if (skeletonRoot == null) skeletonRoot = modelRoot.transform;

            deformer = modelRoot.GetComponent<ProceduralSkeletonDeformer>();
            if (deformer == null)
            {
                deformer = modelRoot.AddComponent<ProceduralSkeletonDeformer>();
            }

            int addedCount = 0;

            for (int p = 0; p < payloads.Count; p++)
            {
                var payload = payloads[p];
                if (payload == null) continue;

                if (payload.twistConfig != null)
                {
                    for (int i = 0; i < payload.twistConfig.Count; i++)
                    {
                        var cfg = payload.twistConfig[i];
                        if (cfg == null || string.IsNullOrEmpty(cfg.driver) || cfg.twistJoints == null) continue;

                        var driver = ProceduralSkeletonDeformer.FindTransformRecursive(modelRoot.transform, cfg.driver);
                        if (driver == null) continue;

                        if (!ProceduralSkeletonDeformer.TryParseAxis(cfg.aimAxis, out var axis, out bool negate))
                        {
                            axis = SkeletonDeformAxis.Y;
                            negate = false;
                        }

                        var joints = new List<ProceduralSkeletonDeformer.TwistJoint>(cfg.twistJoints.Count);
                        for (int j = 0; j < cfg.twistJoints.Count; j++)
                        {
                            var jointTf = ProceduralSkeletonDeformer.FindTransformRecursive(modelRoot.transform, cfg.twistJoints[j]);
                            if (jointTf == null) continue;
                            float factor = (cfg.twistFactors != null && j < cfg.twistFactors.Count) ? cfg.twistFactors[j] : 0.5f;
                            joints.Add(new ProceduralSkeletonDeformer.TwistJoint
                            {
                                Joint = jointTf,
                                BindLocalRotation = jointTf.localRotation,
                                Factor = factor,
                            });
                        }

                        if (joints.Count > 0)
                        {
                            deformer.TwistChains.Add(new ProceduralSkeletonDeformer.TwistChain
                            {
                                Driver = driver,
                                AimAxis = axis,
                                NegateAxis = negate,
                                DriverBindLocalRotation = driver.localRotation,
                                TwistJoints = joints,
                            });
                            addedCount++;
                        }
                    }
                }

                if (payload.fanConfig != null)
                {
                    for (int i = 0; i < payload.fanConfig.Count; i++)
                    {
                        var cfg = payload.fanConfig[i];
                        if (cfg == null) continue;

                        var driven = ProceduralSkeletonDeformer.FindTransformRecursive(modelRoot.transform, cfg.driven);
                        var driverA = ProceduralSkeletonDeformer.FindTransformRecursive(modelRoot.transform, cfg.driverA);
                        var driverB = ProceduralSkeletonDeformer.FindTransformRecursive(modelRoot.transform, cfg.driverB);
                        if (driven == null || driverA == null || driverB == null) continue;

                        deformer.FanConstraints.Add(new ProceduralSkeletonDeformer.FanConstraint
                        {
                            Driven = driven,
                            DriverA = driverA,
                            DriverB = driverB,
                            HalfAngleBias = cfg.halfAngleBias,
                            VolumeScaleFactor = Mathf.Max(0f, cfg.volumeScaleFactor),
                            BindLocalScale = driven.localScale,
                        });
                        addedCount++;
                    }
                }

                if (payload.translateScaleConfig != null)
                {
                    for (int i = 0; i < payload.translateScaleConfig.Count; i++)
                    {
                        var cfg = payload.translateScaleConfig[i];
                        if (cfg == null || string.IsNullOrEmpty(cfg.driver) || cfg.stretchBones == null) continue;

                        var driver = ProceduralSkeletonDeformer.FindTransformRecursive(modelRoot.transform, cfg.driver);
                        if (driver == null) continue;

                        if (!ProceduralSkeletonDeformer.TryParseAxis(cfg.aimAxis, out var axis, out bool negate))
                        {
                            axis = SkeletonDeformAxis.Y;
                            negate = false;
                        }

                        var joints = new List<ProceduralSkeletonDeformer.TranslateScaleJoint>(cfg.stretchBones.Count);
                        for (int j = 0; j < cfg.stretchBones.Count; j++)
                        {
                            var jointTf = ProceduralSkeletonDeformer.FindTransformRecursive(modelRoot.transform, cfg.stretchBones[j]);
                            if (jointTf == null) continue;
                            float stretch = (cfg.stretchFactors != null && j < cfg.stretchFactors.Count) ? cfg.stretchFactors[j] : 0.5f;
                            float scale = (cfg.scaleFactors != null && j < cfg.scaleFactors.Count) ? cfg.scaleFactors[j] : 0f;
                            joints.Add(new ProceduralSkeletonDeformer.TranslateScaleJoint
                            {
                                Joint = jointTf,
                                BindLocalPosition = jointTf.localPosition,
                                BindLocalScale = jointTf.localScale,
                                StretchFactor = stretch,
                                ScaleFactor = scale,
                            });
                        }

                        if (joints.Count > 0)
                        {
                            deformer.TranslateScaleChains.Add(new ProceduralSkeletonDeformer.TranslateScaleChain
                            {
                                Driver = driver,
                                AimAxis = axis,
                                NegateAxis = negate,
                                DriverBindLocalPosition = driver.localPosition,
                                DrivenJoints = joints,
                            });
                            addedCount++;
                        }
                    }
                }
            }

            deformer.CaptureBindPoses(skeletonRoot);
            return addedCount > 0;
        }
    }
}
