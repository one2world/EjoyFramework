//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Collections.Generic;
using NUnit.Framework;
using UnityEngine;
using UnityEditor;
using EjoyFramework.Core.Unity.Editor.AssetPipeline;

namespace EjoyFramework.Tests
{
    /// <summary>
    /// AssetChecker 编排器测试：规则反射发现 + 在真实工程子目录上跑出报告。
    /// </summary>
    public class AssetCheckerTests
    {
        [Test]
        public void Rules_Discovers_AllFourCategories()
        {
            AssetChecker.RefreshRules();
            var categories = new HashSet<AssetCheckCategory>();
            foreach (IAssetCheckRule rule in AssetChecker.Rules) categories.Add(rule.Category);

            Assert.IsTrue(categories.Contains(AssetCheckCategory.ImportSettings), "缺 ImportSettings 规则");
            Assert.IsTrue(categories.Contains(AssetCheckCategory.Naming), "缺 Naming 规则");
            Assert.IsTrue(categories.Contains(AssetCheckCategory.Reference), "缺 Reference 规则");
            Assert.IsTrue(categories.Contains(AssetCheckCategory.Size), "缺 Size 规则");
        }

        [Test]
        public void RunAll_ScansKnownAsset()
        {
            string folder = "AssetCheck_" + System.Guid.NewGuid().ToString("N");
            string path = "Assets/" + folder;
            var config = ScriptableObject.CreateInstance<AssetCheckConfig>();
            AssetDatabase.CreateFolder("Assets", folder);
            try
            {
                var texture = new Texture2D(4, 4);
                AssetDatabase.CreateAsset(texture, path + "/Sample.asset");
                config.IncludeDirectories = new List<string> { path };
                config.DetectOrphans = config.DetectDuplicates = false;
                var report = AssetChecker.RunAll(config);
                Assert.Greater(report.ScannedAssetCount, 0);
                Assert.AreEqual(report.Issues.Count, report.ErrorCount + report.WarningCount + report.InfoCount);
            }
            finally
            {
                AssetDatabase.DeleteAsset(path);
                Object.DestroyImmediate(config);
            }
        }
    }
}
