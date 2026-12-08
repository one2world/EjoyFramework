//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.Core.Sound;
using EjoyFramework.Core.Streaming;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 音频事件配置资产（SoundBank 核心单元）。
    /// 将音效策划/音频师关心的多变体随机切片、随机音量/音调区间、2D/3D 空间衰减曲线、
    /// 同屏触发冷却（Cooldown）与最大并发上限（MaxConcurrent）从业务代码中彻底剥离。
    /// 业务层只需引用一个 <see cref="SoundEventAsset"/> 并调用 <c>SoundComponent.PlayEvent(asset, pos)</c>。
    /// </summary>
    [CreateAssetMenu(fileName = "NewSoundEvent", menuName = "EjoyFramework/Audio/Sound Event")]
    public sealed class SoundEventAsset : ScriptableObject
    {
        [Header("Routing")]
        [SerializeField]
        [Tooltip("目标声音组名称（如 SFX / BGM / UI / Voice）")]
        private string m_SoundGroupName = "SFX";

        [SerializeField]
        [Tooltip("若运行时目标声音组尚未在 SoundComponent 注册，是否自动按默认音量创建")]
        private bool m_AutoCreateGroupIfMissing = true;

        [SerializeField]
        private int m_Priority = 0;

        [Header("Audio Clips (Randomized Pool)")]
        [SerializeField]
        [Tooltip("候选音频切片池。配置多个切片时自动随机抽取，并避免连续两次命中同一切片")]
        private AudioClip[] m_Clips = Array.Empty<AudioClip>();

        [Header("Playback & Randomization")]
        [SerializeField]
        [Tooltip("随机音量区间 [Min, Max]")]
        private Vector2 m_VolumeRange = new Vector2(1f, 1f);

        [SerializeField]
        [Tooltip("随机音调区间 [Min, Max]")]
        private Vector2 m_PitchRange = new Vector2(1f, 1f);

        [SerializeField]
        private bool m_Loop = false;

        [SerializeField]
        [Min(0f)]
        private float m_FadeInSeconds = 0f;

        [Header("3D Spatial Settings")]
        [SerializeField]
        private bool m_Is3D = false;

        [SerializeField]
        [Range(0f, 1f)]
        private float m_SpatialBlend = 1f;

        [SerializeField]
        [Min(0.01f)]
        private float m_MinDistance = 1f;

        [SerializeField]
        [Min(0.1f)]
        private float m_MaxDistance = 50f;

        [SerializeField]
        private SoundRolloffMode m_RolloffMode = SoundRolloffMode.Logarithmic;

        [Header("Throttling & Voice Limiting")]
        [SerializeField]
        [Min(0f)]
        [Tooltip("两次触发间的最小冷却间隔（秒）；0 表示不限频")]
        private float m_CooldownSeconds = 0f;

        [SerializeField]
        [Min(0)]
        [Tooltip("该音频事件同时在播的最大声道数；0 表示不限制")]
        private int m_MaxConcurrent = 0;

        [NonSerialized]
        private int m_LastClipIndex = -1;

        [NonSerialized]
        private float m_LastPlayTime = -999999f;

        [NonSerialized]
        private List<int> m_ActiveSerialIds;

        public string SoundGroupName
        {
            get { return m_SoundGroupName; }
            set { m_SoundGroupName = string.IsNullOrEmpty(value) ? "SFX" : value; }
        }

        public bool AutoCreateGroupIfMissing
        {
            get { return m_AutoCreateGroupIfMissing; }
            set { m_AutoCreateGroupIfMissing = value; }
        }

        public int Priority
        {
            get { return m_Priority; }
            set { m_Priority = value; }
        }

        public AudioClip[] Clips
        {
            get { return m_Clips; }
            set { m_Clips = value ?? Array.Empty<AudioClip>(); }
        }

        public Vector2 VolumeRange
        {
            get { return m_VolumeRange; }
            set { m_VolumeRange = value; }
        }

        public Vector2 PitchRange
        {
            get { return m_PitchRange; }
            set { m_PitchRange = value; }
        }

        public bool Loop
        {
            get { return m_Loop; }
            set { m_Loop = value; }
        }

        public float FadeInSeconds
        {
            get { return m_FadeInSeconds; }
            set { m_FadeInSeconds = Mathf.Max(0f, value); }
        }

        public bool Is3D
        {
            get { return m_Is3D; }
            set { m_Is3D = value; }
        }

        public float SpatialBlend
        {
            get { return m_SpatialBlend; }
            set { m_SpatialBlend = Mathf.Clamp01(value); }
        }

        public float MinDistance
        {
            get { return m_MinDistance; }
            set { m_MinDistance = Mathf.Max(0.01f, value); }
        }

        public float MaxDistance
        {
            get { return m_MaxDistance; }
            set { m_MaxDistance = Mathf.Max(m_MinDistance, value); }
        }

        public SoundRolloffMode RolloffMode
        {
            get { return m_RolloffMode; }
            set { m_RolloffMode = value; }
        }

        public float CooldownSeconds
        {
            get { return m_CooldownSeconds; }
            set { m_CooldownSeconds = Mathf.Max(0f, value); }
        }

        public int MaxConcurrent
        {
            get { return m_MaxConcurrent; }
            set { m_MaxConcurrent = Mathf.Max(0, value); }
        }

        private void OnEnable()
        {
            ResetRuntimeState();
        }

        /// <summary>
        /// 重置运行时冷却、随机去重与并发跟踪状态（兼容关闭 Domain Reload 的进出 PlayMode 及单元测试）。
        /// </summary>
        public void ResetRuntimeState()
        {
            m_LastClipIndex = -1;
            m_LastPlayTime = -999999f;
            if (m_ActiveSerialIds != null)
            {
                m_ActiveSerialIds.Clear();
            }
        }

        /// <summary>
        /// 从切片池中抽取下一条有效 <see cref="AudioClip"/>（多切片时自动规避连续重复）。
        /// </summary>
        public AudioClip SelectNextClip()
        {
            if (m_Clips == null || m_Clips.Length == 0) return null;

            int validCount = 0;
            int singleValidIndex = -1;
            for (int i = 0; i < m_Clips.Length; i++)
            {
                if (m_Clips[i] != null)
                {
                    validCount++;
                    singleValidIndex = i;
                }
            }

            if (validCount == 0) return null;
            if (validCount == 1)
            {
                m_LastClipIndex = singleValidIndex;
                return m_Clips[singleValidIndex];
            }

            int pickOffset = UnityEngine.Random.Range(0, validCount - 1);
            int currentValid = 0;
            for (int i = 0; i < m_Clips.Length; i++)
            {
                if (m_Clips[i] == null || i == m_LastClipIndex) continue;
                if (currentValid == pickOffset)
                {
                    m_LastClipIndex = i;
                    return m_Clips[i];
                }
                currentValid++;
            }

            // 兜底（m_LastClipIndex 初次为 -1 时）
            int fallbackOffset = UnityEngine.Random.Range(0, validCount);
            currentValid = 0;
            for (int i = 0; i < m_Clips.Length; i++)
            {
                if (m_Clips[i] == null) continue;
                if (currentValid == fallbackOffset)
                {
                    m_LastClipIndex = i;
                    return m_Clips[i];
                }
                currentValid++;
            }

            return m_Clips[singleValidIndex];
        }

        /// <summary>按配置的随机音量区间采样一次音量。</summary>
        public float SampleVolume()
        {
            float min = Mathf.Min(m_VolumeRange.x, m_VolumeRange.y);
            float max = Mathf.Max(m_VolumeRange.x, m_VolumeRange.y);
            return Mathf.Clamp(Mathf.Approximately(min, max) ? min : UnityEngine.Random.Range(min, max), 0f, 1f);
        }

        /// <summary>按配置的随机音调区间采样一次音调。</summary>
        public float SamplePitch()
        {
            float min = Mathf.Min(m_PitchRange.x, m_PitchRange.y);
            float max = Mathf.Max(m_PitchRange.x, m_PitchRange.y);
            return Mathf.Approximately(min, max) ? min : UnityEngine.Random.Range(min, max);
        }

        /// <summary>
        /// 通过底层 <see cref="ISoundManager"/> 播放当前音频事件。
        /// 命中冷却或超过最大并发数时安静返回 0。
        /// </summary>
        public int Play(
            ISoundManager soundManager,
            ISoundPlaybackInspector playbackInspector = null,
            Vector3 worldPosition = default,
            float? currentTimeOverride = null,
            object userData = null)
        {
            if (soundManager == null) throw new ArgumentNullException(nameof(soundManager));
            if (string.IsNullOrEmpty(m_SoundGroupName)) return 0;

            float now = currentTimeOverride ?? Time.unscaledTime;
            if (m_CooldownSeconds > 0f && (now - m_LastPlayTime) < m_CooldownSeconds)
            {
                return 0;
            }

            if (m_MaxConcurrent > 0)
            {
                PruneInactiveSerials(playbackInspector);
                if (m_ActiveSerialIds != null && m_ActiveSerialIds.Count >= m_MaxConcurrent)
                {
                    return 0;
                }
            }

            AudioClip clip = SelectNextClip();
            if (clip == null) return 0;

            if (!soundManager.HasSoundGroup(m_SoundGroupName))
            {
                if (!m_AutoCreateGroupIfMissing) return 0;
                soundManager.AddSoundGroup(m_SoundGroupName, null);
            }

            PlaySoundParams p = PlaySoundParams.Create();
            p.Loop = m_Loop;
            p.Volume = SampleVolume();
            p.Pitch = SamplePitch();
            p.FadeInSeconds = m_FadeInSeconds;
            p.Priority = m_Priority;
            p.Is3D = m_Is3D;
            p.SpatialBlend = m_Is3D ? m_SpatialBlend : 0f;
            p.MinDistance = Mathf.Max(0.01f, m_MinDistance);
            p.MaxDistance = Mathf.Max(p.MinDistance, m_MaxDistance);
            p.RolloffMode = m_RolloffMode;
            p.Position = new Vector3Lite(worldPosition.x, worldPosition.y, worldPosition.z);

            int serialId = soundManager.PlaySoundClip(clip, m_SoundGroupName, m_Priority, p, userData);
            if (serialId > 0)
            {
                m_LastPlayTime = now;
                if (m_MaxConcurrent > 0)
                {
                    if (m_ActiveSerialIds == null) m_ActiveSerialIds = new List<int>(m_MaxConcurrent);
                    m_ActiveSerialIds.Add(serialId);
                }
            }

            return serialId;
        }

        private void PruneInactiveSerials(ISoundPlaybackInspector inspector)
        {
            if (m_ActiveSerialIds == null || m_ActiveSerialIds.Count == 0) return;
            if (inspector == null)
            {
                // 无状态探针时无法感知自然播完，清空历史记录以免永久阻塞后续触发
                m_ActiveSerialIds.Clear();
                return;
            }

            for (int i = m_ActiveSerialIds.Count - 1; i >= 0; i--)
            {
                if (!inspector.IsSoundActive(m_ActiveSerialIds[i]))
                {
                    m_ActiveSerialIds.RemoveAt(i);
                }
            }
        }
    }
}
