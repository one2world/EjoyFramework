//------------------------------------------------------------
// EjoyGame Framework Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using EjoyFramework.Core.Blobs;
using EjoyFramework.Core.Unity.Editor.CodeGen;

namespace EjoyFramework.Core.Unity.Editor.Config
{
    /// <summary>
    /// 进程内零域重载的 <see cref="ConfigBlob"/> 二进制编译器：
    /// 输入一组 <see cref="ConfigBlobSchemaSource.TableSource"/>（来自 <c>*.csv</c> 或 <c>*.txt</c>），
    /// 先执行两遍跨表完整性校验（主键唯一、列类型、跨表 <c>reference:TargetTable</c> 外键），
    /// 再严格按 <see cref="ConfigBlobLayout"/> 的同一套偏移常量直接经 <see cref="ConfigBlobWriter"/> 编译出 <c>.ejcb</c> 二进制。
    /// </summary>
    public static class ConfigBlobCompiler
    {
        public sealed class CompileResult
        {
            public bool Success;
            public byte[] BlobBytes;
            public ulong SchemaHash;
            public int TableCount;
            public int TotalRowCount;
            public List<ConfigBlobLayout.TableLayout> Layouts = new List<ConfigBlobLayout.TableLayout>();
            public List<string> Errors = new List<string>();
        }

        /// <summary>
        /// 校验并将一组配置表源编译为单个 <c>.ejcb</c> 二进制字节流。
        /// </summary>
        public static CompileResult Compile(IReadOnlyList<ConfigBlobSchemaSource.TableSource> sources)
        {
            var result = new CompileResult();
            if (sources == null || sources.Count == 0)
            {
                result.Errors.Add("No configuration table sources provided.");
                return result;
            }

            // 1) 重名表检测
            var byName = new Dictionary<string, List<string>>(StringComparer.Ordinal);
            for (int i = 0; i < sources.Count; i++)
            {
                ConfigBlobSchemaSource.TableSource src = sources[i];
                if (src == null || src.Schema == null) continue;
                if (!byName.TryGetValue(src.TableName, out List<string> list))
                {
                    list = new List<string>();
                    byName.Add(src.TableName, list);
                }
                list.Add(src.SourcePath ?? src.TableName);
            }

            foreach (KeyValuePair<string, List<string>> kv in byName)
            {
                if (kv.Value.Count > 1)
                {
                    result.Errors.Add("Duplicate table name '" + kv.Key + "': " + string.Join(" | ", kv.Value));
                }
            }
            if (result.Errors.Count > 0) return result;

            // 2) Pass 1 收集全部表主键 Id（保证跨表外键与字母序无关）
            var validationCtx = new ConfigValidator.ValidationContext();
            for (int i = 0; i < sources.Count; i++)
            {
                ConfigBlobSchemaSource.TableSource src = sources[i];
                ConfigValidator.CollectIds(src.Schema, src.Rows, validationCtx);
            }

            // 3) Pass 2 校验每张表的数据合法性与外键，并构建布局
            var entries = new List<(ConfigBlobSchemaSource.TableSource Source, ConfigBlobLayout.TableLayout Layout)>(sources.Count);
            for (int i = 0; i < sources.Count; i++)
            {
                ConfigBlobSchemaSource.TableSource src = sources[i];
                List<string> tableErrors = ConfigValidator.Validate(src.Schema, src.Rows, validationCtx);
                if (tableErrors.Count > 0)
                {
                    result.Errors.AddRange(tableErrors);
                    continue;
                }

                try
                {
                    ConfigBlobLayout.TableLayout layout = ConfigBlobLayout.Build(src.Schema, src.SourcePath);
                    entries.Add((src, layout));
                }
                catch (Exception ex)
                {
                    result.Errors.Add("[" + src.TableName + "] " + ex.Message);
                }
            }

            if (result.Errors.Count > 0) return result;

            // 按表名 Ordinal 排序，保证与 ConfigBlobGenerator.BuildSchemaFile 的合并 SchemaHash 完全一致
            entries.Sort((a, b) => string.CompareOrdinal(a.Layout.TableName, b.Layout.TableName));

            var layouts = new List<ConfigBlobLayout.TableLayout>(entries.Count);
            for (int i = 0; i < entries.Count; i++) layouts.Add(entries[i].Layout);

            ulong schemaHash = ConfigBlobLayout.ComputeBlobSchemaHash(layouts);
            var writer = new ConfigBlobWriter(schemaHash);
            int totalRows = 0;

            for (int i = 0; i < entries.Count; i++)
            {
                ConfigBlobSchemaSource.TableSource src = entries[i].Source;
                ConfigBlobLayout.TableLayout layout = entries[i].Layout;
                WriteTable(writer, layout, src.Rows);
                totalRows += src.Rows.Count;
            }

            result.Success = true;
            result.BlobBytes = writer.Build();
            result.SchemaHash = schemaHash;
            result.TableCount = entries.Count;
            result.TotalRowCount = totalRows;
            result.Layouts = layouts;
            return result;
        }

