//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor.UI.Mvvm
{
    /// <summary>
    /// MVVM UIForm 一键脚手架与增量同步菜单：
    /// 选中任意 UIForm Prefab → 自动绑定子节点、增量重生成 <c>*.Refs.g.cs</c> 与 <c>*ViewModel.Bindings.g.cs</c>、
    /// 首次生成手写业务逻辑文件（二次运行绝不覆盖业务代码），并自动登记到 <see cref="UIFormCatalog"/> 与 <c>UIFormId.cs</c>。
    /// </summary>
    public static class MvvmFormScaffoldMenu
    {
        [MenuItem("EjoyFramework/Core/UI/Scaffold or Sync Form from Selected Prefab")]
        public static void Scaffold()
        {
            var obj = Selection.activeObject;
            if (!(obj is GameObject prefab) || !PrefabUtility.IsPartOfPrefabAsset(prefab))
            {
                EditorUtility.DisplayDialog("MVVM Scaffold", "Select a UIForm prefab asset first.", "OK");
                return;
            }

            string prefabPath = AssetDatabase.GetAssetPath(prefab);
            var summary = UIFormCodeGenerator.SyncPrefabAndGenerate(prefabPath);

            EditorUtility.DisplayDialog("MVVM Form Synced",
                "Catalog ID: " + summary.CatalogFormId +
                "\nWired Binder(s): " + summary.WiredBinderCount +
                "\nGenerated VM Member(s): " + summary.GeneratedVmMemberCount +
                "\nExported Component Ref(s): " + summary.GeneratedRefCount +
                "\n\nGenerated Partial Contracts:\n  " + summary.VmBindingsPath +
                "\n  " + summary.ViewBindingsPath +
                "\n\nBusiness Logic Files (never overwritten):\n  " + summary.VmLogicPath +
                "\n  " + summary.ViewLogicPath,
                "OK");
        }
    }
}
