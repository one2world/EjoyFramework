//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using EjoyFramework.Core.UI.Mvvm;
using EjoyFramework.Core.Unity.Editor.CodeGen;
using TMPro;
using UnityEditor;
using UnityEngine;
using UnityEngine.UI;

namespace EjoyFramework.Core.Unity.Editor.UI.Mvvm
{
    /// <summary>
    /// 端到端 UIForm 增量代码生成与绑定引擎：
    /// <list type="number">
    /// <item>支持从美术原样 Prefab 自动发现可交互控件（或兼容 <c>B_&lt;Prop&gt;_&lt;Widget&gt;</c> 约定）填入 <see cref="UIFormBindingManifest"/>；</item>
    /// <item>按绑定清单自动在子节点加挂/更新对应 <see cref="BinderBase"/>（支持单节点多 Binder）；</item>
    /// <item>增量生成机器独占的 <c>&lt;Form&gt;ViewModel.Bindings.g.cs</c> 与 <c>&lt;Form&gt;.Refs.g.cs</c>（<c>partial class</c>），可无限次重生成而绝不覆盖手写业务文件；</item>
    /// <item>首次创建时生成手写侧 <c>&lt;Form&gt;ViewModel.cs</c> 与 <c>&lt;Form&gt;.cs</c> 骨架（已存在则完全保留）；</item>
    /// <item>自动登记到独立 <see cref="UIFormCatalog"/> 资产并同步 <c>UIFormId.cs</c>。</item>
    /// </list>
    /// </summary>
    public static class UIFormCodeGenerator
    {
        public const string DefaultCatalogPath = "Assets/GameMain/Configs/UI/UIFormCatalog.asset";

        public sealed class ResolvedMemberSpec
        {
            public string MemberName;
            public string CSharpTypeName;
            public bool IsCommand;
            public bool IsObservableList;
        }

        public sealed class ResolvedRefSpec
        {
            public string FieldName;
            public string PropertyName;
            public string ComponentTypeName;
            public string RelativeTransformPath;
        }

        public sealed class GenerationSummary
        {
            public int WiredBinderCount;
            public int GeneratedVmMemberCount;
            public int GeneratedRefCount;
            public int CatalogFormId;
            public string ViewBindingsPath;
            public string VmBindingsPath;
            public string ViewLogicPath;
            public string VmLogicPath;
        }

        /// <summary>
        /// 扫描 Prefab 层级，将尚未登记的 <c>B_*</c> 节点、已有 BinderBase 或标准交互控件填入 <paramref name="manifest"/>。
        /// 不修改任何子节点名称。
        /// </summary>
        public static int AutoDiscoverIntoManifest(GameObject root, UIFormBindingManifest manifest, bool includeAllInteractiveWidgets = true)
        {
            if (root == null || manifest == null) return 0;

            var existingPairs = new HashSet<string>(StringComparer.Ordinal);
            for (int i = 0; i < manifest.Entries.Count; i++)
            {
                var e = manifest.Entries[i];
                if (e != null && e.Target != null)
                {
                    existingPairs.Add(e.Target.GetHashCode() + ":" + e.Kind + ":" + e.MemberName);
                }
            }

            int added = 0;
            var transforms = root.GetComponentsInChildren<Transform>(includeInactive: true);
            for (int i = 0; i < transforms.Length; i++)
            {
                Transform t = transforms[i];
                if (t == root.transform) continue;
                if (IsInsideNestedScope(root.transform, t)) continue;

                // 1) 已有 BinderBase 反哺进 Manifest
                var binders = t.GetComponents<BinderBase>();
                if (binders != null && binders.Length > 0)
                {
                    for (int b = 0; b < binders.Length; b++)
                    {
                        var kind = MapBinderToKind(binders[b]);
                        string prop = binders[b].PropertyPath;
                        if (string.IsNullOrWhiteSpace(prop)) prop = DeriveCleanIdentifier(t.name, kind == UIWidgetBindingKind.ButtonCommand);
                        string key = t.gameObject.GetHashCode() + ":" + kind + ":" + prop;
                        if (existingPairs.Add(key))
                        {
                            manifest.Entries.Add(new UIBindingEntry
                            {
                                Target = t.gameObject,
                                Kind = kind,
                                MemberName = prop,
                                Mode = binders[b].Mode,
                            });
                            added++;
                        }
                    }
                    continue;
                }

                // 2) B_<Prop>_<Widget> 命名节点
                if (t.name.StartsWith("B_", StringComparison.Ordinal))
                {
                    if (TryParseNamedNode(t.gameObject, out var kind, out string member, out var mode))
                    {
                        string key = t.gameObject.GetHashCode() + ":" + kind + ":" + member;
                        if (existingPairs.Add(key))
                        {
                            manifest.Entries.Add(new UIBindingEntry
                            {
                                Target = t.gameObject,
                                Kind = kind,
                                MemberName = member,
                                Mode = mode,
                            });
                            added++;
                        }
                    }
                    continue;
                }

                // 3) 可选：自动识别标准美术交互控件（Btn_*, Slider_*, Toggle_*, Input_* 等）
                if (includeAllInteractiveWidgets && TryInferInteractiveWidget(t.gameObject, out var autoKind, out var autoMode))
                {
                    string member = DeriveCleanIdentifier(t.name, autoKind == UIWidgetBindingKind.ButtonCommand);
                    string key = t.gameObject.GetHashCode() + ":" + autoKind + ":" + member;
                    if (existingPairs.Add(key))
                    {
                        manifest.Entries.Add(new UIBindingEntry
                        {
                            Target = t.gameObject,
                            Kind = autoKind,
                            MemberName = member,
                            Mode = autoMode,
                        });
                        added++;
                    }
                }
            }
            return added;
        }

