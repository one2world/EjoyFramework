//------------------------------------------------------------
// EjoyGame Framework — GamePlay.Unity
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Animations;
using UnityEngine.Playables;

namespace EjoyFramework.GamePlay.Unity.Animation
{
    public enum CharacterLocomotionPhase : byte
    {
        Idle = 0,
        Move = 1,
        Sprint = 2,
        InAir = 3,
    }

    public enum MoveDirection8 : byte
    {
        N = 0,
        NE = 1,
        E = 2,
        SE = 3,
        S = 4,
        SW = 5,
        W = 6,
        NW = 7,
    }

    [Serializable]
    public struct CharacterLocomotionClipSet
    {
        public AnimationClip Idle;
        public AnimationClip MoveN;
        public AnimationClip MoveNE;
        public AnimationClip MoveE;
        public AnimationClip MoveSE;
        public AnimationClip MoveS;
        public AnimationClip MoveSW;
        public AnimationClip MoveW;
        public AnimationClip MoveNW;
        public AnimationClip Sprint;
        public AnimationClip InAir;

        [Header("Aim Pitch Layer")]
        public AnimationClip AimPitchDownToUp;
        public AvatarMask AimPitchMask;
        public bool AimPitchAdditive;

        [Header("Upper Body Overlay Layer")]
        public AvatarMask UpperBodyMask;
        public bool UpperBodyAdditive;

        public static CharacterLocomotionClipSet From4Way(
            AnimationClip idle,
            AnimationClip moveN,
            AnimationClip moveE,
            AnimationClip moveS,
            AnimationClip moveW,
            AnimationClip sprint = null,
            AnimationClip inAir = null)
        {
            return new CharacterLocomotionClipSet
            {
                Idle = idle,
                MoveN = moveN,
                MoveE = moveE,
                MoveS = moveS,
                MoveW = moveW,
                Sprint = sprint,
                InAir = inAir,
            };
        }

        public AnimationClip GetMoveClip(MoveDirection8 dir)
        {
            switch (dir)
            {
                case MoveDirection8.N: return MoveN;
                case MoveDirection8.NE: return MoveNE;
                case MoveDirection8.E: return MoveE;
                case MoveDirection8.SE: return MoveSE;
                case MoveDirection8.S: return MoveS;
                case MoveDirection8.SW: return MoveSW;
                case MoveDirection8.W: return MoveW;
                case MoveDirection8.NW: return MoveNW;
                default: return null;
            }
        }
    }

    [Serializable]
    public struct UpperBodyActionClipEntry
    {
        public int ActionId;
        public AnimationClip Clip;
        public bool Loop;
    }

    /// <summary>
    /// 确定性角色动画采样输入快照（无历史状态依赖，任意 tick 乱序重放均产生完全一致的骨骼变换）。
    /// </summary>
    public struct CharacterPoseInput
    {
        public CharacterLocomotionPhase LocomotionPhase;
        /// <summary>相对角色朝向的水平移动偏航角（度）：0=前(N), +90=右(E), ±180=后(S), -90=左(W)。</summary>
        public float LocalMoveAngleDeg;
        /// <summary>归一化移动速度权重 [0, 1]（0=纯 Idle，1=全速方向移动/冲刺）。</summary>
        public float MoveSpeed01;
        /// <summary>归一化瞄准俯仰角 [0, 1]（0=最低俯角，0.5=水平，1=最高仰角）。</summary>
        public float AimPitch01;
        /// <summary>当前底层移动相位的累计确定性时长（秒）。</summary>
        public float PhaseElapsedSec;
        /// <summary>上半身叠加动作 ID（&lt;= 0 表示无叠加动作）。</summary>
        public int UpperBodyActionId;
        /// <summary>当前上半身动作已播放的确定性时长（秒）。</summary>
        public float UpperBodyElapsedSec;
        /// <summary>显式上半身权重（仅当 <see cref="HasExplicitUpperBodyWeight"/> 为 true 时生效；否则激活时默认 1.0）。</summary>
        public float UpperBodyWeight;
        public bool HasExplicitUpperBodyWeight;

