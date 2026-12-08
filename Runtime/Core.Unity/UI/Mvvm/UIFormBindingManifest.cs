//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.Core.UI.Mvvm;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    public enum UIWidgetBindingKind : byte
    {
        Auto = 0,
        Text = 1,
        TMPText = 2,
        Image = 3,
        RawImage = 4,
        ButtonCommand = 5,
        Toggle = 6,
        Slider = 7,
        Dropdown = 8,
        InputField = 9,
        Visibility = 10,
        Interactable = 11,
        Color = 12,
        CanvasGroupAlpha = 13,
        List = 14,
        RecyclableList = 15,
        RedDot = 16,
        ComponentRefOnly = 17,
        TMPDropdown = 18,
        TMPInputField = 19,
    }

    /// <summary>
    /// 单条可视化 UI 绑定/节点引用声明（不强制侵入美术节点命名，支持同一节点挂载多条绑定与强类型组件导出）。
    /// </summary>
    [Serializable]
    public sealed class UIBindingEntry
    {
        [Tooltip("目标子节点 GameObject。")]
        public GameObject Target = null;

        [Tooltip("绑定控件类型；Auto 将按节点上挂载的组件自动推断。")]
        public UIWidgetBindingKind Kind = UIWidgetBindingKind.Auto;

        [Tooltip("生成到 ViewModel 上的属性/命令名，或导出到 View 上的组件引用名。")]
        public string MemberName = string.Empty;

        [Tooltip("MVVM 绑定方向。")]
        public BindingMode Mode = BindingMode.OneWay;

        [Tooltip("可选格式串（如 '{0:N0}'）、红点路径（如 'Main/Mail'）或命令参数。")]
        public string FormatOrParameter = string.Empty;

        [Tooltip("同时在 <Form>.Refs.g.cs 中导出强类型组件字段，供复杂动画/特效挂点直接访问。")]
        public bool ExportComponentRef = false;

        [Tooltip("导出组件引用类型全名（留空时按节点主控件自动推断，如 UnityEngine.RectTransform）。")]
        public string ExportComponentTypeName = string.Empty;
    }

    /// <summary>
    /// 挂在 UI Prefab 根节点上的可视化绑定清单与代码生成配置契约。
    /// 美术原样交付 Prefab 后，程序/UI 设计师可直接在根节点配置绑定并一键增量生成
    /// <c>&lt;Form&gt;.Refs.g.cs</c> 与 <c>&lt;Form&gt;ViewModel.Bindings.g.cs</c>，手写业务逻辑文件永不被覆盖。
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/Core/UI/UI Form Binding Manifest")]
    public sealed class UIFormBindingManifest : MonoBehaviour
    {
        [Header("Code Generation Target")]
        [SerializeField] private string m_FormClassName = string.Empty;
        [SerializeField] private string m_NamespaceName = "EjoyGame.UI";
        [SerializeField] private string m_ViewOutputDirectory = "Assets/GameMain/Scripts/UI/Forms";
        [SerializeField] private string m_ViewModelOutputDirectory = "Assets/GameMain/Scripts/UI/ViewModels";

        [Header("UI Catalog Registration")]
        [SerializeField] private string m_GroupName = "Window";
        [SerializeField] private int m_Priority = 0;
        [SerializeField] private bool m_PauseCoveredUIForm = false;
        [SerializeField] private bool m_Modal = false;
        [SerializeField] private bool m_AllowMultiple = false;
        [SerializeField] private bool m_Reusable = true;

        [Header("Declarative Bindings & Component Refs")]
        [SerializeField] private List<UIBindingEntry> m_Entries = new List<UIBindingEntry>();

        public string FormClassName
        {
            get => string.IsNullOrWhiteSpace(m_FormClassName) ? gameObject.name : m_FormClassName.Trim();
            set => m_FormClassName = value ?? string.Empty;
        }

        public string NamespaceName
        {
            get => string.IsNullOrWhiteSpace(m_NamespaceName) ? "EjoyGame.UI" : m_NamespaceName.Trim();
            set => m_NamespaceName = value ?? "EjoyGame.UI";
        }

        public string ViewOutputDirectory
        {
            get => string.IsNullOrWhiteSpace(m_ViewOutputDirectory) ? "Assets/GameMain/Scripts/UI/Forms" : m_ViewOutputDirectory.Trim();
            set => m_ViewOutputDirectory = value ?? string.Empty;
        }

        public string ViewModelOutputDirectory
        {
            get => string.IsNullOrWhiteSpace(m_ViewModelOutputDirectory) ? "Assets/GameMain/Scripts/UI/ViewModels" : m_ViewModelOutputDirectory.Trim();
            set => m_ViewModelOutputDirectory = value ?? string.Empty;
        }

        public string GroupName { get => m_GroupName; set => m_GroupName = value ?? "Window"; }
        public int Priority { get => m_Priority; set => m_Priority = value; }
        public bool PauseCoveredUIForm { get => m_PauseCoveredUIForm; set => m_PauseCoveredUIForm = value; }
        public bool Modal { get => m_Modal; set => m_Modal = value; }
        public bool AllowMultiple { get => m_AllowMultiple; set => m_AllowMultiple = value; }
        public bool Reusable { get => m_Reusable; set => m_Reusable = value; }
        public List<UIBindingEntry> Entries => m_Entries;
    }
}
