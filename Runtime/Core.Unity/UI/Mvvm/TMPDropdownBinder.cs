//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.Core.UI.Mvvm;
using TMPro;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// TextMeshPro 下拉框零反射绑定器：
    /// <list type="bullet">
    /// <item>主路径 <see cref="BinderBase.PropertyPath"/>：绑定 <c>int</c> 选中索引（默认 <see cref="BindingMode.TwoWay"/>），或者在 <c>OneWay</c> 模式下直接绑定 <see cref="IReadOnlyList{T}"/>（<c>IReadOnlyList&lt;string&gt;</c>）选项集合；</item>
    /// <item>可选路径 <see cref="OptionsPropertyPath"/>：单组件同时绑定 <c>IReadOnlyList&lt;string&gt;</c>（或 <see cref="ObservableList{T}"/>）选项集合（单向自动填充）+ <c>int</c> 选中索引（双向同步），完全基于 <see cref="BindingPath"/> / <c>PropertyAccessorRegistry</c> 零反射运行，兼容 IL2CPP。</item>
    /// </list>
    /// </summary>
    [RequireComponent(typeof(TMP_Dropdown))]
    [AddComponentMenu("EjoyFramework/Core/UI/Binders/TMP Dropdown")]
    public sealed class TMPDropdownBinder : BinderBase
    {
        [SerializeField, Tooltip("可选：ViewModel 上的 IReadOnlyList<string> / ObservableList<string> 选项列表属性路径（单向填充 TMP_Dropdown.options）。")]
        private string m_OptionsPropertyPath = string.Empty;

        private TMP_Dropdown m_Target;
        private BindingPath m_CompiledOptionsPath;
        private IObservableList m_SubscribedOptionsList;
        private bool m_OptionsSubscribedToVm;
        private bool m_Suppress;
        private int m_PendingIndex = -1;

        public TMPDropdownBinder()
        {
            m_Mode = BindingMode.TwoWay;
        }

        /// <summary>可选的选项列表属性路径（绑定 <see cref="IReadOnlyList{T}"/> 字符串集合）。</summary>
        public string OptionsPropertyPath
        {
            get { return m_OptionsPropertyPath; }
            set
            {
                m_OptionsPropertyPath = value ?? string.Empty;
                m_CompiledOptionsPath = !string.IsNullOrEmpty(m_OptionsPropertyPath)
                    ? new BindingPath(m_OptionsPropertyPath)
                    : null;
                if (m_DataContext != null)
                {
                    if (m_CompiledOptionsPath != null && !m_OptionsSubscribedToVm)
                    {
                        m_DataContext.PropertyChanged += OnOptionsPropertyChanged;
                        m_OptionsSubscribedToVm = true;
                    }
                    else if (m_CompiledOptionsPath == null && m_OptionsSubscribedToVm)
                    {
                        m_DataContext.PropertyChanged -= OnOptionsPropertyChanged;
                        m_OptionsSubscribedToVm = false;
                        DetachObservableOptionsList();
                    }
                    RefreshOptionsFromSource();
                    RefreshFromSource();
                }
            }
        }

        private void Reset()
        {
            m_Mode = BindingMode.TwoWay;
        }

        protected override void OnBound()
        {
            if (m_Target == null) m_Target = GetComponent<TMP_Dropdown>();
            if (m_Target == null)
            {
                FrameworkLog.Warning("[TMPDropdownBinder] no TMP_Dropdown on '{0}'.", name);
                return;
            }

            m_Target.onValueChanged.AddListener(OnViewChanged);

            if (!string.IsNullOrEmpty(m_OptionsPropertyPath) && m_DataContext != null)
            {
                m_CompiledOptionsPath = new BindingPath(m_OptionsPropertyPath);
                m_DataContext.PropertyChanged += OnOptionsPropertyChanged;
                m_OptionsSubscribedToVm = true;
                // 先填充选项列表，确保紧接着 BinderBase.Bind 里的 RefreshFromSource() 设置选中索引不会被空 options 截断为 0
                RefreshOptionsFromSource();
            }
        }

        protected override void OnUnbind()
        {
            if (m_Target != null)
            {
                m_Target.onValueChanged.RemoveListener(OnViewChanged);
            }
            if (m_OptionsSubscribedToVm && m_DataContext != null)
            {
                m_DataContext.PropertyChanged -= OnOptionsPropertyChanged;
                m_OptionsSubscribedToVm = false;
            }
            DetachObservableOptionsList();
            m_CompiledOptionsPath = null;
            m_PendingIndex = -1;
        }

        protected override void ApplyValue(object value)
        {
            if (m_Target == null) m_Target = GetComponent<TMP_Dropdown>();
            if (m_Target == null) return;

            // 支持将主 PropertyPath 直接单向绑定到 IReadOnlyList<string>
            if (value is IReadOnlyList<string> directOptions)
            {
                ApplyOptionsList(directOptions);
                return;
            }

            int index = value is int iv ? iv : Convert.ToInt32(value ?? 0);
            m_PendingIndex = index;

            if (m_Target.options == null || m_Target.options.Count == 0)
            {
                return;
            }

            int clamped = Mathf.Clamp(index, 0, m_Target.options.Count - 1);
            if (m_Target.value == clamped)
            {
                m_Target.RefreshShownValue();
                return;
            }

            m_Suppress = true;
            try
            {
                m_Target.SetValueWithoutNotify(clamped);
                m_Target.RefreshShownValue();
            }
            finally
            {
                m_Suppress = false;
            }
        }

        private void OnOptionsPropertyChanged(IBindable sender, string propertyName)
        {
            if (m_CompiledOptionsPath == null) return;
            if (string.IsNullOrEmpty(propertyName) ||
                m_CompiledOptionsPath.RootSegment == propertyName ||
                m_CompiledOptionsPath.SegmentCount == 0)
            {
                RefreshOptionsFromSource();
            }
        }

        private void RefreshOptionsFromSource()
        {
            if (m_DataContext == null || m_CompiledOptionsPath == null || m_Target == null) return;

            object raw;
            try
            {
                raw = m_CompiledOptionsPath.Resolve(m_DataContext);
            }
            catch (Exception ex)
            {
                FrameworkLog.Error("[TMPDropdownBinder] Resolve options '{0}' threw: {1}", m_OptionsPropertyPath, ex);
                return;
            }

            if (!ReferenceEquals(raw, m_SubscribedOptionsList))
            {
                DetachObservableOptionsList();
                if (raw is IObservableList obs)
                {
                    m_SubscribedOptionsList = obs;
                    m_SubscribedOptionsList.ItemInserted += OnObservableOptionsMutated;
                    m_SubscribedOptionsList.ItemRemoved += OnObservableOptionsMutated;
                    m_SubscribedOptionsList.ItemReplaced += OnObservableOptionsReplaced;
                    m_SubscribedOptionsList.ItemMoved += OnObservableOptionsMoved;
                    m_SubscribedOptionsList.Reset += OnObservableOptionsReset;
                }
            }

            if (raw is IReadOnlyList<string> stringList)
            {
                ApplyOptionsList(stringList);
            }
            else if (raw is IObservableList obsList)
            {
                ApplyObservableOptions(obsList);
            }
            else if (raw == null)
            {
                ApplyOptionsList(Array.Empty<string>());
            }
        }

        private void ApplyOptionsList(IReadOnlyList<string> options)
        {
            if (m_Target == null) return;
            m_Suppress = true;
            try
            {
                List<TMP_Dropdown.OptionData> dst = m_Target.options;
                dst.Clear();
                if (options != null)
                {
                    for (int i = 0; i < options.Count; i++)
                    {
                        dst.Add(new TMP_Dropdown.OptionData(options[i] ?? string.Empty));
                    }
                }

                if (dst.Count > 0)
                {
                    int desired = m_PendingIndex >= 0 ? m_PendingIndex : m_Target.value;
                    m_Target.SetValueWithoutNotify(Mathf.Clamp(desired, 0, dst.Count - 1));
                }
                m_Target.RefreshShownValue();
            }
            finally
            {
                m_Suppress = false;
            }
            SyncClampedIndexToSource();
        }

        private void ApplyObservableOptions(IObservableList obsList)
        {
            if (m_Target == null) return;
            m_Suppress = true;
            try
            {
                List<TMP_Dropdown.OptionData> dst = m_Target.options;
                dst.Clear();
                if (obsList != null)
                {
                    for (int i = 0; i < obsList.Count; i++)
                    {
                        object item = obsList.GetItem(i);
                        dst.Add(new TMP_Dropdown.OptionData(item as string ?? item?.ToString() ?? string.Empty));
                    }
                }

                if (dst.Count > 0)
                {
                    int desired = m_PendingIndex >= 0 ? m_PendingIndex : m_Target.value;
                    m_Target.SetValueWithoutNotify(Mathf.Clamp(desired, 0, dst.Count - 1));
                }
                m_Target.RefreshShownValue();
            }
            finally
            {
                m_Suppress = false;
            }
            SyncClampedIndexToSource();
        }

        /// <summary>
        /// Options shrinking can clamp the shown index; write the clamped index back in TwoWay mode so the
        /// ViewModel never keeps an out-of-range selection that differs from what the player sees.
        /// </summary>
        private void SyncClampedIndexToSource()
        {
            if (m_Target == null || m_DataContext == null || m_PendingIndex < 0) return;
            if (m_Mode != BindingMode.TwoWay) return;
            if (m_Target.options == null || m_Target.options.Count == 0) return;
            int shown = m_Target.value;
            if (shown == m_PendingIndex) return;
            m_PendingIndex = shown;
            PushToSource(shown);
        }

        private void OnObservableOptionsMutated(int index, object item) => RefreshOptionsFromSource();
        private void OnObservableOptionsReplaced(int index, object oldItem, object newItem) => RefreshOptionsFromSource();
        private void OnObservableOptionsMoved(int oldIndex, int newIndex) => RefreshOptionsFromSource();
        private void OnObservableOptionsReset() => RefreshOptionsFromSource();

        private void DetachObservableOptionsList()
        {
            if (m_SubscribedOptionsList != null)
            {
                m_SubscribedOptionsList.ItemInserted -= OnObservableOptionsMutated;
                m_SubscribedOptionsList.ItemRemoved -= OnObservableOptionsMutated;
                m_SubscribedOptionsList.ItemReplaced -= OnObservableOptionsReplaced;
                m_SubscribedOptionsList.ItemMoved -= OnObservableOptionsMoved;
                m_SubscribedOptionsList.Reset -= OnObservableOptionsReset;
                m_SubscribedOptionsList = null;
            }
        }

        private void OnViewChanged(int v)
        {
            if (!m_Suppress)
            {
                m_PendingIndex = v;
                PushToSource(v);
            }
        }

        protected override Type GetSourceType()
        {
            return typeof(int);
        }
    }
}
