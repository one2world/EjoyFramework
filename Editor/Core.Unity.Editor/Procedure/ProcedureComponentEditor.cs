//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.Core.Procedure;
using EjoyFramework.Core.Unity.Editor.CodeGen;
using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor
{
    /// <summary>
    /// <see cref="ProcedureComponent"/> 自定义 Inspector：
    ///   • 自动扫描全工程非抽象 <see cref="ProcedureBase"/> 子类并以复选框列表展示，告别手填类型全名字符串。
    ///   • 入口流程（Entrance Procedure）限制在已勾选流程中下拉选择，自动拦截漏勾或拼写错误。
    ///   • 检测已重命名/已删除的历史失效流程类型并提供一键清理。
    ///   • 提供一键同步零反射工厂表（<see cref="HelperFactoryGenerator"/>）与运行期当前流程状态面板。
    /// </summary>
    [CustomEditor(typeof(ProcedureComponent))]
    public sealed class ProcedureComponentEditor : UnityEditor.Editor
    {
        private SerializedProperty m_EntranceProp;
        private SerializedProperty m_AvailableProp;
        private readonly List<string> m_DiscoveredTypeNames = new List<string>();
        private readonly List<string> m_DiscoveredDisplayNames = new List<string>();

        private void OnEnable()
        {
            m_EntranceProp = serializedObject.FindProperty("m_EntranceProcedureTypeName");
            m_AvailableProp = serializedObject.FindProperty("m_AvailableProcedureTypeNames");
            RefreshProcedureTypes();
        }

        public override void OnInspectorGUI()
        {
            serializedObject.Update();
            var component = (ProcedureComponent)target;

            if (Application.isPlaying)
            {
                DrawRuntimeStatus(component);
                return;
            }

            var selected = new HashSet<string>(StringComparer.Ordinal);
            var missingTypes = new List<string>();
            if (m_AvailableProp != null)
            {
                for (int i = 0; i < m_AvailableProp.arraySize; i++)
                {
                    string name = m_AvailableProp.GetArrayElementAtIndex(i).stringValue;
                    if (string.IsNullOrEmpty(name)) continue;
                    selected.Add(name);
                    if (!m_DiscoveredTypeNames.Contains(name))
                    {
                        missingTypes.Add(name);
                    }
                }
            }

            EditorGUILayout.LabelField("Available Procedures", EditorStyles.boldLabel);

            if (m_DiscoveredTypeNames.Count == 0)
            {
                EditorGUILayout.HelpBox(
                    "当前工程尚未发现任何具体的 ProcedureBase 子类。请先继承 ProcedureBase 编写启动/业务流程类。",
                    MessageType.Info);
            }
            else
            {
                bool selectionChanged = false;

                using (new EditorGUILayout.HorizontalScope())
                {
                    if (GUILayout.Button("Select All", EditorStyles.miniButtonLeft))
                    {
                        for (int i = 0; i < m_DiscoveredTypeNames.Count; i++)
                            selected.Add(m_DiscoveredTypeNames[i]);
                        selectionChanged = true;
                    }
                    if (GUILayout.Button("Select None", EditorStyles.miniButtonMid))
                    {
                        selected.Clear();
                        selectionChanged = true;
                    }
                    if (GUILayout.Button("Refresh Types", EditorStyles.miniButtonRight))
                    {
                        RefreshProcedureTypes();
                    }
                }

                EditorGUILayout.BeginVertical(EditorStyles.helpBox);
                for (int i = 0; i < m_DiscoveredTypeNames.Count; i++)
                {
                    string fullName = m_DiscoveredTypeNames[i];
                    bool wasChecked = selected.Contains(fullName);
                    bool nowChecked = EditorGUILayout.ToggleLeft(m_DiscoveredDisplayNames[i], wasChecked);
                    if (nowChecked != wasChecked)
                    {
                        if (nowChecked) selected.Add(fullName);
                        else selected.Remove(fullName);
                        selectionChanged = true;
                    }
                }
                EditorGUILayout.EndVertical();

                if (selectionChanged)
                {
                    WriteSelectedProcedures(selected);
                }
            }

            if (missingTypes.Count > 0)
            {
                EditorGUILayout.HelpBox(
                    "检测到已不存在的旧流程类型名：\n  • " + string.Join("\n  • ", missingTypes),
                    MessageType.Error);
                if (GUILayout.Button("Remove Missing Procedure References"))
                {
                    for (int i = 0; i < missingTypes.Count; i++)
                        selected.Remove(missingTypes[i]);
                    WriteSelectedProcedures(selected);
                }
            }

            EditorGUILayout.Space(6f);
            DrawEntranceDropdown(selected);

            EditorGUILayout.Space(8f);
            using (new EditorGUILayout.HorizontalScope())
            {
                if (GUILayout.Button("⚙ Sync Helper Factories (Zero-Reflection)", GUILayout.Height(24f)))
                {
                    HelperFactoryGenerator.Generate();
                }
            }

            serializedObject.ApplyModifiedProperties();
        }

        private void DrawEntranceDropdown(HashSet<string> selected)
        {
            var activeOptions = new List<string>();
            for (int i = 0; i < m_DiscoveredTypeNames.Count; i++)
            {
                if (selected.Contains(m_DiscoveredTypeNames[i]))
                {
                    activeOptions.Add(m_DiscoveredTypeNames[i]);
                }
            }

            if (activeOptions.Count == 0)
            {
                EditorGUILayout.HelpBox("请至少勾选一个可用流程并指定入口流程（Entrance Procedure）。", MessageType.Warning);
                return;
            }

            string currentEntrance = m_EntranceProp != null ? m_EntranceProp.stringValue : string.Empty;
            int currentIndex = activeOptions.IndexOf(currentEntrance);
            if (currentIndex < 0)
            {
                currentIndex = 0;
                if (m_EntranceProp != null)
                {
                    m_EntranceProp.stringValue = activeOptions[0];
                }
            }

            int nextIndex = EditorGUILayout.Popup("Entrance Procedure", currentIndex, activeOptions.ToArray());
            if (nextIndex >= 0 && nextIndex < activeOptions.Count && m_EntranceProp != null)
            {
                m_EntranceProp.stringValue = activeOptions[nextIndex];
            }
        }

        private void WriteSelectedProcedures(HashSet<string> selected)
        {
            if (m_AvailableProp == null) return;

            var ordered = new List<string>();
            for (int i = 0; i < m_DiscoveredTypeNames.Count; i++)
            {
                string t = m_DiscoveredTypeNames[i];
                if (selected.Contains(t)) ordered.Add(t);
            }
            foreach (string extra in selected)
            {
                if (!ordered.Contains(extra)) ordered.Add(extra);
            }

            m_AvailableProp.arraySize = ordered.Count;
            for (int i = 0; i < ordered.Count; i++)
            {
                m_AvailableProp.GetArrayElementAtIndex(i).stringValue = ordered[i];
            }

            if (m_EntranceProp != null && !ordered.Contains(m_EntranceProp.stringValue))
            {
                m_EntranceProp.stringValue = ordered.Count > 0 ? ordered[0] : string.Empty;
            }
        }

        private static void DrawRuntimeStatus(ProcedureComponent component)
        {
            EditorGUILayout.BeginVertical(EditorStyles.helpBox);
            EditorGUILayout.LabelField("Runtime Procedure State", EditorStyles.boldLabel);
            if (component == null || !component.IsInitialized)
            {
                EditorGUILayout.LabelField("Current Procedure", "<Not Initialized>");
            }
            else
            {
                ProcedureBase current = component.CurrentProcedure;
                EditorGUILayout.LabelField("Current Procedure", current != null ? current.GetType().FullName : "<None>");
                EditorGUILayout.LabelField("Elapsed Time", component.CurrentProcedureTime.ToString("F2") + " s");
            }
            EditorGUILayout.EndVertical();
        }

        private void RefreshProcedureTypes()
        {
            m_DiscoveredTypeNames.Clear();
            m_DiscoveredDisplayNames.Clear();

            var found = new List<Type>();
            Type baseType = typeof(ProcedureBase);
            foreach (Type t in CodeGenTypeUtil.EnumerateAllTypes())
            {
                if (t == null || t.IsAbstract || t.IsInterface || t.IsGenericTypeDefinition) continue;
                if (!baseType.IsAssignableFrom(t)) continue;
                if (CodeGenTypeUtil.IsTestOrEditorAssembly(t.Assembly)) continue;
                if (string.IsNullOrEmpty(t.FullName)) continue;
                found.Add(t);
            }

            found.Sort((a, b) => string.CompareOrdinal(a.FullName, b.FullName));
            for (int i = 0; i < found.Count; i++)
            {
                Type t = found[i];
                m_DiscoveredTypeNames.Add(t.FullName);
                m_DiscoveredDisplayNames.Add(t.FullName + "  [" + t.Assembly.GetName().Name + "]");
            }
        }
    }
}