        public static GenerationSummary SyncPrefabAndGenerate(
            string prefabPath,
            bool registerInCatalog = true,
            string catalogAssetPath = DefaultCatalogPath)
        {
            if (string.IsNullOrWhiteSpace(prefabPath))
                throw new ArgumentException("Prefab path is empty.", nameof(prefabPath));

            var summary = new GenerationSummary();
            var vmSpecs = new List<ResolvedMemberSpec>();
            var refSpecs = new List<ResolvedRefSpec>();

            string formName;
            string nsName;
            string viewDir;
            string vmDir;
            string groupName = "Window";
            int priority = 0;
            bool pauseCovered = false, modal = false, allowMultiple = false, reusable = true;

            GameObject root = PrefabUtility.LoadPrefabContents(prefabPath);
            try
            {
                // 先兼容处理 B_* 命名节点自动挂 Binder
                int wired = MvvmBindingsGenerator.WireHierarchy(root.transform);

                if (!root.TryGetComponent<UIFormBindingManifest>(out var manifest))
                {
                    manifest = root.AddComponent<UIFormBindingManifest>();
                    AutoDiscoverIntoManifest(root, manifest, includeAllInteractiveWidgets: false);
                }

                formName = SanitizeIdentifier(manifest.FormClassName, Path.GetFileNameWithoutExtension(prefabPath));
                nsName = manifest.NamespaceName;
                viewDir = manifest.ViewOutputDirectory;
                vmDir = manifest.ViewModelOutputDirectory;
                groupName = manifest.GroupName;
                priority = manifest.Priority;
                pauseCovered = manifest.PauseCoveredUIForm;
                modal = manifest.Modal;
                allowMultiple = manifest.AllowMultiple;
                reusable = manifest.Reusable;

                // 将 Manifest 中的声明应用为子节点 BinderBase 组件
                wired += ApplyManifestBinders(root, manifest);
                summary.WiredBinderCount = wired;

                // 汇总整棵 Prefab 上全部真实有效的绑定与导出引用（形成唯一代码生成契约）
                CollectSpecsFromHierarchy(root, manifest, vmSpecs, refSpecs);

                PrefabUtility.SaveAsPrefabAsset(root, prefabPath);
            }
            finally
            {
                PrefabUtility.UnloadPrefabContents(root);
            }

            string vmName = formName + "ViewModel";
            Directory.CreateDirectory(viewDir);
            Directory.CreateDirectory(vmDir);

            summary.ViewBindingsPath = Path.Combine(viewDir, formName + ".Refs.g.cs").Replace('\\', '/');
            summary.VmBindingsPath = Path.Combine(vmDir, vmName + ".Bindings.g.cs").Replace('\\', '/');
            summary.ViewLogicPath = Path.Combine(viewDir, formName + ".cs").Replace('\\', '/');
            summary.VmLogicPath = Path.Combine(vmDir, vmName + ".cs").Replace('\\', '/');
            summary.GeneratedVmMemberCount = vmSpecs.Count;
            summary.GeneratedRefCount = refSpecs.Count;

            // 1) 始终增量重生成 *.g.cs
            BuildViewModelBindingsCode(nsName, vmName, vmSpecs).WriteIfChanged(summary.VmBindingsPath);
            BuildViewRefsCode(nsName, formName, vmName, refSpecs).WriteIfChanged(summary.ViewBindingsPath);

            // 2) 仅在不存在时创建用户手写逻辑文件（永不覆盖已有业务代码）
            if (!File.Exists(summary.VmLogicPath))
            {
                BuildInitialViewModelLogicCode(nsName, vmName, vmSpecs).WriteIfChanged(summary.VmLogicPath);
            }
            if (!File.Exists(summary.ViewLogicPath))
            {
                BuildInitialViewLogicCode(nsName, formName, vmName).WriteIfChanged(summary.ViewLogicPath);
            }

            // 3) 自动登记 UIFormCatalog.asset
            if (registerInCatalog && !string.IsNullOrWhiteSpace(catalogAssetPath))
            {
                var catalog = LoadOrCreateCatalog(catalogAssetPath);
                var def = catalog.Upsert(prefabPath, groupName, priority, pauseCovered, modal, allowMultiple, reusable);
                summary.CatalogFormId = def.Id;
                EditorUtility.SetDirty(catalog);
                AssetDatabase.SaveAssets();
                UIFormIdGenerator.GenerateSilent();
            }

            AssetDatabase.Refresh();
            return summary;
        }

