//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using EjoyFramework.Core.Unity.Editor.CodeGen;
using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor.Config
{
    /// <summary>
    /// 统一配置表一键导出管线（CSV / TAB 源表 → 跨表外键校验 → 零分配 ConfigBlob 代码生成 + <c>.ejcb</c> 二进制落盘）。
    /// 全面取代旧版 <c>DataTable (.txt + IDataRow)</c> 导出链路，一次执行同时完成强类型访问器生成与二进制数据编译，无需等待域重载二次触发。
    ///
    /// 菜单：<c>EjoyFramework/Core/Config/Export ConfigBlob</c>
    /// 默认输入：<c>Assets/Configs/Source</c> 与 <c>Assets/Configs/Tables</c> 下的 <c>*.csv</c> / <c>*.txt</c>
    /// 默认输出：
    ///   • <c>Assets/StreamingAssets/ConfigTables.ejcb</c>（运行时零解析二进制容器）
    ///   • <c>Assets/Generated/ConfigBlob/*.g.cs</c>（<c>XxxRow</c> / <c>XxxTable</c> / <c>ConfigBlobSchema</c>）
    ///   • <c>Assets/Editor/Generated/ConfigBlob/*.g.cs</c>（<c>XxxTableBuilder</c> / <c>ConfigBlobBuild</c>）
    /// </summary>
    public static class ConfigExporter
    {
        public const string DefaultSourceDir = "Assets/Configs/Source";
        public const string SecondarySourceDir = "Assets/Configs/Tables";
        public const string DefaultBlobOutputPath = "Assets/StreamingAssets/ConfigTables.ejcb";

        public sealed class ExportReport
        {
            public bool Success;
            public int TableCount;
            public int TotalRowCount;
            public int BlobByteLength;
            public ulong SchemaHash;
            public CodeGenResult CodeGen;
            public List<string> Errors = new List<string>();
        }

        [MenuItem("EjoyFramework/Core/Config/Export ConfigBlob")]
        public static void ExportAll()
        {
            string[] sources = ConfigBlobGenerator.DiscoverProjectTableSources();
            if (sources.Length == 0)
            {
                EditorUtility.DisplayDialog(
                    "ConfigExporter",
                    "未发现任何配置表源文件（*.csv / *.txt）。\n\n" +
                    "请将策划源表放入以下目录之一后重试：\n" +
                    "  • " + DefaultSourceDir + "\n" +
                    "  • " + SecondarySourceDir,
                    "OK");
                return;
            }

            ExportReport report = Export(
                sources,
                DefaultBlobOutputPath,
                ConfigBlobGenerator.RuntimeOutputDir,
                ConfigBlobGenerator.EditorOutputDir,
                sidecarDir: null,
                refreshAssetDatabase: true);

            if (!report.Success)
            {
                Debug.LogError("[ConfigExporter] Failed with " + report.Errors.Count + " error(s):\n" + string.Join("\n", report.Errors));
                EditorUtility.DisplayDialog(
                    "ConfigExporter — Validation Failed",
                    "配置表校验或编译失败（共 " + report.Errors.Count + " 处错误），未覆盖旧产物。\n详见 Console 日志。",
                    "OK");
                return;
            }

            var summary = new StringBuilder();
            summary.AppendLine("Tables      : " + report.TableCount);
            summary.AppendLine("Total Rows  : " + report.TotalRowCount);
            summary.AppendLine("SchemaHash  : 0x" + report.SchemaHash.ToString("X16"));
            summary.AppendLine("Binary Size : " + report.BlobByteLength + " bytes");
            summary.AppendLine("Binary Path : " + DefaultBlobOutputPath);
            summary.AppendLine("CodeGen     : " + report.CodeGen);

            Debug.Log("[ConfigExporter] Export ConfigBlob OK:\n" + summary);
            EditorUtility.DisplayDialog("ConfigExporter — OK", summary.ToString(), "OK");
        }

        /// <summary>
        /// 编程式一键导表入口（供 CI 构建脚本与单元测试直接调用）。
        /// 校验存在任何错误时保证原子性：不写入 <c>.ejcb</c>，也不改写 <c>*.g.cs</c>。
        /// </summary>
        public static ExportReport Export(
            IReadOnlyList<string> sourceFiles,
            string outputBlobPath = DefaultBlobOutputPath,
            string runtimeCodeDir = ConfigBlobGenerator.RuntimeOutputDir,
            string editorCodeDir = ConfigBlobGenerator.EditorOutputDir,
            string sidecarDir = null,
            bool refreshAssetDatabase = false)
        {
            var report = new ExportReport();
            if (sourceFiles == null || sourceFiles.Count == 0)
            {
                report.Errors.Add("No source files specified.");
                return report;
            }

            // 1) 先跑全量校验 + 二进制编译（失败时不落盘任何文件）
            ConfigBlobCompiler.CompileResult compiled = ConfigBlobCompiler.CompileFilesToDisk(sourceFiles, outputBlobPath);
            if (!compiled.Success)
            {
                report.Errors.AddRange(compiled.Errors);
                return report;
            }

            // 2) 同步生成/更新强类型 Reader 与 Builder C# 源码
            CodeGenResult codeGen = new ConfigBlobGenerator(sourceFiles, runtimeCodeDir, editorCodeDir, sidecarDir).Run();
            if (codeGen.Skipped > 0)
            {
                report.Errors.Add("ConfigBlobGenerator skipped " + codeGen.Skipped + " table(s): " +
                    (codeGen.Messages != null ? string.Join("; ", codeGen.Messages) : string.Empty));
                return report;
            }

            if (refreshAssetDatabase)
            {
                AssetDatabase.Refresh();
            }

            report.Success = true;
            report.TableCount = compiled.TableCount;
            report.TotalRowCount = compiled.TotalRowCount;
            report.BlobByteLength = compiled.BlobBytes != null ? compiled.BlobBytes.Length : 0;
            report.SchemaHash = compiled.SchemaHash;
            report.CodeGen = codeGen;
            return report;
        }
    }
}