        public float EffectiveUpperBodyWeight
            => UpperBodyActionId <= 0 ? 0f : (HasExplicitUpperBodyWeight ? Mathf.Clamp01(UpperBodyWeight) : 1f);

        public CharacterPoseInput WithUpperBodyWeight(float weight)
        {
            var copy = this;
            copy.UpperBodyWeight = Mathf.Clamp01(weight);
            copy.HasExplicitUpperBodyWeight = true;
            return copy;
        }
    }

    /// <summary>
    /// 基于手动 <see cref="PlayableGraph"/> 的无状态、确定性多层角色动画姿态采样器：
    /// <list type="number">
    /// <item>Layer 0：底层移动混合（<c>Idle</c> + 8 向 <c>Move</c> 自动 4 向退化 + <c>Sprint</c> + <c>InAir</c>）；</item>
    /// <item>Layer 1：躯干瞄准俯仰叠加层（<c>AimPitchDownToUp</c> 片段采样，或脊柱骨骼程序化俯仰旋转补偿）；</item>
    /// <item>Layer 2：上半身 <see cref="AvatarMask"/> 独立动作层（开火/换弹/投掷/近战，不打断下半身步态）。</item>
    /// </list>
    /// 服务端延迟补偿 HitRig 历史姿态回放与客户端第三人称角色渲染可直接共用同一采样入口。
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/GamePlay/Animation/Deterministic Character Pose Sampler")]
    public sealed class DeterministicCharacterPoseSampler : MonoBehaviour, IDisposable
    {
        private const int BaseSlotIdle = 0;
        private const int BaseSlotMoveStart = 1; // 1..8 -> MoveDirection8 (N..NW)
        private const int BaseSlotSprint = 9;
        private const int BaseSlotInAir = 10;
        private const int BaseSlotCount = 11;

        [SerializeField] private Animator m_TargetAnimator = null;
        [SerializeField] private bool m_ForceAlwaysAnimate = true;
        [SerializeField] private CharacterLocomotionClipSet m_LocomotionClips = default;
        [SerializeField] private UpperBodyActionClipEntry[] m_UpperBodyActions = null;

        [Header("Procedural Spine Aim Compensation (Fallback or Additive)")]
        [SerializeField] private Transform[] m_AimSpineBones = null;
        [SerializeField] private float m_MinAimPitchDeg = -60f;
        [SerializeField] private float m_MaxAimPitchDeg = 60f;
        [SerializeField] private Vector3 m_SpineLocalPitchAxis = Vector3.right;
        [SerializeField] private bool m_ApplyProceduralSpineWhenClipPresent = false;

        private PlayableGraph m_Graph;
        private AnimationLayerMixerPlayable m_LayerMixer;
        private AnimationMixerPlayable m_BaseMixer;
        private AnimationClipPlayable m_AimPitchPlayable;
        private AnimationMixerPlayable m_UpperBodyMixer;

        private readonly AnimationClip[] m_BaseClips = new AnimationClip[BaseSlotCount];
        private readonly AnimationClipPlayable[] m_BasePlayables = new AnimationClipPlayable[BaseSlotCount];
        private readonly float[] m_BaseWeights = new float[BaseSlotCount];
        private readonly float[] m_Dir8Weights = new float[8];

        private readonly List<UpperBodySlot> m_UpperBodySlots = new List<UpperBodySlot>(8);
        private readonly Dictionary<int, int> m_UpperBodyIndexById = new Dictionary<int, int>();
        private Quaternion[] m_SpineBindLocalRotations;
        private bool m_Initialized;

        private struct UpperBodySlot
        {
            public int ActionId;
            public AnimationClip Clip;
            public AnimationClipPlayable Playable;
            public bool Loop;
        }

        public Animator TargetAnimator => m_TargetAnimator;
        public bool IsInitialized => m_Initialized && m_Graph.IsValid();
        public int RegisteredUpperBodyActionCount => m_UpperBodySlots.Count;

