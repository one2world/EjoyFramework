//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Reflection;
using EjoyFramework.Core.UI.Mvvm;
using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor.UI.Mvvm
{
    /// <summary>
    /// 通用 BinderBase 自定义 Inspector：
    /// 自动向上定位所属 <see cref="MvvmView{TViewModel}"/> 或 <see cref="UIFormBindingManifest"/>，
    /// 提供 ViewModel 可绑定属性/命令下拉选择，并在路径为空或目标属性不存在时即时高亮告警。
    /// </summary>
    [CustomEditor(typeof(BinderBase), editorForChildClasses: true)]
    public sealed class BinderBaseEditor : UnityEditor.Editor
    {
        public override void OnInspectorGUI()
        {
            serializedObject.Update();

            var binder = (BinderBase)target;
            SerializedProperty pathProp = serializedObject.FindProperty("m_PropertyPath");

            Type vmType = ResolveEnclosingViewModelType(binder.transform);
            List<string> candidates = CollectCandidateMembers(binder, vmType);

            using (new EditorGUILayout.HorizontalScope())
            {
                EditorGUILayout.PropertyField(pathProp);
                if (candidates.Count > 0)
                {
                    var options = new string[candidates.Count + 1];
                    options[0] = "Select Member...";
                    for (int i = 0; i < candidates.Count; i++) options[i + 1] = candidates[i];

                    int selected = EditorGUILayout.Popup(0, options, GUILayout.Width(130));
                    if (selected > 0)
                    {
                        pathProp.stringValue = candidates[selected - 1];
                    }
                }
            }

            // 校验反馈
            string currentPath = pathProp != null ? pathProp.stringValue : string.Empty;
            if (string.IsNullOrWhiteSpace(currentPath))
            {
                EditorGUILayout.HelpBox("PropertyPath 为空：运行时将无法绑定到具体 ViewModel 成员。", MessageType.Warning);
            }
            else if (vmType != null && !HasRootMemberOnType(vmType, currentPath))
            {
                EditorGUILayout.HelpBox(
                    "ViewModel '" + vmType.Name + "' 上未找到成员 '" + ExtractRootSegment(currentPath) + "'。请检查拼写或重跑 Partial 代码生成。",
                    MessageType.Error);
            }

            DrawPropertiesExcluding(serializedObject, "m_Script", "m_PropertyPath");
            serializedObject.ApplyModifiedProperties();
        }

        internal static Type ResolveEnclosingViewModelType(Transform node)
        {
            Transform cur = node;
            while (cur != null)
            {
                var behaviours = cur.GetComponents<MonoBehaviour>();
                for (int i = 0; i < behaviours.Length; i++)
                {
                    var mb = behaviours[i];
                    if (mb == null) continue;
                    Type t = mb.GetType();
                    while (t != null && t != typeof(MonoBehaviour))
                    {
                        if (t.IsGenericType && t.GetGenericTypeDefinition() == typeof(MvvmView<>))
                        {
                            return t.GetGenericArguments()[0];
                        }
                        t = t.BaseType;
                    }
                }
                if (cur.TryGetComponent<MvvmContext>(out _))
                {
                    break;
                }
                cur = cur.parent;
            }
            return null;
        }

        internal static bool HasRootMemberOnType(Type vmType, string propertyPath)
        {
            if (vmType == null || string.IsNullOrWhiteSpace(propertyPath)) return false;
            string root = ExtractRootSegment(propertyPath);
            const BindingFlags flags = BindingFlags.Public | BindingFlags.Instance | BindingFlags.FlattenHierarchy;
            return vmType.GetProperty(root, flags) != null || vmType.GetField(root, flags) != null;
        }

        private static string ExtractRootSegment(string path)
        {
            int dot = path.IndexOf('.');
            return dot >= 0 ? path.Substring(0, dot).Trim() : path.Trim();
        }

        private static List<string> CollectCandidateMembers(BinderBase binder, Type vmType)
        {
            var result = new List<string>();
            var seen = new HashSet<string>(StringComparer.Ordinal);
            bool expectsCommand = binder is ButtonBinder;

            if (vmType != null)
            {
                const BindingFlags flags = BindingFlags.Public | BindingFlags.Instance | BindingFlags.FlattenHierarchy;
                foreach (PropertyInfo p in vmType.GetProperties(flags))
                {
                    if (p.GetIndexParameters().Length != 0 || p.GetGetMethod(false) == null) continue;
                    bool isCmd = typeof(ICommand).IsAssignableFrom(p.PropertyType);
                    if (expectsCommand != isCmd) continue;
                    if (seen.Add(p.Name)) result.Add(p.Name);
                }
                foreach (FieldInfo f in vmType.GetFields(flags))
                {
                    if (f.IsStatic) continue;
                    bool isCmd = typeof(ICommand).IsAssignableFrom(f.FieldType);
                    if (expectsCommand != isCmd) continue;
                    if (seen.Add(f.Name)) result.Add(f.Name);
                }
            }

            Transform cur = binder.transform;
            while (cur != null)
            {
                if (cur.TryGetComponent<UIFormBindingManifest>(out var manifest))
                {
                    for (int i = 0; i < manifest.Entries.Count; i++)
                    {
                        var e = manifest.Entries[i];
                        if (e == null || string.IsNullOrWhiteSpace(e.MemberName) || e.Kind == UIWidgetBindingKind.ComponentRefOnly)
                            continue;
                        bool entryIsCmd = e.Kind == UIWidgetBindingKind.ButtonCommand;
                        if (expectsCommand == entryIsCmd && seen.Add(e.MemberName))
                        {
                            result.Add(e.MemberName);
                        }
                    }
                    break;
                }
                cur = cur.parent;
            }

            result.Sort(StringComparer.Ordinal);
            return result;
        }
    }
}
