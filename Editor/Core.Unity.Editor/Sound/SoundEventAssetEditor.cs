//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor
{
    /// <summary>
    /// <see cref="SoundEventAsset"/> 自定义 Inspector：
    ///   • 配置静态校验（空切片池、空元素、音量/音调与 3D 最小/最大距离配置异常提示）。
    ///   • 免进 PlayMode 一键随机采样试听与停止（自动回收隐藏预览音源，零场景污染）。
    /// </summary>
    [CustomEditor(typeof(SoundEventAsset))]
    public sealed class SoundEventAssetEditor : UnityEditor.Editor
    {
        private AudioSource m_PreviewSource;
        private string m_LastPreviewInfo;

        private void OnDisable()
        {
            DestroyPreviewSource();
        }

        public override void OnInspectorGUI()
        {
            var asset = (SoundEventAsset)target;

            DrawValidationWarnings(asset);
            DrawDefaultInspector();

            EditorGUILayout.Space(8f);
            EditorGUILayout.BeginVertical(EditorStyles.helpBox);
            EditorGUILayout.LabelField("Editor Audition (Randomized Sample)", EditorStyles.boldLabel);

            using (new EditorGUILayout.HorizontalScope())
            {
                if (GUILayout.Button("▶ Preview Randomized Event", GUILayout.Height(26f)))
                {
                    PreviewOnce(asset);
                }

                using (new EditorGUI.DisabledScope(m_PreviewSource == null || !m_PreviewSource.isPlaying))
                {
                    if (GUILayout.Button("■ Stop", GUILayout.Width(80f), GUILayout.Height(26f)))
                    {
                        if (m_PreviewSource != null) m_PreviewSource.Stop();
                    }
                }
            }

            if (!string.IsNullOrEmpty(m_LastPreviewInfo))
            {
                EditorGUILayout.LabelField(m_LastPreviewInfo, EditorStyles.miniLabel);
            }
            EditorGUILayout.EndVertical();
        }

        private static void DrawValidationWarnings(SoundEventAsset asset)
        {
            if (asset == null) return;

            AudioClip[] clips = asset.Clips;
            int validClips = 0;
            int nullSlots = 0;
            if (clips != null)
            {
                for (int i = 0; i < clips.Length; i++)
                {
                    if (clips[i] != null) validClips++;
                    else nullSlots++;
                }
            }

            if (validClips == 0)
            {
                EditorGUILayout.HelpBox("Clips 切片池为空，运行时调用 PlayEvent 将静默跳过。", MessageType.Warning);
            }
            else if (nullSlots > 0)
            {
                EditorGUILayout.HelpBox("Clips 数组中包含 " + nullSlots + " 个空槽位（运行时会自动跳过，建议清理）。", MessageType.Info);
            }

            if (string.IsNullOrWhiteSpace(asset.SoundGroupName))
            {
                EditorGUILayout.HelpBox("SoundGroupName 为空，无法路由到目标混音组。", MessageType.Error);
            }

            if (asset.Is3D && asset.MinDistance > asset.MaxDistance)
            {
                EditorGUILayout.HelpBox("3D 衰减参数异常：MinDistance 大于 MaxDistance。", MessageType.Warning);
            }
        }

        private void PreviewOnce(SoundEventAsset asset)
        {
            AudioClip clip = asset.SelectNextClip();
            if (clip == null)
            {
                m_LastPreviewInfo = "No valid AudioClip to preview.";
                return;
            }

            EnsurePreviewSource();
            float vol = asset.SampleVolume();
            float pitch = asset.SamplePitch();

            m_PreviewSource.Stop();
            m_PreviewSource.clip = clip;
            m_PreviewSource.volume = vol;
            m_PreviewSource.pitch = pitch;
            m_PreviewSource.spatialBlend = 0f;
            m_PreviewSource.loop = false;
            m_PreviewSource.Play();

            m_LastPreviewInfo = string.Format("Playing '{0}'  |  Vol={1:F2}  |  Pitch={2:F2}", clip.name, vol, pitch);
            Repaint();
        }

        private void EnsurePreviewSource()
        {
            if (m_PreviewSource != null) return;
            var go = EditorUtility.CreateGameObjectWithHideFlags(
                "__EjoySoundEventPreview__",
                HideFlags.HideAndDontSave,
                typeof(AudioSource));
            m_PreviewSource = go.GetComponent<AudioSource>();
            m_PreviewSource.playOnAwake = false;
        }

        private void DestroyPreviewSource()
        {
            if (m_PreviewSource != null)
            {
                m_PreviewSource.Stop();
                if (m_PreviewSource.gameObject != null)
                {
                    DestroyImmediate(m_PreviewSource.gameObject);
                }
                m_PreviewSource = null;
            }
        }
    }
}