        private void Awake()
        {
            if (m_TargetAnimator == null)
            {
                m_TargetAnimator = GetComponentInChildren<Animator>();
            }
        }

        private void OnDestroy()
        {
            Dispose();
        }

        public void Dispose()
        {
            m_Initialized = false;
            m_UpperBodySlots.Clear();
            m_UpperBodyIndexById.Clear();
            Array.Clear(m_BaseClips, 0, m_BaseClips.Length);
            Array.Clear(m_BasePlayables, 0, m_BasePlayables.Length);
            if (m_Graph.IsValid())
            {
                m_Graph.Destroy();
            }
        }

        /// <summary>使用指定 <see cref="Animator"/> 与动作集初始化（或重建）内部 <see cref="PlayableGraph"/>。</summary>
        public void Initialize(Animator targetAnimator, in CharacterLocomotionClipSet locomotionClips, IReadOnlyList<UpperBodyActionClipEntry> upperBodyActions = null)
        {
            if (targetAnimator == null)
                throw new ArgumentNullException(nameof(targetAnimator));

            Dispose();
            m_TargetAnimator = targetAnimator;
            m_LocomotionClips = locomotionClips;
            RebuildGraphInternal(upperBodyActions);
        }

        /// <summary>配置程序化脊柱瞄准俯仰补偿骨骼链（当无 AimPitch 动画片段或显式开启叠加时生效）。</summary>
        public void ConfigureProceduralAimSpine(
            Transform[] spineBones,
            float minPitchDeg = -60f,
            float maxPitchDeg = 60f,
            Vector3 localPitchAxis = default,
            bool applyWhenClipPresent = false)
        {
            m_AimSpineBones = spineBones;
            m_MinAimPitchDeg = minPitchDeg;
            m_MaxAimPitchDeg = maxPitchDeg;
            m_SpineLocalPitchAxis = localPitchAxis.sqrMagnitude > 1e-6f ? localPitchAxis.normalized : Vector3.right;
            m_ApplyProceduralSpineWhenClipPresent = applyWhenClipPresent;
            CaptureSpineBindRotations();
        }

        /// <summary>注册或替换上半身独立动作片段（<paramref name="actionId"/> 必须 &gt; 0）。</summary>
        public void RegisterUpperBodyAction(int actionId, AnimationClip clip, bool loop = false)
        {
            if (actionId <= 0)
                throw new ArgumentOutOfRangeException(nameof(actionId), "UpperBodyActionId must be > 0.");
            if (clip == null)
                throw new ArgumentNullException(nameof(clip));

            EnsureInitialized();

            if (m_UpperBodyIndexById.TryGetValue(actionId, out int existingIdx))
            {
                var oldSlot = m_UpperBodySlots[existingIdx];
                m_Graph.Disconnect(m_UpperBodyMixer, existingIdx);
                if (oldSlot.Playable.IsValid())
                {
                    oldSlot.Playable.Destroy();
                }

                var replacement = CreatePausedClipPlayable(clip);
                m_Graph.Connect(replacement, 0, m_UpperBodyMixer, existingIdx);
                m_UpperBodyMixer.SetInputWeight(existingIdx, 0f);
                m_UpperBodySlots[existingIdx] = new UpperBodySlot
                {
                    ActionId = actionId,
                    Clip = clip,
                    Playable = replacement,
                    Loop = loop,
                };
                return;
            }

            int newIdx = m_UpperBodySlots.Count;
            m_UpperBodyMixer.SetInputCount(newIdx + 1);
            var playable = CreatePausedClipPlayable(clip);
            m_Graph.Connect(playable, 0, m_UpperBodyMixer, newIdx);
            m_UpperBodyMixer.SetInputWeight(newIdx, 0f);
            m_UpperBodySlots.Add(new UpperBodySlot
            {
                ActionId = actionId,
                Clip = clip,
                Playable = playable,
                Loop = loop,
            });
            m_UpperBodyIndexById[actionId] = newIdx;
        }