        public static CodeBuilder BuildViewModelBindingsCode(
            string namespaceName,
            string vmClassName,
            IReadOnlyList<ResolvedMemberSpec> specs)
        {
            var cb = new CodeBuilder();
            cb.WriteAutoGeneratedHeader("EjoyFramework.Core.Unity.Editor.UI.Mvvm.UIFormCodeGenerator");
            cb.Using("EjoyFramework.Core.UI.Mvvm");
            cb.BlankLine();
            cb.BeginBlock("namespace " + namespaceName);
            cb.BeginBlock("public partial class " + vmClassName + " : BindableObject");

            for (int i = 0; i < specs.Count; i++)
            {
                var s = specs[i];
                if (s.IsCommand)
                {
                    string stem = StripCommandSuffix(s.MemberName);
                    string field = "m_" + s.MemberName;
                    cb.Line("private ICommand " + field + ";");
                    cb.BeginBlock("public ICommand " + s.MemberName);
                    cb.Line("get { return " + field + " ?? (" + field + " = new RelayCommand(Execute" + stem + ")); }");
                    cb.EndBlock();
                    cb.Line("private void Execute" + stem + "() { On" + stem + "Executed(); }");
                    cb.Line("partial void On" + stem + "Executed();");
                }
                else if (s.IsObservableList)
                {
                    string field = "m_" + s.MemberName;
                    cb.Line("private readonly " + s.CSharpTypeName + " " + field + " = new " + s.CSharpTypeName + "();");
                    cb.Line("public " + s.CSharpTypeName + " " + s.MemberName + " { get { return " + field + "; } }");
                }
                else
                {
                    string field = "m_" + s.MemberName;
                    cb.Line("private " + s.CSharpTypeName + " " + field + ";");
                    cb.BeginBlock("public " + s.CSharpTypeName + " " + s.MemberName);
                    cb.Line("get { return " + field + "; }");
                    cb.BeginBlock("set");
                    cb.BeginBlock("if (SetField(ref " + field + ", value))");
                    cb.Line("On" + s.MemberName + "Changed(value);");
                    cb.EndBlock();
                    cb.EndBlock();
                    cb.EndBlock();
                    cb.Line("partial void On" + s.MemberName + "Changed(" + s.CSharpTypeName + " value);");
                }
                if (i < specs.Count - 1) cb.BlankLine();
            }

            cb.EndBlock();
            cb.EndBlock();
            return cb;
        }

        public static CodeBuilder BuildViewRefsCode(
            string namespaceName,
            string formClassName,
            string vmClassName,
            IReadOnlyList<ResolvedRefSpec> refs)
        {
            var cb = new CodeBuilder();
            cb.WriteAutoGeneratedHeader("EjoyFramework.Core.Unity.Editor.UI.Mvvm.UIFormCodeGenerator");
            cb.Using("EjoyFramework.Core.Unity");
            cb.Using("UnityEngine");
            cb.BlankLine();
            cb.BeginBlock("namespace " + namespaceName);
            cb.BeginBlock("public partial class " + formClassName + " : MvvmView<" + vmClassName + ">");

            for (int i = 0; i < refs.Count; i++)
            {
                var r = refs[i];
                cb.Line("[SerializeField] private global::" + r.ComponentTypeName + " " + r.FieldName + " = null;");
                cb.Line("public global::" + r.ComponentTypeName + " " + r.PropertyName + " { get { return " + r.FieldName + "; } }");
            }

            if (refs.Count > 0)
            {
                cb.BlankLine();
                cb.BeginBlock("protected void ResolveGeneratedRefs()");
                for (int i = 0; i < refs.Count; i++)
                {
                    var r = refs[i];
                    cb.BeginBlock("if (" + r.FieldName + " == null)");
                    if (string.IsNullOrEmpty(r.RelativeTransformPath))
                    {
                        cb.Line(r.FieldName + " = GetComponent<global::" + r.ComponentTypeName + ">();");
                    }
                    else
                    {
                        cb.Line("Transform n = transform.Find(\"" + r.RelativeTransformPath.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\");");
                        cb.Line("if (n != null) " + r.FieldName + " = n.GetComponent<global::" + r.ComponentTypeName + ">();");
                    }
                    cb.EndBlock();
                }
                cb.EndBlock();
            }

            cb.BlankLine();
            cb.BeginBlock("protected override " + vmClassName + " CreateViewModel(object userData)");
            if (refs.Count > 0) cb.Line("ResolveGeneratedRefs();");
            cb.Line("var vm = new " + vmClassName + "();");
            cb.Line("InitializeViewModel(vm, userData);");
            cb.Line("return vm;");
            cb.EndBlock();
            cb.Line("partial void InitializeViewModel(" + vmClassName + " viewModel, object userData);");

            cb.EndBlock();
            cb.EndBlock();
            return cb;
        }

