//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.IO;
using System.Text;
using NUnit.Framework;
using EjoyFramework.Core.Blobs;
using EjoyFramework.Core.Unity.Editor.Config;

using EjoyFramework.Core;
namespace EjoyFramework.Tests
{
    /// <summary>
    /// 配置工具链单测（Phase 15）。
    /// 覆盖：CSV 解析（含引号转义）/ Schema 解析（含 reference 类型）/
    ///       Validator 重复 Id / 类型 mismatch / 外键引用 / DataRowGenerator 代码片段。
    /// </summary>
    public class ConfigToolchainTests
    {
        [Test]
        public void CsvParser_SimpleRow()
        {
            var rows = CsvParser.Parse("a,b,c\n1,2,3");
            Assert.AreEqual(2, rows.Count);
            CollectionAssert.AreEqual(new[] { "a", "b", "c" }, rows[0]);
            CollectionAssert.AreEqual(new[] { "1", "2", "3" }, rows[1]);
        }

        [Test]
        public void CsvParser_HandlesQuotedFields_AndEscapedQuotes()
        {
            var rows = CsvParser.Parse("Id,Name\n1,\"Hello, World\"\n2,\"She said \"\"hi\"\"\"");
            Assert.AreEqual(3, rows.Count);
            Assert.AreEqual("Hello, World", rows[1][1]);
            Assert.AreEqual("She said \"hi\"", rows[2][1]);
        }

        [Test]
        public void Schema_RequiresIdColumn()
        {
            var rows = new List<string[]>
            {
                new[] { "Name", "Hp" },
                new[] { "string", "int" },
            };
            Assert.Throws<FrameworkException>(() => ConfigTableSchema.Parse("NoId", rows));
        }

        [Test]
        public void Schema_ParsesReferenceType()
        {
            var rows = new List<string[]>
            {
                new[] { "Id", "SkillId" },
                new[] { "int", "reference:Skill" },
            };
            var s = ConfigTableSchema.Parse("Hero", rows);
            Assert.AreEqual(2, s.Columns.Count);
            Assert.AreEqual("reference", s.Columns[1].Type);
            Assert.AreEqual("Skill", s.Columns[1].ReferenceTarget);
        }

        [Test]
        public void Validator_DuplicateId_ReportsError()
        {
            var schema = ConfigTableSchema.Parse("T", new List<string[]>
            {
                new[] { "Id", "Name" },
                new[] { "int", "string" },
            });
            var data = new List<string[]>
            {
                new[] { "1", "A" },
                new[] { "1", "B" },   // dup
            };
            var errs = ConfigValidator.Validate(schema, data, new ConfigValidator.ValidationContext());
            Assert.AreEqual(1, errs.Count);
            StringAssert.Contains("duplicate Id 1", errs[0]);
        }

        [Test]
        public void Validator_TypeMismatch_ReportsError()
        {
            var schema = ConfigTableSchema.Parse("T", new List<string[]>
            {
                new[] { "Id", "Hp" },
                new[] { "int", "int" },
            });
            var data = new List<string[]>
            {
                new[] { "1", "abc" },   // Hp not int
            };
            var errs = ConfigValidator.Validate(schema, data, new ConfigValidator.ValidationContext());
            Assert.GreaterOrEqual(errs.Count, 1);
            StringAssert.Contains("not int", errs[0]);
        }

        [Test]
        public void Validator_ReferenceTarget_Missing_ReportsError()
        {
            var ctx = new ConfigValidator.ValidationContext();
            // 先加载 Skill 表（仅 Id=10）
            var skillSchema = ConfigTableSchema.Parse("Skill", new List<string[]>
            {
                new[] { "Id", "Name" },
                new[] { "int", "string" },
            });
            ConfigValidator.Validate(skillSchema, new List<string[]> { new[] { "10", "Fireball" } }, ctx);

            // 再加载 Hero 表引用 Skill
            var heroSchema = ConfigTableSchema.Parse("Hero", new List<string[]>
            {
                new[] { "Id", "SkillId" },
                new[] { "int", "reference:Skill" },
            });
            var heroData = new List<string[]>
            {
                new[] { "1", "10" },   // OK
                new[] { "2", "999" },  // 不存在
            };
            var errs = ConfigValidator.Validate(heroSchema, heroData, ctx);
            Assert.AreEqual(1, errs.Count);
            StringAssert.Contains("Skill.999", errs[0]);
        }