        /// <summary>
        /// 按输入快照一次性无状态评估三层 <see cref="PlayableGraph"/> 并驱动骨骼变换更新。
        /// 零 GC、零跨帧状态累积。
        /// </summary>
        public void EvaluatePose(in CharacterPoseInput input)
        {
            EnsureInitialized();
            RestoreSpineBindRotations();

            // 1. Layer 0: Base locomotion weights & deterministic clip timestamps
            ComputeBaseLayerWeights(in input);
            for (int i = 0; i < BaseSlotCount; i++)
            {
                float w = m_BaseWeights[i];
                if (!m_BasePlayables[i].IsValid())
                {
                    m_BaseMixer.SetInputWeight(i, 0f);
                    continue;
                }

                m_BaseMixer.SetInputWeight(i, w);
                if (w > 0f)
                {
                    bool loopClip = i != BaseSlotInAir || m_BaseClips[i].isLooping;
                    double sampleTime = ComputeClipSampleTime(m_BaseClips[i], input.PhaseElapsedSec, loopClip);
                    SetPlayableTimeStateless(m_BasePlayables[i], sampleTime);
                }
            }
            m_LayerMixer.SetInputWeight(0, 1f);

            // 2. Layer 1: Aim pitch clip layer
            float pitch01 = Mathf.Clamp01(input.AimPitch01);
            bool hasAimClip = m_AimPitchPlayable.IsValid() && m_LocomotionClips.AimPitchDownToUp != null;
            if (hasAimClip)
            {
                float len = Mathf.Max(0f, m_LocomotionClips.AimPitchDownToUp.length);
                SetPlayableTimeStateless(m_AimPitchPlayable, pitch01 * len);
                m_LayerMixer.SetInputWeight(1, 1f);
            }
            else
            {
                m_LayerMixer.SetInputWeight(1, 0f);
            }

            // 3. Layer 2: Upper-body action mask overlay
            int activeUbSlot = -1;
            if (input.UpperBodyActionId > 0 && m_UpperBodyIndexById.TryGetValue(input.UpperBodyActionId, out int slotIdx))
            {
                activeUbSlot = slotIdx;
            }

            int ubCount = m_UpperBodySlots.Count;
            for (int i = 0; i < ubCount; i++)
            {
                if (i == activeUbSlot)
                {
                    var slot = m_UpperBodySlots[i];
                    double ubTime = ComputeClipSampleTime(slot.Clip, input.UpperBodyElapsedSec, slot.Loop);
                    SetPlayableTimeStateless(slot.Playable, ubTime);
                    m_UpperBodyMixer.SetInputWeight(i, 1f);
                }
                else
                {
                    m_UpperBodyMixer.SetInputWeight(i, 0f);
                }
            }
            m_LayerMixer.SetInputWeight(2, activeUbSlot >= 0 ? input.EffectiveUpperBodyWeight : 0f);

            // 4. Evaluate PlayableGraph synchronously with zero delta advancement
            m_Graph.Evaluate(0f);

            // 5. Optional procedural spine pitch compensation
            if ((!hasAimClip || m_ApplyProceduralSpineWhenClipPresent) &&
                m_AimSpineBones != null &&
                m_AimSpineBones.Length > 0)
            {
                ApplyProceduralSpinePitch(pitch01);
            }
        }

