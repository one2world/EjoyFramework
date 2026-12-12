//------------------------------------------------------------
// EjoyGame Framework - Editor Tools
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Collections.Generic;
using System.Globalization;
using System.IO;
using EjoyFramework.Core.Unity.Editor.CodeGen;
using System.Text;
using EjoyFramework.Core.Unity;
using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor
{
    /// <summary>
    /// 从所有 <see cref="UIFormCatalog"/> 资产以及当前打开场景内 <see cref="UIComponent"/> 生成强类型 <c>UIFormId</c> 静态类。
    /// 支持完全离线运行（无需打开启动场景即可基于 <c>UIFormCatalog.asset</c> 一键重生成）。
    /// </summary>
    public static class UIFormIdGenerator
    {
        private const string DefaultOutputPath = "Assets/GameMain/Scripts/UI/UIFormId.cs";
        private const string DefaultNamespace = "EjoyGame";

        [MenuItem("EjoyFramework/Core/UI/Generate UIFormId")]
        public static void Generate()
        {
            int count = GenerateInternal(showDialogs: true);
            if (count >= 0)
            {
                EditorUtility.DisplayDialog("Generate UIFormId",
                    string.Format("Generated {0} UIFormId entries to:\n{1}", count, DefaultOutputPath), "OK");
            }
        }

        public static int GenerateSilent(string outputPath = DefaultOutputPath)
        {
            return GenerateInternal(showDialogs: false, outputPath: outputPath);
        }

        private static int GenerateInternal(bool showDialogs, string outputPath = DefaultOutputPath)
        {
            var collected = new List<UIComponent.UIFormDefConfig>();

            // 1) 优先扫描工程中所有独立的 UIFormCatalog 资产（多人协作推荐主路径）
            string[] catalogGuids = AssetDatabase.FindAssets("t:UIFormCatalog");
            for (int i = 0; i < catalogGuids.Length; i++)
            {
                string path = AssetDatabase.GUIDToAssetPath(catalogGuids[i]);
                var catalog = AssetDatabase.LoadAssetAtPath<UIFormCatalog>(path);
                if (catalog != null && catalog.Forms != null)
                {
                    for (int f = 0; f < catalog.Forms.Count; f++)
                    {
                        if (catalog.Forms[f] != null) collected.Add(catalog.Forms[f]);
                    }
                }
            }

            // 2) 兼容补充当前打开场景中 UIComponent 上的内联配置
            UIComponent[] uiComponents = Object.FindObjectsByType<UIComponent>(FindObjectsInactive.Include);
            if (uiComponents != null)
            {
                foreach (var ui in uiComponents)
                {
                    var so = new SerializedObject(ui);
                    var defsProp = so.FindProperty("m_UIFormDefs");
                    if (defsProp == null || !defsProp.isArray) continue;
                    for (int i = 0; i < defsProp.arraySize; i++)
                    {
                        var elem = defsProp.GetArrayElementAtIndex(i);
                        collected.Add(new UIComponent.UIFormDefConfig
                        {
                            Id = elem.FindPropertyRelative("Id").intValue,
                            AssetPath = elem.FindPropertyRelative("AssetPath").stringValue,
                            GroupName = elem.FindPropertyRelative("GroupName").stringValue,
                        });
                    }
                }
            }

            if (collected.Count == 0)
            {
                if (showDialogs)
                {
                    EditorUtility.DisplayDialog("Generate UIFormId",
                        "No UIFormCatalog asset or scene UIComponent entries found.", "OK");
                }
                return -1;
            }

            string content = BuildSource(collected, out int formCount);
            string dir = Path.GetDirectoryName(outputPath);
            if (!string.IsNullOrEmpty(dir) && !Directory.Exists(dir)) Directory.CreateDirectory(dir);
            if (!File.Exists(outputPath) || File.ReadAllText(outputPath) != content) File.WriteAllText(outputPath, content);
            if (showDialogs) AssetDatabase.Refresh();
            return formCount;
        }

        internal static string BuildSource(IReadOnlyList<UIComponent.UIFormDefConfig> collected, out int formCount)
        {
            var sb = new StringBuilder();
            sb.AppendLine("//------------------------------------------------------------");
            sb.AppendLine("// EjoyGame - Auto-generated. Do NOT edit manually.");
            sb.AppendLine("// Source: UIFormCatalog assets + UIComponent inspector.");
            sb.AppendLine("// Regenerate via menu: EjoyFramework/Core/UI/Generate UIFormId.");
            sb.AppendLine("//------------------------------------------------------------");
            sb.AppendLine();
            sb.AppendLine("namespace " + DefaultNamespace);
            sb.AppendLine("{");
            sb.AppendLine("    public static class UIFormId");
            sb.AppendLine("    {");

            formCount = 0;
            var seenIds = new HashSet<int>();
            var seenNames = new HashSet<string>(System.StringComparer.Ordinal) { "UIFormId" };

            for (int i = 0; i < collected.Count; i++)
            {
                var cfg = collected[i];
                if (cfg == null || cfg.Id == 0 || string.IsNullOrEmpty(cfg.AssetPath)) continue;
                if (!seenIds.Add(cfg.Id)) continue;

                string name = DeriveIdentifier(cfg.AssetPath);
                if (!seenNames.Add(name))
                {
                    string suffix = cfg.Id.ToString(CultureInfo.InvariantCulture).Replace("-", "Min");
                    name += "_" + suffix;
                    while (!seenNames.Add(name)) name += "_";
                }

                sb.AppendFormat("        /// <summary>{0} (group: {1})</summary>", EscapeComment(cfg.AssetPath), EscapeComment(cfg.GroupName)).AppendLine();
                sb.AppendFormat(CultureInfo.InvariantCulture, "        public const int {0} = {1};", name, cfg.Id).AppendLine();
                formCount++;
            }

            sb.AppendLine("    }");
            sb.AppendLine("}");

            return sb.ToString();
        }

        private static string EscapeComment(string value)
        {
            if (string.IsNullOrEmpty(value)) return string.Empty;
            var text = new StringBuilder(value.Length);
            foreach (char c in value)
                text.Append(char.IsControl(c) || c == '\u2028' || c == '\u2029' ? ' ' : c);
            return System.Security.SecurityElement.Escape(text.ToString());
        }

        private static string DeriveIdentifier(string assetPath)
        {
            if (string.IsNullOrEmpty(assetPath)) return "Unknown";
            string fileName = Path.GetFileNameWithoutExtension(assetPath);
            var sb = new StringBuilder(fileName.Length);
            foreach (var c in fileName)
            {
                if (char.IsLetterOrDigit(c) || c == '_') sb.Append(c);
                else sb.Append('_');
            }
            string id = sb.ToString();
            if (id.Length == 0 || char.IsDigit(id[0])) id = "_" + id;
            return CodeBuilder.IsCSharpKeyword(id) ? "_" + id : id;
        }
    }
}