        /// <summary>
        /// 从磁盘源文件路径集合编译并写入目标 <c>.ejcb</c> 文件。
        /// </summary>
        public static CompileResult CompileFilesToDisk(IReadOnlyList<string> sourcePaths, string outputBlobPath)
        {
            if (string.IsNullOrEmpty(outputBlobPath))
            {
                throw new ArgumentException("Output blob path is empty.", nameof(outputBlobPath));
            }

            var loaded = new List<ConfigBlobSchemaSource.TableSource>();
            var loadErrors = new List<string>();
            if (sourcePaths != null)
            {
                for (int i = 0; i < sourcePaths.Count; i++)
                {
                    try
                    {
                        loaded.Add(ConfigBlobSchemaSource.Load(sourcePaths[i]));
                    }
                    catch (Exception ex)
                    {
                        loadErrors.Add("[" + sourcePaths[i] + "] " + ex.Message);
                    }
                }
            }

            if (loadErrors.Count > 0)
            {
                return new CompileResult { Success = false, Errors = loadErrors };
            }

            CompileResult result = Compile(loaded);
            if (result.Success)
            {
                string dir = Path.GetDirectoryName(outputBlobPath);
                if (!string.IsNullOrEmpty(dir) && !Directory.Exists(dir))
                {
                    Directory.CreateDirectory(dir);
                }
                File.WriteAllBytes(outputBlobPath, result.BlobBytes);
            }
            return result;
        }

        private static void WriteTable(
            ConfigBlobWriter writer,
            ConfigBlobLayout.TableLayout layout,
            List<string[]> rows)
        {
            writer.BeginTable(layout.TableName, layout.RowSize);
            for (int r = 0; r < rows.Count; r++)
            {
                string[] cols = rows[r];
                int pk = int.Parse(cols[layout.PrimaryKey.SourceColumnIndex], NumberStyles.Integer, CultureInfo.InvariantCulture);
                int rowIndex = writer.AddRow(pk);

                for (int f = 0; f < layout.Fields.Count; f++)
                {
                    ConfigBlobLayout.FieldLayout field = layout.Fields[f];
                    string raw = cols[field.SourceColumnIndex];
                    switch (field.Kind)
                    {
                        case ConfigBlobLayout.FieldKind.Int32:
                            writer.SetInt32(rowIndex, field.Offset, int.Parse(raw, NumberStyles.Integer, CultureInfo.InvariantCulture));
                            break;
                        case ConfigBlobLayout.FieldKind.Int64:
                            writer.SetInt64(rowIndex, field.Offset, long.Parse(raw, NumberStyles.Integer, CultureInfo.InvariantCulture));
                            break;
                        case ConfigBlobLayout.FieldKind.Int16:
                            writer.SetInt16(rowIndex, field.Offset, short.Parse(raw, NumberStyles.Integer, CultureInfo.InvariantCulture));
                            break;
                        case ConfigBlobLayout.FieldKind.Byte:
                            writer.SetByte(rowIndex, field.Offset, byte.Parse(raw, NumberStyles.Integer, CultureInfo.InvariantCulture));
                            break;
                        case ConfigBlobLayout.FieldKind.Bool:
                            writer.SetBoolean(rowIndex, field.Offset, bool.Parse(raw.Trim()));
                            break;
                        case ConfigBlobLayout.FieldKind.Single:
                            writer.SetSingle(rowIndex, field.Offset, float.Parse(raw, NumberStyles.Float, CultureInfo.InvariantCulture));
                            break;
                        case ConfigBlobLayout.FieldKind.Double:
                            writer.SetDouble(rowIndex, field.Offset, double.Parse(raw, NumberStyles.Float, CultureInfo.InvariantCulture));
                            break;
                        case ConfigBlobLayout.FieldKind.String:
                            writer.SetString(rowIndex, field.Offset, raw ?? string.Empty);
                            break;
                        default:
                            throw new FrameworkException("Unsupported ConfigBlob FieldKind: " + field.Kind);
                    }
                }
            }
            writer.EndTable();
        }
    }
}