        /// <summary>
        /// 计算 8 方向移动扇区插值权重；若斜向（NE/SE/SW/NW）片段缺失，自动等权退化到相邻正交四方向（N/E/S/W）。
        /// </summary>
        public static void ComputeDirectionalWeights8(
            float localMoveAngleDeg,
            bool hasNE,
            bool hasE,
            bool hasSE,
            bool hasS,
            bool hasSW,
            bool hasW,
            bool hasNW,
            float[] outWeights8)
        {
            if (outWeights8 == null || outWeights8.Length < 8)
                throw new ArgumentException("outWeights8 must have length >= 8.", nameof(outWeights8));

            Array.Clear(outWeights8, 0, 8);

            float normalized = Mathf.Repeat(localMoveAngleDeg, 360f);
            float sectorPos = normalized / 45f;
            int idxA = ((int)Mathf.Floor(sectorPos)) & 7;
            int idxB = (idxA + 1) & 7;
            float frac = sectorPos - Mathf.Floor(sectorPos);

            outWeights8[idxA] += 1f - frac;
            outWeights8[idxB] += frac;

            // Diagonal -> adjacent cardinal 4-way degradation
            if (!hasNE && outWeights8[1] > 0f) { float w = outWeights8[1]; outWeights8[1] = 0f; outWeights8[0] += 0.5f * w; outWeights8[2] += 0.5f * w; }
            if (!hasSE && outWeights8[3] > 0f) { float w = outWeights8[3]; outWeights8[3] = 0f; outWeights8[2] += 0.5f * w; outWeights8[4] += 0.5f * w; }
            if (!hasSW && outWeights8[5] > 0f) { float w = outWeights8[5]; outWeights8[5] = 0f; outWeights8[4] += 0.5f * w; outWeights8[6] += 0.5f * w; }
            if (!hasNW && outWeights8[7] > 0f) { float w = outWeights8[7]; outWeights8[7] = 0f; outWeights8[6] += 0.5f * w; outWeights8[0] += 0.5f * w; }

            // Missing cardinal fallback to forward (N)
            if (!hasE && outWeights8[2] > 0f) { outWeights8[0] += outWeights8[2]; outWeights8[2] = 0f; }
            if (!hasS && outWeights8[4] > 0f) { outWeights8[0] += outWeights8[4]; outWeights8[4] = 0f; }
            if (!hasW && outWeights8[6] > 0f) { outWeights8[0] += outWeights8[6]; outWeights8[6] = 0f; }
        }

        private void EnsureInitialized()
        {
            if (m_Initialized && m_Graph.IsValid()) return;
            if (m_TargetAnimator == null)
            {
                m_TargetAnimator = GetComponentInChildren<Animator>();
            }
            if (m_TargetAnimator == null)
            {
                throw new InvalidOperationException("DeterministicCharacterPoseSampler requires a target Animator.");
            }
            RebuildGraphInternal(m_UpperBodyActions);
        }

        private void RebuildGraphInternal(IReadOnlyList<UpperBodyActionClipEntry> upperBodyActions)
        {
            if (m_ForceAlwaysAnimate)
            {
                m_TargetAnimator.cullingMode = AnimatorCullingMode.AlwaysAnimate;
            }

            CaptureSpineBindRotations();

            m_Graph = PlayableGraph.Create(m_TargetAnimator.name + "_DeterministicPose");
            m_Graph.SetTimeUpdateMode(DirectorUpdateMode.Manual);

            m_LayerMixer = AnimationLayerMixerPlayable.Create(m_Graph, 3);

            // Layer 0: Base locomotion
            m_BaseMixer = AnimationMixerPlayable.Create(m_Graph, BaseSlotCount);
            BindBaseSlot(BaseSlotIdle, m_LocomotionClips.Idle);
            for (int d = 0; d < 8; d++)
            {
                BindBaseSlot(BaseSlotMoveStart + d, m_LocomotionClips.GetMoveClip((MoveDirection8)d));
            }
            BindBaseSlot(BaseSlotSprint, m_LocomotionClips.Sprint);
            BindBaseSlot(BaseSlotInAir, m_LocomotionClips.InAir);

            m_Graph.Connect(m_BaseMixer, 0, m_LayerMixer, 0);
            m_LayerMixer.SetLayerAdditive(0u, false);
            m_LayerMixer.SetInputWeight(0, 1f);

            // Layer 1: Aim pitch
            if (m_LocomotionClips.AimPitchDownToUp != null)
            {
                m_AimPitchPlayable = CreatePausedClipPlayable(m_LocomotionClips.AimPitchDownToUp);
                m_Graph.Connect(m_AimPitchPlayable, 0, m_LayerMixer, 1);
                m_LayerMixer.SetLayerAdditive(1u, m_LocomotionClips.AimPitchAdditive);
                if (m_LocomotionClips.AimPitchMask != null)
                {
                    m_LayerMixer.SetLayerMaskFromAvatarMask(1u, m_LocomotionClips.AimPitchMask);
                }
            }
            m_LayerMixer.SetInputWeight(1, 0f);

            // Layer 2: Upper-body mask overlay
            m_UpperBodyMixer = AnimationMixerPlayable.Create(m_Graph, 0);
            m_Graph.Connect(m_UpperBodyMixer, 0, m_LayerMixer, 2);
            m_LayerMixer.SetLayerAdditive(2u, m_LocomotionClips.UpperBodyAdditive);
            if (m_LocomotionClips.UpperBodyMask != null)
            {
                m_LayerMixer.SetLayerMaskFromAvatarMask(2u, m_LocomotionClips.UpperBodyMask);
            }
            m_LayerMixer.SetInputWeight(2, 0f);

            var output = AnimationPlayableOutput.Create(m_Graph, "DeterministicPoseOutput", m_TargetAnimator);
            output.SetSourcePlayable(m_LayerMixer);

            m_Initialized = true;

            if (upperBodyActions != null)
            {
                for (int i = 0; i < upperBodyActions.Count; i++)
                {
                    var entry = upperBodyActions[i];
                    if (entry.ActionId > 0 && entry.Clip != null)
                    {
                        RegisterUpperBodyAction(entry.ActionId, entry.Clip, entry.Loop);
                    }
                }
            }
        }