        private static CodeBuilder BuildInitialViewModelLogicCode(
            string namespaceName,
            string vmClassName,
            IReadOnlyList<ResolvedMemberSpec> specs)
        {
            var cb = new CodeBuilder();
            cb.WriteAutoGeneratedHeader("UIFormCodeGenerator (user logic file — safe to edit, never overwritten)");
            cb.Using("EjoyFramework.Core.UI.Mvvm");
            cb.BlankLine();
            cb.BeginBlock("namespace " + namespaceName);
            cb.BeginBlock("public partial class " + vmClassName);
            bool wroteStub = false;
            for (int i = 0; i < specs.Count; i++)
            {
                if (!specs[i].IsCommand) continue;
                string stem = StripCommandSuffix(specs[i].MemberName);
                cb.BeginBlock("partial void On" + stem + "Executed()");
                cb.Line("// TODO: implement " + stem + " business logic");
                cb.EndBlock();
                wroteStub = true;
            }
            if (!wroteStub)
            {
                cb.Line("// Write pure ViewModel business logic and partial command/change handlers here.");
            }
            cb.EndBlock();
            cb.EndBlock();
            return cb;
        }

        private static CodeBuilder BuildInitialViewLogicCode(string namespaceName, string formClassName, string vmClassName)
        {
            var cb = new CodeBuilder();
            cb.WriteAutoGeneratedHeader("UIFormCodeGenerator (user view file — safe to edit, never overwritten)");
            cb.Using("EjoyFramework.Core.Unity");
            cb.BlankLine();
            cb.BeginBlock("namespace " + namespaceName);
            cb.BeginBlock("public partial class " + formClassName);
            cb.BeginBlock("partial void InitializeViewModel(" + vmClassName + " viewModel, object userData)");
            cb.Line("// Optional: initialize viewModel from userData before binders attach.");
            cb.EndBlock();
            cb.EndBlock();
            cb.EndBlock();
            return cb;
        }

        private static int ApplyManifestBinders(GameObject root, UIFormBindingManifest manifest)
        {
            int count = 0;
            for (int i = 0; i < manifest.Entries.Count; i++)
            {
                var entry = manifest.Entries[i];
                if (entry == null || entry.Target == null) continue;

                UIWidgetBindingKind kind = entry.Kind == UIWidgetBindingKind.Auto
                    ? InferDefaultKind(entry.Target)
                    : entry.Kind;

                if (kind == UIWidgetBindingKind.ComponentRefOnly) continue;

                string member = string.IsNullOrWhiteSpace(entry.MemberName)
                    ? DeriveCleanIdentifier(entry.Target.name, kind == UIWidgetBindingKind.ButtonCommand)
                    : SanitizeIdentifier(entry.MemberName, "Value");
                if (kind == UIWidgetBindingKind.ButtonCommand && !member.EndsWith("Command", StringComparison.Ordinal))
                {
                    member += "Command";
                }
                entry.MemberName = member;

                if (EnsureBinderOnNode(entry.Target, kind, member, entry.Mode, entry.FormatOrParameter))
                {
                    count++;
                }
            }
            return count;
        }

        private static void CollectSpecsFromHierarchy(
            GameObject root,
            UIFormBindingManifest manifest,
            List<ResolvedMemberSpec> vmSpecs,
            List<ResolvedRefSpec> refSpecs)
        {
            var seenMembers = new HashSet<string>(StringComparer.Ordinal);
            var seenRefs = new HashSet<string>(StringComparer.Ordinal);

            // 1) 从实际挂载的所有 BinderBase 收集 VM 契约
            var allBinders = root.GetComponentsInChildren<BinderBase>(includeInactive: true);
            for (int i = 0; i < allBinders.Length; i++)
            {
                var b = allBinders[i];
                if (b == null) continue;
                if (IsInsideNestedScope(root.transform, b.transform)) continue;

                string rawPath = b.PropertyPath;
                if (string.IsNullOrWhiteSpace(rawPath)) continue;
                int dot = rawPath.IndexOf('.');
                string rootMember = SanitizeIdentifier(dot >= 0 ? rawPath.Substring(0, dot) : rawPath, null);
                if (string.IsNullOrEmpty(rootMember) || !seenMembers.Add(rootMember)) continue;

                MapBinderToCSharpSpec(b, rootMember, out string csType, out bool isCmd, out bool isList);
                vmSpecs.Add(new ResolvedMemberSpec
                {
                    MemberName = rootMember,
                    CSharpTypeName = csType,
                    IsCommand = isCmd,
                    IsObservableList = isList,
                });
            }

            // 2) 从 Manifest 收集需要导出到 View.Refs.g.cs 的强类型组件引用
            if (manifest != null)
            {
                for (int i = 0; i < manifest.Entries.Count; i++)
                {
                    var e = manifest.Entries[i];
                    if (e == null || e.Target == null) continue;
                    if (!e.ExportComponentRef && e.Kind != UIWidgetBindingKind.ComponentRefOnly) continue;

                    string propName = SanitizeIdentifier(
                        string.IsNullOrWhiteSpace(e.MemberName) ? e.Target.name : e.MemberName,
                        "Node" + i);
                    if (!seenRefs.Add(propName)) continue;

                    string compType = ResolveExportComponentType(e.Target, e.ExportComponentTypeName);
                    refSpecs.Add(new ResolvedRefSpec
                    {
                        FieldName = "m_" + propName,
                        PropertyName = propName,
                        ComponentTypeName = compType,
                        RelativeTransformPath = BuildRelativePath(root.transform, e.Target.transform),
                    });
                }
            }
        }

