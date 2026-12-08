//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Reflection;
using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor
{
    /// <summary>
    /// <see cref="AssetRef{T}"/> 的 Inspector 属性绘制器：
    ///   • 像原生 Object 引用一样直接拖拽资产并强类型过滤 <c>T</c>（支持单字段、数组与 <c>List&lt;AssetRef&lt;T&gt;&gt;</c>）。
    ///   • 仅将 GUID 与 AssetPath 写入序列化字段，杜绝硬引用导致的 Prefab/ScriptableObject 依赖包膨胀。
    ///   • 当资产在 Project 中移动或重命名时，通过 GUID 自动对齐最新 AssetPath。
    ///   • 当目标资产已被删除（断链）时，高亮红色背景并提示原路径，方便定位与清理。
    /// </summary>
    [CustomPropertyDrawer(typeof(AssetRef<>), true)]
    public sealed class AssetRefPropertyDrawer : PropertyDrawer
    {
        public override float GetPropertyHeight(SerializedProperty property, GUIContent label)
        {
            return EditorGUIUtility.singleLineHeight;
        }

        public override void OnGUI(Rect position, SerializedProperty property, GUIContent label)
        {
            EditorGUI.BeginProperty(position, label, property);

            SerializedProperty guidProp = property.FindPropertyRelative("m_AssetGuid");
            SerializedProperty pathProp = property.FindPropertyRelative("m_AssetPath");
            if (guidProp == null || pathProp == null)
            {
                EditorGUI.LabelField(position, label.text, "Invalid AssetRef layout");
                EditorGUI.EndProperty();
                return;
            }

            Type assetType = ResolveTargetAssetType(fieldInfo);
            string guid = guidProp.stringValue;
            string path = pathProp.stringValue;

            UnityEngine.Object currentObj = null;
            bool isBroken = false;

            if (!property.hasMultipleDifferentValues)
            {
                string resolvedPath = !string.IsNullOrEmpty(guid) ? AssetDatabase.GUIDToAssetPath(guid) : string.Empty;
                if (!string.IsNullOrEmpty(resolvedPath))
                {
                    currentObj = AssetDatabase.LoadAssetAtPath(resolvedPath, assetType);
                    if (currentObj != null && !string.Equals(path, resolvedPath, StringComparison.Ordinal))
                    {
                        // 资产已移动或重命名：在 Inspector 绘制时自动对齐最新路径
                        pathProp.stringValue = resolvedPath;
                        path = resolvedPath;
                    }
                }
                else if (!string.IsNullOrEmpty(path))
                {
                    currentObj = AssetDatabase.LoadAssetAtPath(path, assetType);
                    if (currentObj != null && string.IsNullOrEmpty(guid))
                    {
                        string healedGuid = AssetDatabase.AssetPathToGUID(path);
                        if (!string.IsNullOrEmpty(healedGuid))
                        {
                            guidProp.stringValue = healedGuid;
                            guid = healedGuid;
                        }
                    }
                }

                if (currentObj == null && (!string.IsNullOrEmpty(guid) || !string.IsNullOrEmpty(path)))
                {
                    isBroken = true;
                }
            }

            GUIContent effectiveLabel = new GUIContent(label);
            if (isBroken)
            {
                effectiveLabel.tooltip = "Missing AssetRef: " + (string.IsNullOrEmpty(path) ? guid : path);
            }
            else if (!string.IsNullOrEmpty(path))
            {
                effectiveLabel.tooltip = string.IsNullOrEmpty(label.tooltip)
                    ? path
                    : (label.tooltip + "\n" + path);
            }

            Color prevBg = GUI.backgroundColor;
            if (isBroken)
            {
                GUI.backgroundColor = new Color(1f, 0.55f, 0.55f, 1f);
            }

            Rect fieldRect = position;
            Rect clearRect = default;
            if (isBroken)
            {
                const float clearWidth = 22f;
                fieldRect.width = Mathf.Max(40f, position.width - clearWidth - 2f);
                clearRect = new Rect(fieldRect.xMax + 2f, position.y, clearWidth, position.height);
            }

            EditorGUI.BeginChangeCheck();
            UnityEngine.Object newObj = EditorGUI.ObjectField(fieldRect, effectiveLabel, currentObj, assetType, allowSceneObjects: false);
            if (EditorGUI.EndChangeCheck())
            {
                if (newObj == null)
                {
                    guidProp.stringValue = string.Empty;
                    pathProp.stringValue = string.Empty;
                }
                else
                {
                    string newPath = AssetDatabase.GetAssetPath(newObj);
                    string newGuid = AssetDatabase.AssetPathToGUID(newPath);
                    if (string.IsNullOrEmpty(newPath) ||
                        (!newPath.StartsWith("Assets/", StringComparison.Ordinal) &&
                         !newPath.StartsWith("Packages/", StringComparison.Ordinal)))
                    {
                        Debug.LogWarning("[AssetRef] Only project or package assets under 'Assets/' or 'Packages/' can be referenced: '" + newPath + "'.");
                    }
                    else
                    {
                        guidProp.stringValue = newGuid ?? string.Empty;
                        pathProp.stringValue = newPath;
                    }
                }
            }

            if (isBroken && GUI.Button(clearRect, new GUIContent("×", "Clear broken reference: " + path)))
            {
                guidProp.stringValue = string.Empty;
                pathProp.stringValue = string.Empty;
            }

            GUI.backgroundColor = prevBg;
            EditorGUI.EndProperty();
        }

        private static Type ResolveTargetAssetType(FieldInfo info)
        {
            if (info == null) return typeof(UnityEngine.Object);
            return ExtractAssetRefGenericArg(info.FieldType) ?? typeof(UnityEngine.Object);
        }

        private static Type ExtractAssetRefGenericArg(Type type)
        {
            if (type == null) return null;

            if (type.IsArray)
            {
                return ExtractAssetRefGenericArg(type.GetElementType());
            }

            if (type.IsGenericType)
            {
                Type genericDef = type.GetGenericTypeDefinition();
                if (genericDef == typeof(AssetRef<>))
                {
                    return type.GetGenericArguments()[0];
                }

                Type[] args = type.GetGenericArguments();
                if (args.Length == 1 && typeof(System.Collections.IEnumerable).IsAssignableFrom(type))
                {
                    Type nested = ExtractAssetRefGenericArg(args[0]);
                    if (nested != null) return nested;
                }
            }

            for (Type cur = type.BaseType; cur != null && cur != typeof(object); cur = cur.BaseType)
            {
                Type nested = ExtractAssetRefGenericArg(cur);
                if (nested != null) return nested;
            }

            return null;
        }
    }
}