        private void BindBaseSlot(int slot, AnimationClip clip)
        {
            m_BaseClips[slot] = clip;
            if (clip == null)
            {
                m_BasePlayables[slot] = default;
                return;
            }
            var playable = CreatePausedClipPlayable(clip);
            m_BasePlayables[slot] = playable;
            m_Graph.Connect(playable, 0, m_BaseMixer, slot);
            m_BaseMixer.SetInputWeight(slot, 0f);
        }

        private AnimationClipPlayable CreatePausedClipPlayable(AnimationClip clip)
        {
            var playable = AnimationClipPlayable.Create(m_Graph, clip);
            playable.SetSpeed(0.0);
            playable.SetApplyFootIK(false);
            playable.SetApplyPlayableIK(false);
            return playable;
        }

        private void ComputeBaseLayerWeights(in CharacterPoseInput input)
        {
            Array.Clear(m_BaseWeights, 0, BaseSlotCount);

            switch (input.LocomotionPhase)
            {
                case CharacterLocomotionPhase.InAir:
                    if (m_BaseClips[BaseSlotInAir] != null)
                    {
                        m_BaseWeights[BaseSlotInAir] = 1f;
                    }
                    else
                    {
                        SetFallbackIdleWeight(1f);
                    }
                    return;

                case CharacterLocomotionPhase.Sprint:
                    if (m_BaseClips[BaseSlotSprint] != null)
                    {
                        float sprintWeight = Mathf.Clamp01(input.MoveSpeed01);
                        m_BaseWeights[BaseSlotSprint] = sprintWeight;
                        SetFallbackIdleWeight(1f - sprintWeight);
                        return;
                    }
                    goto case CharacterLocomotionPhase.Move;

                case CharacterLocomotionPhase.Move:
                    float moveWeight = Mathf.Clamp01(input.MoveSpeed01);
                    SetFallbackIdleWeight(1f - moveWeight);
                    if (moveWeight <= 0f) return;

                    if (m_BaseClips[BaseSlotMoveStart] == null)
                    {
                        // No MoveN assigned at all; keep remaining weight on Idle if present
                        SetFallbackIdleWeight(1f);
                        return;
                    }

                    ComputeDirectionalWeights8(
                        input.LocalMoveAngleDeg,
                        m_BaseClips[BaseSlotMoveStart + (int)MoveDirection8.NE] != null,
                        m_BaseClips[BaseSlotMoveStart + (int)MoveDirection8.E] != null,
                        m_BaseClips[BaseSlotMoveStart + (int)MoveDirection8.SE] != null,
                        m_BaseClips[BaseSlotMoveStart + (int)MoveDirection8.S] != null,
                        m_BaseClips[BaseSlotMoveStart + (int)MoveDirection8.SW] != null,
                        m_BaseClips[BaseSlotMoveStart + (int)MoveDirection8.W] != null,
                        m_BaseClips[BaseSlotMoveStart + (int)MoveDirection8.NW] != null,
                        m_Dir8Weights);

                    for (int d = 0; d < 8; d++)
                    {
                        m_BaseWeights[BaseSlotMoveStart + d] += m_Dir8Weights[d] * moveWeight;
                    }
                    return;

                default:
                    SetFallbackIdleWeight(1f);
                    return;
            }
        }