        private static void MapBinderToCSharpSpec(BinderBase binder, string memberName, out string csType, out bool isCommand, out bool isList)
        {
            isCommand = false;
            isList = false;
            if (binder is ButtonBinder)
            {
                csType = "EjoyFramework.Core.UI.Mvvm.ICommand";
                isCommand = true;
            }
            else if (binder is SliderBinder || binder is CanvasGroupBinder)
            {
                csType = "float";
            }
            else if (binder is ToggleBinder || binder is VisibilityBinder || binder is InteractableBinder)
            {
                csType = "bool";
            }
            else if (binder is DropdownBinder || binder is TMPDropdownBinder)
            {
                csType = "int";
            }
            else if (binder is ImageBinder)
            {
                csType = "global::UnityEngine.Sprite";
            }
            else if (binder is RawImageBinder)
            {
                csType = "global::UnityEngine.Texture";
            }
            else if (binder is ColorBinder)
            {
                csType = "global::UnityEngine.Color";
            }
            else if (binder is ListBinder || binder is RecyclableListBinder)
            {
                csType = "ObservableList<BindableObject>";
                isList = true;
            }
            else
            {
                csType = "string";
            }
        }

        private static bool EnsureBinderOnNode(
            GameObject go,
            UIWidgetBindingKind kind,
            string memberName,
            BindingMode mode,
            string formatOrParam)
        {
            switch (kind)
            {
                case UIWidgetBindingKind.Text:
                    return ConfigureBinder<TextBinder>(go, memberName, BindingMode.OneWay, "m_Format", formatOrParam);
                case UIWidgetBindingKind.TMPText:
                    return ConfigureBinder<TMPTextBinder>(go, memberName, BindingMode.OneWay, "m_Format", formatOrParam);
                case UIWidgetBindingKind.Image:
                    return ConfigureBinder<ImageBinder>(go, memberName, BindingMode.OneWay);
                case UIWidgetBindingKind.RawImage:
                    return ConfigureBinder<RawImageBinder>(go, memberName, BindingMode.OneWay);
                case UIWidgetBindingKind.ButtonCommand:
                    return ConfigureBinder<ButtonBinder>(go, memberName, BindingMode.OneWay, "m_CommandParameter", formatOrParam);
                case UIWidgetBindingKind.Toggle:
                    return ConfigureBinder<ToggleBinder>(go, memberName, mode == BindingMode.OneWay ? BindingMode.TwoWay : mode);
                case UIWidgetBindingKind.Slider:
                    return ConfigureBinder<SliderBinder>(go, memberName, mode == BindingMode.OneWay ? BindingMode.TwoWay : mode);
                case UIWidgetBindingKind.Dropdown:
                    return ConfigureBinder<DropdownBinder>(go, memberName, mode == BindingMode.OneWay ? BindingMode.TwoWay : mode);
                case UIWidgetBindingKind.TMPDropdown:
                    return ConfigureBinder<TMPDropdownBinder>(go, memberName, mode == BindingMode.OneWay ? BindingMode.TwoWay : mode, "m_OptionsPropertyPath", formatOrParam);
                case UIWidgetBindingKind.InputField:
                    return ConfigureBinder<InputFieldBinder>(go, memberName, mode == BindingMode.OneWay ? BindingMode.TwoWay : mode);
                case UIWidgetBindingKind.TMPInputField:
                    return ConfigureBinder<TMPInputFieldBinder>(go, memberName, mode == BindingMode.OneWay ? BindingMode.TwoWay : mode);
                case UIWidgetBindingKind.Visibility:
                    return ConfigureBinder<VisibilityBinder>(go, memberName, BindingMode.OneWay);
                case UIWidgetBindingKind.Interactable:
                    return ConfigureBinder<InteractableBinder>(go, memberName, BindingMode.OneWay);
                case UIWidgetBindingKind.Color:
                    return ConfigureBinder<ColorBinder>(go, memberName, BindingMode.OneWay);
                case UIWidgetBindingKind.CanvasGroupAlpha:
                    return ConfigureBinder<CanvasGroupBinder>(go, memberName, BindingMode.OneWay);
                case UIWidgetBindingKind.List:
                    return ConfigureBinder<ListBinder>(go, memberName, BindingMode.OneWay);
                case UIWidgetBindingKind.RecyclableList:
                    return ConfigureBinder<RecyclableListBinder>(go, memberName, BindingMode.OneWay);
                case UIWidgetBindingKind.RedDot:
                    return ConfigureRedDotBinder(go, string.IsNullOrEmpty(formatOrParam) ? memberName : formatOrParam);
                default:
                    return false;
            }
        }

