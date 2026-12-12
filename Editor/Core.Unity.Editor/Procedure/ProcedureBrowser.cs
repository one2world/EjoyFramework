//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.Core.Procedure;
using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor.Tools
{
    /// <summary>
    /// 列出工程内的具体 Procedure 类型，支持跳转到对应脚本。
    /// </summary>
    [UnityEngine.Scripting.APIUpdating.MovedFrom(true, sourceClassName: "ProcedureGraphViewer")]
    public sealed class ProcedureBrowser : EditorWindow
    {
        private List<Type> m_Procedures;
        private Vector2 m_Scroll;

        [MenuItem("EjoyFramework/Core/Procedure/Browser")]
        public static void Open() => GetWindow<ProcedureBrowser>("Procedure Browser").Show();

        private void OnEnable() => Scan();

        private void OnGUI()
        {
            if (GUILayout.Button("Refresh")) Scan();
            if (m_Procedures == null || m_Procedures.Count == 0)
            {
                EditorGUILayout.HelpBox("No ProcedureBase subclasses found.", MessageType.Info);
                return;
            }

            EditorGUILayout.LabelField("Found " + m_Procedures.Count + " procedure(s):", EditorStyles.boldLabel);
            EditorGUILayout.HelpBox("This list shows procedure types. State transitions are not analyzed.", MessageType.Info);
            m_Scroll = EditorGUILayout.BeginScrollView(m_Scroll);
            foreach (var p in m_Procedures)
            {
                EditorGUILayout.BeginVertical("box");
                EditorGUILayout.LabelField(p.FullName, EditorStyles.boldLabel);
                EditorGUILayout.LabelField("Assembly: " + p.Assembly.GetName().Name);
                if (GUILayout.Button("Open Script")) OpenScript(p);
                EditorGUILayout.EndVertical();
            }
            EditorGUILayout.EndScrollView();
        }

        private void Scan()
        {
            m_Procedures = new List<Type>();
            foreach (var type in TypeCache.GetTypesDerivedFrom<ProcedureBase>())
            {
                if (!type.IsAbstract && !type.ContainsGenericParameters) m_Procedures.Add(type);
            }
            m_Procedures.Sort((a, b) => string.CompareOrdinal(a.FullName, b.FullName));
        }

        private void OpenScript(Type type)
        {
            foreach (string guid in AssetDatabase.FindAssets(type.Name + " t:MonoScript"))
            {
                var script = AssetDatabase.LoadAssetAtPath<MonoScript>(AssetDatabase.GUIDToAssetPath(guid));
                if (script != null && script.GetClass() == type && AssetDatabase.OpenAsset(script)) return;
            }
            ShowNotification(new GUIContent("No matching script found for " + type.FullName));
        }
    }
}
