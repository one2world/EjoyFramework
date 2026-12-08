//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using EjoyFramework.Core.UI.Mvvm;
using TMPro;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// TextMeshPro 输入框零反射双向绑定器：ViewModel <c>string</c> ↔ <see cref="TMP_InputField.text"/>。
    /// 默认 <see cref="BindingMode.TwoWay"/>，支持 <see cref="UpdateOnEndEdit"/>（提交同步 vs 逐键实时同步）与防重入抑制。
    /// </summary>
    [RequireComponent(typeof(TMP_InputField))]
    [AddComponentMenu("EjoyFramework/Core/UI/Binders/TMP Input Field")]
    public sealed class TMPInputFieldBinder : BinderBase
    {
        [SerializeField, Tooltip("true = 使用 onEndEdit（回车/失焦提交时同步）；false = 使用 onValueChanged（每键实时同步）。")]
        private bool m_UpdateOnEndEdit = false;

        private TMP_InputField m_Target;
        private bool m_Suppress;
        private bool m_BoundOnEndEdit;

        public TMPInputFieldBinder()
        {
            m_Mode = BindingMode.TwoWay;
        }

        /// <summary>是否在结束编辑（onEndEdit）而非每次输入（onValueChanged）时回写 ViewModel。</summary>
        public bool UpdateOnEndEdit
        {
            get { return m_UpdateOnEndEdit; }
            set
            {
                if (m_UpdateOnEndEdit == value) return;
                if (m_DataContext != null && m_Target != null)
                {
                    UnhookEvents();
                    m_UpdateOnEndEdit = value;
                    HookEvents();
                }
                else
                {
                    m_UpdateOnEndEdit = value;
                }
            }
        }

        private void Reset()
        {
            m_Mode = BindingMode.TwoWay;
        }

        protected override void OnBound()
        {
            if (m_Target == null) m_Target = GetComponent<TMP_InputField>();
            if (m_Target == null)
            {
                FrameworkLog.Warning("[TMPInputFieldBinder] no TMP_InputField on '{0}'.", name);
                return;
            }
            HookEvents();
        }

        protected override void OnUnbind()
        {
            UnhookEvents();
        }

        protected override void ApplyValue(object value)
        {
            if (m_Target == null) m_Target = GetComponent<TMP_InputField>();
            if (m_Target == null) return;

            string s = value as string ?? value?.ToString() ?? string.Empty;
            if (string.Equals(m_Target.text, s, StringComparison.Ordinal)) return;

            m_Suppress = true;
            try
            {
                m_Target.SetTextWithoutNotify(s);
            }
            finally
            {
                m_Suppress = false;
            }
        }

        private void HookEvents()
        {
            if (m_Target == null) return;
            m_BoundOnEndEdit = m_UpdateOnEndEdit;
            if (m_BoundOnEndEdit) m_Target.onEndEdit.AddListener(OnViewChanged);
            else m_Target.onValueChanged.AddListener(OnViewChanged);
        }

        private void UnhookEvents()
        {
            if (m_Target == null) return;
            if (m_BoundOnEndEdit) m_Target.onEndEdit.RemoveListener(OnViewChanged);
            else m_Target.onValueChanged.RemoveListener(OnViewChanged);
        }

        private void OnViewChanged(string v)
        {
            if (!m_Suppress)
            {
                PushToSource(v ?? string.Empty);
            }
        }

        protected override Type GetSourceType()
        {
            return typeof(string);
        }
    }
}
