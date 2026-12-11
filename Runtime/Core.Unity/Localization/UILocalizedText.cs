//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.Core.Localization;
using TMPro;
using UnityEngine;
using UnityEngine.UI;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 静态 UI 多语言文本组件。
    /// 挂在含 <see cref="TMP_Text"/> 或 <see cref="Text"/> 的节点上并填写 <see cref="Key"/>，
    /// 即可在界面打开、字典加载完成或运行时切换语言时自动刷新译文，无需在每个 ViewModel 中重复定义静态标题属性。
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/UI/Localized Text")]
    public sealed class UILocalizedText : MonoBehaviour
    {
        private static readonly HashSet<UILocalizedText> s_ActiveInstances = new HashSet<UILocalizedText>();
        private static readonly List<UILocalizedText> s_NotifyBuffer = new List<UILocalizedText>();
        private static readonly Predicate<UILocalizedText> s_IsDestroyed = item => item == null;

        [SerializeField]
        [Tooltip("多语言字典 Key（可被 LocalizationKeyExtractor 自动从 Prefab 提取）")]
        private string m_Key = string.Empty;

        [SerializeField]
        [Tooltip("OnEnable 时是否立即查询字典刷新文本")]
        private bool m_RefreshOnEnable = true;

        [SerializeField]
        [Tooltip("字典尚未加载（条目数为 0）时是否保留美术在 Prefab 上填写的默认占位文本")]
        private bool m_KeepDesignTextWhenDictionaryEmpty = true;

        private TMP_Text m_TmpText;
        private Text m_LegacyText;
        private bool m_TargetsResolved;
        private object[] m_FormatArgs;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        private static void ResetStaticRegistry()
        {
            s_ActiveInstances.Clear();
            s_NotifyBuffer.Clear();
        }

        /// <summary>多语言字典 Key。运行时修改会立即触发刷新。</summary>
        public string Key
        {
            get { return m_Key; }
            set
            {
                string next = value ?? string.Empty;
                if (string.Equals(m_Key, next, StringComparison.Ordinal)) return;
                m_Key = next;
                if (isActiveAndEnabled) Refresh();
            }
        }

        /// <summary>当前激活在场的 <see cref="UILocalizedText"/> 实例数。</summary>
        public static int ActiveCount
        {
            get { return s_ActiveInstances.Count; }
        }

        /// <summary>
        /// 通知所有在场激活的 <see cref="UILocalizedText"/> 重新拉取当前语言字典并刷新 UI。
        /// <see cref="LocalizationComponent"/> 在语言变更或字典加载完成后会自动调用此方法。
        /// </summary>
        public static void NotifyLanguageChanged()
        {
            if (s_ActiveInstances.Count == 0) return;

            s_NotifyBuffer.Clear();
            foreach (UILocalizedText item in s_ActiveInstances)
            {
                if (item != null) s_NotifyBuffer.Add(item);
            }
            // Prune destroyed instances whose OnDisable never ran (e.g. objects destroyed outside Play Mode).
            s_ActiveInstances.RemoveWhere(s_IsDestroyed);

            for (int i = 0; i < s_NotifyBuffer.Count; i++)
            {
                UILocalizedText item = s_NotifyBuffer[i];
                if (item != null && item.isActiveAndEnabled)
                {
                    item.Refresh();
                }
            }
            s_NotifyBuffer.Clear();
        }

        /// <summary>
        /// 设置可选格式化参数并立即刷新（例如模板为 <c>"Lv.{0}"</c>）。传 <c>null</c> 或空数组恢复纯文本查询。
        /// </summary>
        public void SetFormatArgs(params object[] args)
        {
            m_FormatArgs = (args != null && args.Length > 0) ? args : null;
            if (isActiveAndEnabled) Refresh();
        }

        private void OnEnable()
        {
            s_ActiveInstances.Add(this);
            if (m_RefreshOnEnable)
            {
                Refresh();
            }
        }

        private void OnDisable()
        {
            s_ActiveInstances.Remove(this);
        }

        private void OnDestroy()
        {
            s_ActiveInstances.Remove(this);
        }

        /// <summary>
        /// 立即从 <see cref="ILocalizationManager"/> 查询当前 <see cref="Key"/> 并写入同节点的 TMP_Text 或 Legacy Text。
        /// </summary>
        public void Refresh()
        {
            // Self-heal registration: components refreshed while active (including ones added without an
            // OnEnable callback, such as editor tooling) must also receive language-change notifications.
            if (isActiveAndEnabled) s_ActiveInstances.Add(this);
            if (string.IsNullOrEmpty(m_Key)) return;

            ILocalizationManager loc = Framework.GetModule<ILocalizationManager>();
            if (loc == null) return;

            if (m_KeepDesignTextWhenDictionaryEmpty && loc.DictionaryCount == 0)
            {
                return;
            }

            ResolveTextTargets();
            if (m_TmpText == null && m_LegacyText == null) return;

            string translated = m_FormatArgs != null
                ? loc.GetString(m_Key, m_FormatArgs)
                : loc.GetString(m_Key);

            if (m_TmpText != null)
            {
                m_TmpText.text = translated;
            }
            else if (m_LegacyText != null)
            {
                m_LegacyText.text = translated;
            }
        }

        private void ResolveTextTargets()
        {
            if (m_TargetsResolved) return;
            m_TargetsResolved = true;
            m_TmpText = GetComponent<TMP_Text>();
            if (m_TmpText == null)
            {
                m_LegacyText = GetComponent<Text>();
            }
        }
    }
}
