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
using UnityEditor;
using UnityEngine;

namespace EjoyFramework.Core.Unity.Editor.Config
{
    /// <summary>
    /// 统一配置表只读浏览器（全面取代旧版 <c>DataTableInspector</c>）：
    ///   • 模式 1（Source Tables）：浏览工程内的 <c>*.csv</c> 与 <c>*.txt</c> 配置源表，带列名/类型头与关键字搜索过滤。
    ///   • 模式 2（Compiled .ejcb Blob）：直接读取并校验编译后的 <c>ConfigTables.ejcb</c> 二进制容器，
    ///     展示 SchemaHash、表目录项（NameHash / RowCount / RowSize），并在匹配到源表 Schema 时直接从二进制内存解码预览所有行数据。
    /// </summary>
    public sealed class ConfigTableInspector : EditorWindow
    {
        private int m_Mode;
        private string m_SourceDir = ConfigExporter.DefaultSourceDir;
        private string m_BlobPath = ConfigExporter.DefaultBlobOutputPath;
        private string m_SearchFilter = string.Empty;

        private readonly List<string> m_SourceFiles = new List<string>();
        private int m_SelectedSourceIndex = -1;
        private ConfigBlobSchemaSource.TableSource m_CurrentSource;

        private string m_BlobSummary;
        private readonly List<BlobTablePreview> m_BlobTables = new List<BlobTablePreview>();
        private int m_SelectedBlobTableIndex = -1;
        private Vector2 m_Scroll;

        private sealed class BlobTablePreview
        {
            public string DisplayName;
            public ulong NameHash;
            public int RowCount;
            public int RowSize;
            public string[] Headers;
            public List<string[]> DecodedRows;
        }

        [MenuItem("EjoyFramework/Core/Config/Config Table Inspector")]
        public static void Open()
        {
            GetWindow<ConfigTableInspector>("Config Inspector").Show();
        }

        private void OnEnable()
        {
            RefreshSources();
        }

        private void OnGUI()
        {
            int nextMode = GUILayout.Toolbar(m_Mode, new[] { "Source Tables (.csv / .txt)", "Compiled Binary (.ejcb)" });
            if (nextMode != m_Mode)
            {
                m_Mode = nextMode;
                if (m_Mode == 0) RefreshSources();
                else InspectBlobFile();
            }

            EditorGUILayout.Space(4f);
            if (m_Mode == 0)
            {
                DrawSourceMode();
            }
            else
            {
                DrawBlobMode();
            }
        }

        private void DrawSourceMode()
        {
            using (new EditorGUILayout.HorizontalScope())
            {
                EditorGUILayout.LabelField("Dir:", GUILayout.Width(32f));
                m_SourceDir = EditorGUILayout.TextField(m_SourceDir);
                if (GUILayout.Button("Refresh", GUILayout.Width(72f))) RefreshSources();
                if (GUILayout.Button("Export .ejcb", GUILayout.Width(96f))) ConfigExporter.ExportAll();
            }

            if (m_SourceFiles.Count == 0)
            {
                EditorGUILayout.HelpBox("目录 '" + m_SourceDir + "' 下未找到任何 .csv 或 .txt 配置源表。", MessageType.Info);
                return;
            }

            int nextIdx = EditorGUILayout.Popup("Table:", m_SelectedSourceIndex, m_SourceFiles.ToArray());
            if (nextIdx != m_SelectedSourceIndex && nextIdx >= 0 && nextIdx < m_SourceFiles.Count)
            {
                m_SelectedSourceIndex = nextIdx;
                LoadSourceTable(m_SourceFiles[m_SelectedSourceIndex]);
            }

            if (m_CurrentSource == null || m_CurrentSource.Schema == null) return;

            m_SearchFilter = EditorGUILayout.TextField("Search:", m_SearchFilter);
            EditorGUILayout.LabelField(
                string.Format("Table: {0}   |   Columns: {1}   |   Rows: {2}",
                    m_CurrentSource.TableName, m_CurrentSource.Schema.Columns.Count, m_CurrentSource.Rows.Count),
                EditorStyles.miniBoldLabel);

            var headers = new string[m_CurrentSource.Schema.Columns.Count];
            for (int c = 0; c < headers.Length; c++)
            {
                ConfigTableSchema.ColumnSchema col = m_CurrentSource.Schema.Columns[c];
                string typeTag = string.IsNullOrEmpty(col.ReferenceTarget) ? col.Type : ("ref:" + col.ReferenceTarget);
                headers[c] = col.Name + " (" + typeTag + ")";
            }

            DrawGrid(headers, m_CurrentSource.Rows);
        }