        private static bool ConfigureRedDotBinder(GameObject go, string redDotPath)
        {
            RedDotBinder binder = go.GetComponent<RedDotBinder>();
            bool added = binder == null;
            if (added) binder = go.AddComponent<RedDotBinder>();

            var so = new SerializedObject(binder);
            SerializedProperty pathProp = so.FindProperty("m_Path");
            if (pathProp != null && !string.IsNullOrEmpty(redDotPath))
            {
                pathProp.stringValue = redDotPath;
            }
            SerializedProperty badgeProp = so.FindProperty("m_Badge");
            if (badgeProp != null && badgeProp.objectReferenceValue == null)
            {
                badgeProp.objectReferenceValue = go;
            }
            so.ApplyModifiedPropertiesWithoutUndo();
            return added;
        }

        private static bool ConfigureBinder<TBinder>(
            GameObject go,
            string propertyPath,
            BindingMode mode,
            string extraField = null,
            string extraValue = null)
            where TBinder : BinderBase
        {
            TBinder targetBinder = null;
            var existing = go.GetComponents<TBinder>();
            for (int i = 0; i < existing.Length; i++)
            {
                if (string.IsNullOrEmpty(existing[i].PropertyPath) || existing[i].PropertyPath == propertyPath)
                {
                    targetBinder = existing[i];
                    break;
                }
            }

            bool added = targetBinder == null;
            if (added) targetBinder = go.AddComponent<TBinder>();

            var so = new SerializedObject(targetBinder);
            var propPath = so.FindProperty("m_PropertyPath");
            if (propPath != null) propPath.stringValue = propertyPath;
            var propMode = so.FindProperty("m_Mode");
            if (propMode != null) propMode.enumValueIndex = (int)mode;
            if (!string.IsNullOrEmpty(extraField) && !string.IsNullOrEmpty(extraValue))
            {
                var extra = so.FindProperty(extraField);
                if (extra != null && extra.propertyType == SerializedPropertyType.String)
                {
                    extra.stringValue = extraValue;
                }
            }
            so.ApplyModifiedPropertiesWithoutUndo();
            return added;
        }

        private static UIWidgetBindingKind InferDefaultKind(GameObject go)
        {
            if (go.GetComponent<RecyclableScrollList>() != null) return UIWidgetBindingKind.RecyclableList;
            if (go.GetComponent<Button>() != null) return UIWidgetBindingKind.ButtonCommand;
            if (go.GetComponent<Toggle>() != null) return UIWidgetBindingKind.Toggle;
            if (go.GetComponent<Slider>() != null) return UIWidgetBindingKind.Slider;
            if (go.GetComponent<TMP_Dropdown>() != null) return UIWidgetBindingKind.TMPDropdown;
            if (go.GetComponent<Dropdown>() != null) return UIWidgetBindingKind.Dropdown;
            if (go.GetComponent<TMP_InputField>() != null) return UIWidgetBindingKind.TMPInputField;
            if (go.GetComponent<InputField>() != null) return UIWidgetBindingKind.InputField;
            if (go.GetComponent<TMP_Text>() != null) return UIWidgetBindingKind.TMPText;
            if (go.GetComponent<UnityEngine.UI.Text>() != null) return UIWidgetBindingKind.Text;
            if (go.GetComponent<RawImage>() != null) return UIWidgetBindingKind.RawImage;
            if (go.GetComponent<Image>() != null) return UIWidgetBindingKind.Image;
            return UIWidgetBindingKind.ComponentRefOnly;
        }

        private static bool TryInferInteractiveWidget(GameObject go, out UIWidgetBindingKind kind, out BindingMode mode)
        {
            mode = BindingMode.OneWay;
            if (go.GetComponent<RecyclableScrollList>() != null) { kind = UIWidgetBindingKind.RecyclableList; return true; }
            if (go.GetComponent<Button>() != null) { kind = UIWidgetBindingKind.ButtonCommand; return true; }
            if (go.GetComponent<Toggle>() != null) { kind = UIWidgetBindingKind.Toggle; mode = BindingMode.TwoWay; return true; }
            if (go.GetComponent<Slider>() != null) { kind = UIWidgetBindingKind.Slider; mode = BindingMode.TwoWay; return true; }
            if (go.GetComponent<TMP_Dropdown>() != null) { kind = UIWidgetBindingKind.TMPDropdown; mode = BindingMode.TwoWay; return true; }
            if (go.GetComponent<Dropdown>() != null) { kind = UIWidgetBindingKind.Dropdown; mode = BindingMode.TwoWay; return true; }
            if (go.GetComponent<TMP_InputField>() != null) { kind = UIWidgetBindingKind.TMPInputField; mode = BindingMode.TwoWay; return true; }
            if (go.GetComponent<InputField>() != null) { kind = UIWidgetBindingKind.InputField; mode = BindingMode.TwoWay; return true; }
            kind = UIWidgetBindingKind.Auto;
            return false;
        }

