//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Collections.Generic;
using System.IO;
using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor.AssetPipeline
{
    /// <summary>
    /// 引用完整性检查：
    ///   • prefab 含 Missing MonoBehaviour（脚本丢失/未编译）→ Error。
    ///   • 依赖路径在磁盘不存在（断链）→ Error。
    /// </summary>
    public sealed class ReferenceIntegrityRule : IAssetCheckRule
    {
        public string Id => "reference";
        public string DisplayName => "引用完整性";
        public AssetCheckCategory Category => AssetCheckCategory.Reference;

        public IEnumerable<AssetIssue> Check(AssetCheckContext context, AssetCheckConfig config)
        {
            var issues = new List<AssetIssue>();

            foreach (string path in context.Candidates)
            {
                string ext = Path.GetExtension(path).ToLowerInvariant();

                // 1) prefab 缺失脚本
                if (ext == ".prefab")
                {
                    GameObject go = AssetDatabase.LoadAssetAtPath<GameObject>(path);
                    if (go != null)
                    {
                        int missing = CountMissingScripts(go);
                        if (missing > 0)
                        {
                            issues.Add(AssetIssue.Make(AssetCheckSeverity.Error, Category, Id, path,
                                "prefab 含 " + missing + " 个 Missing 脚本（MonoBehaviour 丢失）。"));
                        }
                    }
                }

                // 2) AssetRef<T> 软引用断链与路径漂移检查（Prefab 与 ScriptableObject）
                if (ext == ".prefab" || ext == ".asset")
                {
                    CheckAssetRefsInAsset(path, ext == ".prefab", issues);
                }

                // 3) 依赖断链（依赖路径在磁盘不存在）
                string[] deps = AssetDatabase.GetDependencies(path, recursive: false);
                for (int d = 0; d < deps.Length; d++)
                {
                    string dep = deps[d];
                    if (dep == path) continue;
                    if (!File.Exists(dep))
                    {
                        issues.Add(AssetIssue.Make(AssetCheckSeverity.Error, Category, Id, path,
                            "依赖断链：引用的资产不存在 '" + dep + "'。"));
                    }
                }
            }

            return issues;
        }

        /// <summary>
        /// 批量自动修复全工程中因资产重命名/移动而导致 <c>AssetRef&lt;T&gt;.m_AssetPath</c> 滞后的资产。
        /// </summary>
        [MenuItem("EjoyFramework.Core/Asset Pipeline/Heal Moved AssetRef Paths")]
        public static void HealAllMovedAssetRefs()
        {
            string[] guids = AssetDatabase.FindAssets("t:Prefab t:ScriptableObject", new[] { "Assets" });
            int healedCount = 0;

            for (int i = 0; i < guids.Length; i++)
            {
                string assetPath = AssetDatabase.GUIDToAssetPath(guids[i]);
                if (string.IsNullOrEmpty(assetPath)) continue;
                string ext = Path.GetExtension(assetPath).ToLowerInvariant();
                if (ext != ".prefab" && ext != ".asset") continue;

                healedCount += HealOrCheckAssetRefs(assetPath, ext == ".prefab", healInPlace: true, issues: null);
            }

            if (healedCount > 0)
            {
                AssetDatabase.SaveAssets();
            }
            Debug.Log("[AssetPipeline] Healed " + healedCount + " moved AssetRef<T> path(s).");
        }

        private void CheckAssetRefsInAsset(string assetPath, bool isPrefab, List<AssetIssue> issues)
        {
            HealOrCheckAssetRefs(assetPath, isPrefab, healInPlace: false, issues: issues);
        }

        private static int HealOrCheckAssetRefs(string assetPath, bool isPrefab, bool healInPlace, List<AssetIssue> issues)
        {
            int healed = 0;
            if (isPrefab)
            {
                GameObject root = AssetDatabase.LoadAssetAtPath<GameObject>(assetPath);
                if (root == null) return 0;
                Component[] comps = root.GetComponentsInChildren<Component>(true);
                for (int i = 0; i < comps.Length; i++)
                {
                    if (comps[i] == null) continue;
                    healed += ScanSerializedObjectForAssetRefs(new SerializedObject(comps[i]), assetPath, healInPlace, issues);
                }
            }
            else
            {
                UnityEngine.Object mainObj = AssetDatabase.LoadMainAssetAtPath(assetPath);
                if (mainObj == null) return 0;
                healed += ScanSerializedObjectForAssetRefs(new SerializedObject(mainObj), assetPath, healInPlace, issues);
            }
            return healed;
        }

        private static int ScanSerializedObjectForAssetRefs(
            SerializedObject so, string ownerPath, bool healInPlace, List<AssetIssue> issues)
        {
            int healed = 0;
            SerializedProperty iter = so.GetIterator();
            bool enterChildren = true;
            while (iter.NextVisible(enterChildren))
            {
                enterChildren = true;
                if (iter.propertyType != SerializedPropertyType.Generic) continue;

                SerializedProperty guidProp = iter.FindPropertyRelative("m_AssetGuid");
                SerializedProperty pathProp = iter.FindPropertyRelative("m_AssetPath");
                if (guidProp == null || pathProp == null ||
                    guidProp.propertyType != SerializedPropertyType.String ||
                    pathProp.propertyType != SerializedPropertyType.String)
                {
                    continue;
                }

                enterChildren = false;
                string guid = guidProp.stringValue;
                string refPath = pathProp.stringValue;
                if (string.IsNullOrEmpty(guid) && string.IsNullOrEmpty(refPath)) continue;

                string resolvedByGuid = !string.IsNullOrEmpty(guid) ? AssetDatabase.GUIDToAssetPath(guid) : string.Empty;
                bool guidExists = !string.IsNullOrEmpty(resolvedByGuid) && File.Exists(resolvedByGuid);
                bool pathExists = !string.IsNullOrEmpty(refPath) && File.Exists(refPath);

                if (guidExists)
                {
                    if (!string.Equals(refPath, resolvedByGuid, System.StringComparison.Ordinal))
                    {
                        if (healInPlace)
                        {
                            pathProp.stringValue = resolvedByGuid;
                            healed++;
                        }
                        else if (issues != null)
                        {
                            issues.Add(AssetIssue.Make(
                                AssetCheckSeverity.Warning,
                                AssetCheckCategory.Reference,
                                "reference",
                                ownerPath,
                                "AssetRef 路径滞后（资产已移动）：字段 '" + iter.propertyPath + "' 记录 '" + refPath +
                                "'，实际 GUID 指向 '" + resolvedByGuid + "'（可执行 Heal Moved AssetRef Paths 一键修复）。"));
                        }
                    }
                }
                else if (!pathExists)
                {
                    if (issues != null)
                    {
                        issues.Add(AssetIssue.Make(
                            AssetCheckSeverity.Error,
                            AssetCheckCategory.Reference,
                            "reference",
                            ownerPath,
                            "AssetRef 断链：字段 '" + iter.propertyPath + "' 引用的资产不存在 '" +
                            (string.IsNullOrEmpty(refPath) ? guid : refPath) + "'。"));
                    }
                }
            }

            if (healInPlace && healed > 0)
            {
                so.ApplyModifiedPropertiesWithoutUndo();
                EditorUtility.SetDirty(so.targetObject);
            }
            return healed;
        }

        private static int CountMissingScripts(GameObject root)
        {
            int total = 0;
            var stack = new Stack<Transform>();
            stack.Push(root.transform);
            while (stack.Count > 0)
            {
                Transform t = stack.Pop();
                total += GameObjectUtility.GetMonoBehavioursWithMissingScriptCount(t.gameObject);
                for (int i = 0; i < t.childCount; i++) stack.Push(t.GetChild(i));
            }
            return total;
        }
    }
}
