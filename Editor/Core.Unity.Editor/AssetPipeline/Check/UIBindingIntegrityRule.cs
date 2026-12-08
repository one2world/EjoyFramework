//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.Core.Unity.Editor.UI.Mvvm;
using TMPro;
using UnityEditor;
using UnityEngine;
using UnityEngine.UI;

namespace EjoyFramework.Core.Unity.Editor.AssetPipeline
{
    /// <summary>
    /// UI MVVM 绑定完整性静态检查规则（自动接入 <see cref="AssetChecker"/> 与构建前置门禁）：
    /// 扫描所有 UI Prefab，在打包前静态拦截：
    /// 1) <see cref="BinderBase.PropertyPath"/> 为空；
    /// 2) 节点缺失对应底层 UI 控件（如挂了 <see cref="ButtonBinder"/> 却无 <see cref="Button"/>）；
    /// 3) 宿主已挂 <see cref="MvvmView{TViewModel}"/> 子类，但 <c>TViewModel</c> 上不存在对应的首段属性/字段。
    /// </summary>
    public sealed class UIBindingIntegrityRule : IAssetCheckRule
    {
        public string Id => "ui.mvvm.binding_integrity";
        public string DisplayName => "UI MVVM 绑定与控件完整性";
        public AssetCheckCategory Category => AssetCheckCategory.Reference;

        public IEnumerable<AssetIssue> Check(AssetCheckContext context, AssetCheckConfig config)
        {
            if (context == null || context.Candidates == null) yield break;

            for (int i = 0; i < context.Candidates.Count; i++)
            {
                string path = context.Candidates[i];
                if (string.IsNullOrEmpty(path) || !path.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase))
                    continue;

                GameObject prefab = AssetDatabase.LoadAssetAtPath<GameObject>(path);
                if (prefab == null) continue;

                var binders = prefab.GetComponentsInChildren<BinderBase>(includeInactive: true);
                if (binders != null)
                {
                    for (int b = 0; b < binders.Length; b++)
                    {
                        var binder = binders[b];
                        if (binder == null) continue;

                        string nodePath = GetHierarchyPath(prefab.transform, binder.transform);

                        if (string.IsNullOrWhiteSpace(binder.PropertyPath))
                        {
                            yield return AssetIssue.Make(
                                AssetCheckSeverity.Error,
                                Category,
                                Id,
                                path,
                                string.Format("节点 '{0}' 上的 {1} 未填写 PropertyPath。", nodePath, binder.GetType().Name));
                            continue;
                        }

                        if (!HasRequiredWidget(binder, out string missingWidget))
                        {
                            yield return AssetIssue.Make(
                                AssetCheckSeverity.Error,
                                Category,
                                Id,
                                path,
                                string.Format("节点 '{0}' 上的 {1} 缺少必需控件 {2}。", nodePath, binder.GetType().Name, missingWidget));
                        }

                        Type vmType = BinderBaseEditor.ResolveEnclosingViewModelType(binder.transform);
                        if (vmType != null && !BinderBaseEditor.HasRootMemberOnType(vmType, binder.PropertyPath))
                        {
                            yield return AssetIssue.Make(
                                AssetCheckSeverity.Error,
                                Category,
                                Id,
                                path,
                                string.Format("节点 '{0}' 上的 {1} 绑定路径 '{2}' 在 ViewModel '{3}' 中不存在。",
                                    nodePath, binder.GetType().Name, binder.PropertyPath, vmType.Name));
                        }
                    }
                }

                var redDots = prefab.GetComponentsInChildren<RedDotBinder>(includeInactive: true);
                if (redDots != null)
                {
                    for (int r = 0; r < redDots.Length; r++)
                    {
                        RedDotBinder rb = redDots[r];
                        if (rb == null) continue;
                        var so = new SerializedObject(rb);
                        SerializedProperty rp = so.FindProperty("m_Path");
                        SerializedProperty bp = so.FindProperty("m_Badge");
                        string nodePath = GetHierarchyPath(prefab.transform, rb.transform);
                        if (rp == null || string.IsNullOrWhiteSpace(rp.stringValue))
                        {
                            yield return AssetIssue.Make(
                                AssetCheckSeverity.Error,
                                Category,
                                Id,
                                path,
                                string.Format("节点 '{0}' 上的 RedDotBinder 未填写红点路径 m_Path。", nodePath));
                        }
                        if (bp == null || bp.objectReferenceValue == null)
                        {
                            yield return AssetIssue.Make(
                                AssetCheckSeverity.Warning,
                                Category,
                                Id,
                                path,
                                string.Format("节点 '{0}' 上的 RedDotBinder 未绑定角标节点 m_Badge。", nodePath));
                        }
                    }
                }
            }
        }

        private static bool HasRequiredWidget(BinderBase binder, out string expectedWidget)
        {
            expectedWidget = string.Empty;
            GameObject go = binder.gameObject;
            if (binder is ButtonBinder && go.GetComponent<Button>() == null) { expectedWidget = "Button"; return false; }
            if (binder is TextBinder && go.GetComponent<UnityEngine.UI.Text>() == null) { expectedWidget = "Text"; return false; }
            if (binder is TMPTextBinder && go.GetComponent<TMP_Text>() == null) { expectedWidget = "TMP_Text"; return false; }
            if (binder is ImageBinder && go.GetComponent<Image>() == null) { expectedWidget = "Image"; return false; }
            if (binder is RawImageBinder && go.GetComponent<RawImage>() == null) { expectedWidget = "RawImage"; return false; }
            if (binder is ToggleBinder && go.GetComponent<Toggle>() == null) { expectedWidget = "Toggle"; return false; }
            if (binder is SliderBinder && go.GetComponent<Slider>() == null) { expectedWidget = "Slider"; return false; }
            if (binder is DropdownBinder && go.GetComponent<Dropdown>() == null) { expectedWidget = "Dropdown"; return false; }
            if (binder is TMPDropdownBinder && go.GetComponent<TMP_Dropdown>() == null) { expectedWidget = "TMP_Dropdown"; return false; }
            if (binder is InputFieldBinder && go.GetComponent<InputField>() == null) { expectedWidget = "InputField"; return false; }
            if (binder is TMPInputFieldBinder && go.GetComponent<TMP_InputField>() == null) { expectedWidget = "TMP_InputField"; return false; }
            if (binder is RecyclableListBinder && go.GetComponent<RecyclableScrollList>() == null) { expectedWidget = "RecyclableScrollList"; return false; }
            return true;
        }

        private static string GetHierarchyPath(Transform root, Transform node)
        {
            if (ReferenceEquals(root, node)) return root.name;
            var stack = new Stack<string>(6);
            Transform cur = node;
            while (cur != null && !ReferenceEquals(cur, root))
            {
                stack.Push(cur.name);
                cur = cur.parent;
            }
            return root.name + "/" + string.Join("/", stack);
        }
    }
}