        private static bool TryParseNamedNode(GameObject go, out UIWidgetBindingKind kind, out string memberName, out BindingMode mode)
        {
            kind = UIWidgetBindingKind.Auto;
            memberName = string.Empty;
            mode = BindingMode.OneWay;
            string body = go.name.Substring(2);
            int sep = body.LastIndexOf('_');
            if (sep <= 0 || sep >= body.Length - 1) return false;

            string rawProp = body.Substring(0, sep);
            string tag = body.Substring(sep + 1).ToLowerInvariant();
            switch (tag)
            {
                case "text":
                    kind = go.GetComponent<TMP_Text>() != null ? UIWidgetBindingKind.TMPText : UIWidgetBindingKind.Text;
                    memberName = SanitizeIdentifier(rawProp, "TextValue");
                    return true;
                case "tmp":
                case "tmptext":
                    kind = UIWidgetBindingKind.TMPText;
                    memberName = SanitizeIdentifier(rawProp, "TextValue");
                    return true;
                case "image":
                case "img":
                    kind = UIWidgetBindingKind.Image;
                    memberName = SanitizeIdentifier(rawProp, "Icon");
                    return true;
                case "rawimage":
                    kind = UIWidgetBindingKind.RawImage;
                    memberName = SanitizeIdentifier(rawProp, "RawTexture");
                    return true;
                case "button":
                case "btn":
                    kind = UIWidgetBindingKind.ButtonCommand;
                    string baseCmd = SanitizeIdentifier(rawProp, "Click");
                    memberName = baseCmd.EndsWith("Command", StringComparison.Ordinal) ? baseCmd : baseCmd + "Command";
                    return true;
                case "toggle":
                    kind = UIWidgetBindingKind.Toggle; mode = BindingMode.TwoWay;
                    memberName = SanitizeIdentifier(rawProp, "IsOn");
                    return true;
                case "slider":
                    kind = UIWidgetBindingKind.Slider; mode = BindingMode.TwoWay;
                    memberName = SanitizeIdentifier(rawProp, "Progress");
                    return true;
                case "dropdown":
                    kind = go.GetComponent<TMP_Dropdown>() != null ? UIWidgetBindingKind.TMPDropdown : UIWidgetBindingKind.Dropdown;
                    mode = BindingMode.TwoWay;
                    memberName = SanitizeIdentifier(rawProp, "SelectedIndex");
                    return true;
                case "tmpdropdown":
                    kind = UIWidgetBindingKind.TMPDropdown; mode = BindingMode.TwoWay;
                    memberName = SanitizeIdentifier(rawProp, "SelectedIndex");
                    return true;
                case "input":
                case "inputfield":
                    kind = go.GetComponent<TMP_InputField>() != null ? UIWidgetBindingKind.TMPInputField : UIWidgetBindingKind.InputField;
                    mode = BindingMode.TwoWay;
                    memberName = SanitizeIdentifier(rawProp, "InputText");
                    return true;
                case "tmpinput":
                case "tmpinputfield":
                    kind = UIWidgetBindingKind.TMPInputField; mode = BindingMode.TwoWay;
                    memberName = SanitizeIdentifier(rawProp, "InputText");
                    return true;
                case "visible":
                case "visibility":
                    kind = UIWidgetBindingKind.Visibility;
                    memberName = SanitizeIdentifier(rawProp, "IsVisible");
                    return true;
                case "interactable":
                    kind = UIWidgetBindingKind.Interactable;
                    memberName = SanitizeIdentifier(rawProp, "IsInteractable");
                    return true;
                case "color":
                    kind = UIWidgetBindingKind.Color;
                    memberName = SanitizeIdentifier(rawProp, "TintColor");
                    return true;
                case "list":
                    kind = go.GetComponent<RecyclableScrollList>() != null ? UIWidgetBindingKind.RecyclableList : UIWidgetBindingKind.List;
                    memberName = SanitizeIdentifier(rawProp, "Items");
                    return true;
                default:
                    return false;
            }
        }