        private void SetFallbackIdleWeight(float weight)
        {
            if (weight <= 0f) return;
            if (m_BaseClips[BaseSlotIdle] != null)
            {
                m_BaseWeights[BaseSlotIdle] = weight;
            }
            else if (m_BaseClips[BaseSlotMoveStart] != null)
            {
                m_BaseWeights[BaseSlotMoveStart] += weight;
            }
        }

        private static double ComputeClipSampleTime(AnimationClip clip, float elapsedSec, bool loop)
        {
            if (clip == null) return 0.0;
            float length = clip.length;
            if (length <= 1e-6f) return 0.0;
            if (!float.IsFinite(elapsedSec)) return 0.0;

            if (loop)
            {
                float wrapped = elapsedSec % length;
                if (wrapped < 0f) wrapped += length;
                return wrapped;
            }

            return Mathf.Clamp(elapsedSec, 0f, length);
        }

        private static void SetPlayableTimeStateless(AnimationClipPlayable playable, double sampleTime)
        {
            // Calling SetTime twice synchronizes both previousTime and currentTime in Unity Playables,
            // preventing synthetic root-motion deltas or event sweeps across out-of-order historical rewinds.
            playable.SetDone(false);
            playable.SetTime(sampleTime);
            playable.SetTime(sampleTime);
        }

        private void CaptureSpineBindRotations()
        {
            if (m_AimSpineBones == null || m_AimSpineBones.Length == 0)
            {
                m_SpineBindLocalRotations = null;
                return;
            }

            m_SpineBindLocalRotations = new Quaternion[m_AimSpineBones.Length];
            for (int i = 0; i < m_AimSpineBones.Length; i++)
            {
                m_SpineBindLocalRotations[i] = m_AimSpineBones[i] != null
                    ? m_AimSpineBones[i].localRotation
                    : Quaternion.identity;
            }
        }

        private void RestoreSpineBindRotations()
        {
            if (m_AimSpineBones == null || m_SpineBindLocalRotations == null) return;
            int count = Mathf.Min(m_AimSpineBones.Length, m_SpineBindLocalRotations.Length);
            for (int i = 0; i < count; i++)
            {
                if (m_AimSpineBones[i] != null)
                {
                    m_AimSpineBones[i].localRotation = m_SpineBindLocalRotations[i];
                }
            }
        }

        private void ApplyProceduralSpinePitch(float pitch01)
        {
            int validBones = 0;
            for (int i = 0; i < m_AimSpineBones.Length; i++)
            {
                if (m_AimSpineBones[i] != null) validBones++;
            }
            if (validBones == 0) return;

            Vector3 axis = m_SpineLocalPitchAxis.sqrMagnitude > 1e-6f ? m_SpineLocalPitchAxis.normalized : Vector3.right;
            float totalPitchDeg = Mathf.Lerp(m_MinAimPitchDeg, m_MaxAimPitchDeg, pitch01);
            Quaternion perBoneDelta = Quaternion.AngleAxis(totalPitchDeg / validBones, axis);

            for (int i = 0; i < m_AimSpineBones.Length; i++)
            {
                var bone = m_AimSpineBones[i];
                if (bone != null)
                {
                    bone.localRotation = bone.localRotation * perBoneDelta;
                }
            }
        }
    }
}