        private void DrawBlobMode()
        {
            using (new EditorGUILayout.HorizontalScope())
            {
                EditorGUILayout.LabelField("Blob:", GUILayout.Width(38f));
                m_BlobPath = EditorGUILayout.TextField(m_BlobPath);
                if (GUILayout.Button("Inspect", GUILayout.Width(80f))) InspectBlobFile();
            }

            if (!string.IsNullOrEmpty(m_BlobSummary))
            {
                EditorGUILayout.HelpBox(m_BlobSummary, m_BlobTables.Count > 0 ? MessageType.Info : MessageType.Warning);
            }

            if (m_BlobTables.Count == 0) return;

            var names = new string[m_BlobTables.Count];
            for (int i = 0; i < m_BlobTables.Count; i++) names[i] = m_BlobTables[i].DisplayName;

            m_SelectedBlobTableIndex = Mathf.Clamp(m_SelectedBlobTableIndex, 0, m_BlobTables.Count - 1);
            m_SelectedBlobTableIndex = EditorGUILayout.Popup("Binary Table:", m_SelectedBlobTableIndex, names);
            m_SearchFilter = EditorGUILayout.TextField("Search:", m_SearchFilter);

            BlobTablePreview table = m_BlobTables[m_SelectedBlobTableIndex];
            EditorGUILayout.LabelField(
                string.Format("NameHash: 0x{0:X16}   |   Rows: {1}   |   RowSize: {2} B",
                    table.NameHash, table.RowCount, table.RowSize),
                EditorStyles.miniBoldLabel);

            if (table.Headers != null && table.DecodedRows != null)
            {
                DrawGrid(table.Headers, table.DecodedRows);
            }
            else
            {
                EditorGUILayout.HelpBox("未在默认源表目录中找到匹配该 NameHash 的源表 Schema，仅展示二进制表头元数据。", MessageType.Info);
            }
        }

        private void DrawGrid(string[] headers, List<string[]> rows)
        {
            m_Scroll = EditorGUILayout.BeginScrollView(m_Scroll);

            using (new EditorGUILayout.HorizontalScope())
            {
                EditorGUILayout.LabelField("#", EditorStyles.boldLabel, GUILayout.Width(42f));
                for (int c = 0; c < headers.Length; c++)
                {
                    EditorGUILayout.LabelField(headers[c], EditorStyles.boldLabel, GUILayout.MinWidth(110f));
                }
            }

            const int maxDisplayRows = 500;
            int shown = 0;
            for (int r = 0; r < rows.Count; r++)
            {
                string[] row = rows[r];
                if (!MatchesFilter(row, m_SearchFilter)) continue;
                if (shown >= maxDisplayRows)
                {
                    EditorGUILayout.LabelField("... (showing first " + maxDisplayRows + " matching rows)", EditorStyles.miniLabel);
                    break;
                }

                using (new EditorGUILayout.HorizontalScope())
                {
                    EditorGUILayout.LabelField((r + 1).ToString(CultureInfo.InvariantCulture), GUILayout.Width(42f));
                    for (int c = 0; c < row.Length; c++)
                    {
                        EditorGUILayout.SelectableLabel(row[c] ?? string.Empty, EditorStyles.textField,
                            GUILayout.Height(EditorGUIUtility.singleLineHeight), GUILayout.MinWidth(110f));
                    }
                }
                shown++;
            }

            EditorGUILayout.EndScrollView();
        }

        private static bool MatchesFilter(string[] row, string filter)
        {
            if (string.IsNullOrWhiteSpace(filter)) return true;
            for (int i = 0; i < row.Length; i++)
            {
                if (row[i] != null && row[i].IndexOf(filter, StringComparison.OrdinalIgnoreCase) >= 0)
                {
                    return true;
                }
            }
            return false;
        }

        private void RefreshSources()
        {
            m_SourceFiles.Clear();
            m_SelectedSourceIndex = -1;
            m_CurrentSource = null;

            if (!Directory.Exists(m_SourceDir)) return;
            foreach (string f in Directory.GetFiles(m_SourceDir, "*.csv", SearchOption.AllDirectories))
                m_SourceFiles.Add(f.Replace('\\', '/'));
            foreach (string f in Directory.GetFiles(m_SourceDir, "*.txt", SearchOption.AllDirectories))
                m_SourceFiles.Add(f.Replace('\\', '/'));
            m_SourceFiles.Sort(StringComparer.Ordinal);

            if (m_SourceFiles.Count > 0)
            {
                m_SelectedSourceIndex = 0;
                LoadSourceTable(m_SourceFiles[0]);
            }
        }

        private void LoadSourceTable(string path)
        {
            try
            {
                m_CurrentSource = ConfigBlobSchemaSource.Load(path);
            }
            catch (Exception ex)
            {
                m_CurrentSource = null;
                Debug.LogError("[ConfigTableInspector] Failed to parse '" + path + "': " + ex.Message);
            }
        }