        private static UIWidgetBindingKind MapBinderToKind(BinderBase b)
        {
            if (b is TMPTextBinder) return UIWidgetBindingKind.TMPText;
            if (b is TextBinder) return UIWidgetBindingKind.Text;
            if (b is ImageBinder) return UIWidgetBindingKind.Image;
            if (b is RawImageBinder) return UIWidgetBindingKind.RawImage;
            if (b is ButtonBinder) return UIWidgetBindingKind.ButtonCommand;
            if (b is ToggleBinder) return UIWidgetBindingKind.Toggle;
            if (b is SliderBinder) return UIWidgetBindingKind.Slider;
            if (b is TMPDropdownBinder) return UIWidgetBindingKind.TMPDropdown;
            if (b is DropdownBinder) return UIWidgetBindingKind.Dropdown;
            if (b is TMPInputFieldBinder) return UIWidgetBindingKind.TMPInputField;
            if (b is InputFieldBinder) return UIWidgetBindingKind.InputField;
            if (b is VisibilityBinder) return UIWidgetBindingKind.Visibility;
            if (b is InteractableBinder) return UIWidgetBindingKind.Interactable;
            if (b is ColorBinder) return UIWidgetBindingKind.Color;
            if (b is CanvasGroupBinder) return UIWidgetBindingKind.CanvasGroupAlpha;
            if (b is RecyclableListBinder) return UIWidgetBindingKind.RecyclableList;
            if (b is ListBinder) return UIWidgetBindingKind.List;
            return UIWidgetBindingKind.Auto;
        }

        private static string ResolveExportComponentType(GameObject go, string requestedType)
        {
            if (!string.IsNullOrWhiteSpace(requestedType)) return requestedType.Trim();
            if (go.GetComponent<Button>() != null) return "UnityEngine.UI.Button";
            if (go.GetComponent<TMP_Text>() != null) return "TMPro.TMP_Text";
            if (go.GetComponent<UnityEngine.UI.Text>() != null) return "UnityEngine.UI.Text";
            if (go.GetComponent<Image>() != null) return "UnityEngine.UI.Image";
            if (go.GetComponent<CanvasGroup>() != null) return "UnityEngine.CanvasGroup";
            if (go.GetComponent<Animator>() != null) return "UnityEngine.Animator";
            if (go.GetComponent<RectTransform>() != null) return "UnityEngine.RectTransform";
            return "UnityEngine.Transform";
        }

        private static bool IsInsideNestedScope(Transform root, Transform node)
        {
            Transform cur = node.parent;
            while (cur != null && cur != root)
            {
                if (cur.TryGetComponent<MvvmContext>(out _) ||
                    cur.TryGetComponent<ListBinder>(out _) ||
                    cur.TryGetComponent<RecyclableListBinder>(out _))
                {
                    return true;
                }
                cur = cur.parent;
            }
            return false;
        }

        private static string BuildRelativePath(Transform root, Transform node)
        {
            if (ReferenceEquals(root, node)) return string.Empty;
            var stack = new Stack<string>(8);
            Transform cur = node;
            while (cur != null && !ReferenceEquals(cur, root))
            {
                stack.Push(cur.name);
                cur = cur.parent;
            }
            return string.Join("/", stack);
        }

        private static string DeriveCleanIdentifier(string rawNodeName, bool isCommand)
        {
            string s = rawNodeName ?? "Member";
            string[] prefixes = { "B_", "Btn_", "Btn", "Button_", "Txt_", "Lbl_", "Img_", "Tgl_", "Sld_" };
            for (int i = 0; i < prefixes.Length; i++)
            {
                if (s.StartsWith(prefixes[i], StringComparison.OrdinalIgnoreCase) && s.Length > prefixes[i].Length)
                {
                    s = s.Substring(prefixes[i].Length);
                    break;
                }
            }
            string id = SanitizeIdentifier(s, isCommand ? "Action" : "Value");
            if (isCommand && !id.EndsWith("Command", StringComparison.Ordinal))
            {
                id += "Command";
            }
            return id;
        }

        private static string StripCommandSuffix(string name)
        {
            const string suffix = "Command";
            return name.EndsWith(suffix, StringComparison.Ordinal) && name.Length > suffix.Length
                ? name.Substring(0, name.Length - suffix.Length)
                : name;
        }

        internal static string SanitizeIdentifier(string raw, string fallback)
        {
            if (string.IsNullOrWhiteSpace(raw)) return fallback;
            var sb = new StringBuilder(raw.Length);
            bool capitalizeNext = true;
            for (int i = 0; i < raw.Length; i++)
            {
                char c = raw[i];
                if (char.IsLetterOrDigit(c) || c == '_')
                {
                    sb.Append(capitalizeNext ? char.ToUpperInvariant(c) : c);
                    capitalizeNext = false;
                }
                else
                {
                    capitalizeNext = true;
                }
            }
            if (sb.Length == 0) return fallback;
            if (char.IsDigit(sb[0])) sb.Insert(0, '_');
            return sb.ToString();
        }

        private static UIFormCatalog LoadOrCreateCatalog(string assetPath)
        {
            var catalog = AssetDatabase.LoadAssetAtPath<UIFormCatalog>(assetPath);
            if (catalog != null) return catalog;
            string dir = Path.GetDirectoryName(assetPath);
            if (!string.IsNullOrEmpty(dir) && !Directory.Exists(dir)) Directory.CreateDirectory(dir);
            catalog = ScriptableObject.CreateInstance<UIFormCatalog>();
            AssetDatabase.CreateAsset(catalog, assetPath);
            AssetDatabase.SaveAssets();
            return catalog;
        }
    }
}
