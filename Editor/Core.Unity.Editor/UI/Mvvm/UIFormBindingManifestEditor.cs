//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor.UI.Mvvm
{
    /// <summary>
    /// <see cref="UIFormBindingManifest"/> 可视化工作流面板：
    /// 在 Prefab 根节点提供“一键发现控件”与“一键同步 Binder + 增量生成 Partial 代码 + 注册 UIFormCatalog”按钮。
    /// </summary>
    [CustomEditor(typeof(UIFormBindingManifest))]
    public sealed class UIFormBindingManifestEditor : UnityEditor.Editor
    {
        public override void OnInspectorGUI()
        {
            DrawDefaultInspector();

            EditorGUILayout.Space(8f);
            EditorGUILayout.LabelField("Turnkey UI Workflow", EditorStyles.boldLabel);

            var manifest = (UIFormBindingManifest)target;
            using (new EditorGUILayout.HorizontalScope())
            {
                if (GUILayout.Button("1. Auto-Discover Widgets"))
                {
                    Undo.RecordObject(manifest, "Auto-Discover UI Widgets");
                    int added = UIFormCodeGenerator.AutoDiscoverIntoManifest(manifest.gameObject, manifest, includeAllInteractiveWidgets: true);
                    EditorUtility.SetDirty(manifest);
                    Debug.Log("[UIFormBindingManifest] Auto-discovered " + added + " binding entry(ies) on '" + manifest.name + "'.");
                }

                if (GUILayout.Button("2. Sync Binders & Generate Partial Code"))
                {
                    string prefabPath = ResolvePrefabAssetPath(manifest.gameObject);
                    if (string.IsNullOrEmpty(prefabPath))
                    {
                        EditorUtility.DisplayDialog("UI Code Generator",
                            "Save this GameObject as a Prefab asset first before running code generation.", "OK");
                    }
                    else
                    {
                        if (EditorUtility.IsDirty(manifest))
                        {
                            AssetDatabase.SaveAssets();
                        }
                        var summary = UIFormCodeGenerator.SyncPrefabAndGenerate(prefabPath);
                        EditorUtility.DisplayDialog("UI Form Synced & Generated",
                            "Catalog ID: " + summary.CatalogFormId +
                            "\nWired Binders: " + summary.WiredBinderCount +
                            "\nGenerated VM Members: " + summary.GeneratedVmMemberCount +
                            "\nExported Component Refs: " + summary.GeneratedRefCount +
                            "\n\nUpdated Partial Contracts:\n  " + summary.VmBindingsPath +
                            "\n  " + summary.ViewBindingsPath +
                            "\n\nUser Logic Files (preserved if existing):\n  " + summary.VmLogicPath +
                            "\n  " + summary.ViewLogicPath,
                            "OK");
                    }
                }
            }
        }

        private static string ResolvePrefabAssetPath(GameObject go)
        {
            if (go == null) return null;
            string direct = AssetDatabase.GetAssetPath(go);
            if (!string.IsNullOrEmpty(direct)) return direct;

            var stage = UnityEditor.SceneManagement.PrefabStageUtility.GetPrefabStage(go);
            if (stage != null) return stage.assetPath;

            return PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(go);
        }
    }
}