        [Test]
        public void ConfigExporter_EndToEnd_CsvWithCrossTableForeignKey_EmitsBlobAndGeneratedCode()
        {
            string tempRoot = Path.Combine(TestTempPaths.Root, "EjoyConfigExporter_" + Guid.NewGuid().ToString("N"));
            string srcDir = Path.Combine(tempRoot, "src");
            string runtimeCodeDir = Path.Combine(tempRoot, "runtime_gen");
            string editorCodeDir = Path.Combine(tempRoot, "editor_gen");
            string sidecarDir = Path.Combine(tempRoot, "sidecar");
            string blobPath = Path.Combine(tempRoot, "out", "ConfigTables.ejcb");
            Directory.CreateDirectory(srcDir);

            try
            {
                string skillCsv = Path.Combine(srcDir, "Skill.csv");
                string heroCsv = Path.Combine(srcDir, "Hero.csv");
                File.WriteAllText(skillCsv, "Id,Name,Cooldown\nint,string,float\n10,Fireball,3.5\n20,Blink,8.0\n", Encoding.UTF8);
                File.WriteAllText(heroCsv, "Id,Name,Hp,PrimarySkill\nint,string,int,reference:Skill\n1,\"Arthur, King\",500,10\n2,Merlin,320,20\n", Encoding.UTF8);

                ConfigExporter.ExportReport report = ConfigExporter.Export(
                    new[] { heroCsv, skillCsv },
                    blobPath,
                    runtimeCodeDir,
                    editorCodeDir,
                    sidecarDir,
                    refreshAssetDatabase: false);

                Assert.IsTrue(report.Success, string.Join("\n", report.Errors));
                Assert.AreEqual(2, report.TableCount);
                Assert.AreEqual(4, report.TotalRowCount);
                Assert.IsTrue(File.Exists(blobPath));
                Assert.IsTrue(File.Exists(Path.Combine(runtimeCodeDir, "HeroTable.g.cs")));
                Assert.IsTrue(File.Exists(Path.Combine(runtimeCodeDir, "SkillTable.g.cs")));
                Assert.IsTrue(File.Exists(Path.Combine(runtimeCodeDir, "ConfigBlobSchema.g.cs")));
                Assert.IsTrue(File.Exists(Path.Combine(editorCodeDir, "ConfigBlobBuild.g.cs")));

                string heroBuilderCode = File.ReadAllText(Path.Combine(editorCodeDir, "HeroTableBuilder.g.cs"), Encoding.UTF8);
                StringAssert.Contains("ParseCsvText", heroBuilderCode);

                ConfigBlob blob = ConfigBlobFile.OpenFile(blobPath, report.SchemaHash, allowMemoryMapping: false);
                try
                {
                    Assert.AreEqual(2, blob.TableCount);
                    Assert.IsTrue(blob.TryGetTable("Hero", out ConfigTableView heroView));
                    Assert.AreEqual(2, heroView.RowCount);
                    Assert.GreaterOrEqual(heroView.FindRowOffset(1), 0);
                    Assert.GreaterOrEqual(heroView.FindRowOffset(2), 0);
                }
                finally
                {
                    blob.Release();
                }
            }
            finally
            {
                if (Directory.Exists(tempRoot)) Directory.Delete(tempRoot, true);
            }
        }

        [Test]
        public void ConfigExporter_BrokenForeignKey_AbortsAtomicallyWithoutWritingBlobOrCode()
        {
            string tempRoot = Path.Combine(TestTempPaths.Root, "EjoyConfigExporterFail_" + Guid.NewGuid().ToString("N"));
            string srcDir = Path.Combine(tempRoot, "src");
            string runtimeCodeDir = Path.Combine(tempRoot, "runtime_gen");
            string editorCodeDir = Path.Combine(tempRoot, "editor_gen");
            string blobPath = Path.Combine(tempRoot, "out", "ConfigTables.ejcb");
            Directory.CreateDirectory(srcDir);

            try
            {
                string skillCsv = Path.Combine(srcDir, "Skill.csv");
                string heroCsv = Path.Combine(srcDir, "Hero.csv");
                File.WriteAllText(skillCsv, "Id,Name\nint,string\n10,Fireball\n", Encoding.UTF8);
                File.WriteAllText(heroCsv, "Id,SkillId\nint,reference:Skill\n1,999\n", Encoding.UTF8);

                ConfigExporter.ExportReport report = ConfigExporter.Export(
                    new[] { heroCsv, skillCsv },
                    blobPath,
                    runtimeCodeDir,
                    editorCodeDir,
                    sidecarDir: Path.Combine(tempRoot, "sidecar"),
                    refreshAssetDatabase: false);

                Assert.IsFalse(report.Success);
                StringAssert.Contains("Skill.999", string.Join("\n", report.Errors));
                Assert.IsFalse(File.Exists(blobPath));
                Assert.IsFalse(Directory.Exists(runtimeCodeDir));
            }
            finally
            {
                if (Directory.Exists(tempRoot)) Directory.Delete(tempRoot, true);
            }
        }
    }
}