        private void InspectBlobFile()
        {
            m_BlobTables.Clear();
            m_SelectedBlobTableIndex = -1;
            if (string.IsNullOrEmpty(m_BlobPath) || !File.Exists(m_BlobPath))
            {
                m_BlobSummary = "二进制文件不存在：" + m_BlobPath + "。请先执行 EjoyFramework/Core/Config/Export ConfigBlob。";
                return;
            }

            try
            {
                byte[] bytes = File.ReadAllBytes(m_BlobPath);
                if (bytes.Length < ConfigBlob.HeaderSize)
                {
                    m_BlobSummary = "文件长度不足 32 字节（损坏或截断）。";
                    return;
                }

                // 从文件头第 8..15 字节直接读取自身记录的 schemaHash 打开只读探针视图
                ulong embeddedSchemaHash = BitConverter.ToUInt64(bytes, 8);
                var layoutsByHash = DiscoverKnownLayoutsByHash();

                ConfigBlob blob = ConfigBlob.Open(new NativeAllocBlobSource(bytes), embeddedSchemaHash);
                try
                {
                    m_BlobSummary = string.Format(
                        "Loaded '{0}'  |  Size: {1} B  |  SchemaHash: 0x{2:X16}  |  Tables: {3}",
                        m_BlobPath, blob.Length, blob.SchemaHash, blob.TableCount);

                    for (int t = 0; t < blob.TableCount; t++)
                    {
                        ulong hash = blob.GetTableNameHash(t);
                        blob.TryGetTable(hash, out ConfigTableView view);

                        var preview = new BlobTablePreview
                        {
                            NameHash = hash,
                            RowCount = view.RowCount,
                            RowSize = view.RowSize,
                            DisplayName = "0x" + hash.ToString("X16") + " (" + view.RowCount + " rows)",
                        };

                        if (layoutsByHash.TryGetValue(hash, out ConfigBlobLayout.TableLayout layout))
                        {
                            preview.DisplayName = layout.TableName + " (" + view.RowCount + " rows)";
                            DecodeTableRows(blob, view, layout, preview);
                        }
                        m_BlobTables.Add(preview);
                    }

                    if (m_BlobTables.Count > 0) m_SelectedBlobTableIndex = 0;
                }
                finally
                {
                    blob.Release();
                }
            }
            catch (Exception ex)
            {
                m_BlobSummary = "解析 .ejcb 失败：" + ex.Message;
            }
        }

        private static Dictionary<ulong, ConfigBlobLayout.TableLayout> DiscoverKnownLayoutsByHash()
        {
            var map = new Dictionary<ulong, ConfigBlobLayout.TableLayout>();
            string[] sources = ConfigBlobGenerator.DiscoverProjectTableSources();
            for (int i = 0; i < sources.Length; i++)
            {
                try
                {
                    ConfigBlobSchemaSource.TableSource src = ConfigBlobSchemaSource.Load(sources[i]);
                    ConfigBlobLayout.TableLayout layout = ConfigBlobLayout.Build(src.Schema, src.SourcePath);
                    map[layout.NameHash] = layout;
                }
                catch
                {
                    // 忽略坏源表，仅尽力解码能匹配上的表
                }
            }
            return map;
        }

        private static void DecodeTableRows(
            ConfigBlob blob,
            ConfigTableView view,
            ConfigBlobLayout.TableLayout layout,
            BlobTablePreview preview)
        {
            List<ConfigBlobLayout.FieldLayout> fields = layout.FieldsInDeclarationOrder;
            preview.Headers = new string[fields.Count];
            for (int f = 0; f < fields.Count; f++)
            {
                preview.Headers[f] = fields[f].Name + " (" + fields[f].DeclaredType + ")";
            }

            preview.DecodedRows = new List<string[]>(view.RowCount);
            for (int r = 0; r < view.RowCount; r++)
            {
                int rowOffset = view.GetRowOffsetByIndex(r);
                var cells = new string[fields.Count];
                for (int f = 0; f < fields.Count; f++)
                {
                    ConfigBlobLayout.FieldLayout field = fields[f];
                    int at = rowOffset + field.Offset;
                    switch (field.Kind)
                    {
                        case ConfigBlobLayout.FieldKind.Int32:
                            cells[f] = blob.ReadInt32(at).ToString(CultureInfo.InvariantCulture);
                            break;
                        case ConfigBlobLayout.FieldKind.Int64:
                            cells[f] = blob.ReadInt64(at).ToString(CultureInfo.InvariantCulture);
                            break;
                        case ConfigBlobLayout.FieldKind.Int16:
                            cells[f] = blob.ReadInt16(at).ToString(CultureInfo.InvariantCulture);
                            break;
                        case ConfigBlobLayout.FieldKind.Byte:
                            cells[f] = blob.ReadByte(at).ToString(CultureInfo.InvariantCulture);
                            break;
                        case ConfigBlobLayout.FieldKind.Bool:
                            cells[f] = blob.ReadBoolean(at) ? "true" : "false";
                            break;
                        case ConfigBlobLayout.FieldKind.Single:
                            cells[f] = blob.ReadSingle(at).ToString(CultureInfo.InvariantCulture);
                            break;
                        case ConfigBlobLayout.FieldKind.Double:
                            cells[f] = blob.ReadDouble(at).ToString(CultureInfo.InvariantCulture);
                            break;
                        case ConfigBlobLayout.FieldKind.String:
                            cells[f] = blob.ReadString(at).ToString();
                            break;
                    }
                }
                preview.DecodedRows.Add(cells);
            }
        }
    }
}
