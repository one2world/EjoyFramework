//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using NUnit.Framework;
using EjoyFramework.Core.Blobs;
using EjoyFramework.Core.Config;
using EjoyFramework.Core.Localization;
using EjoyFramework.Tests.TestSupport;
#if UNITY_EDITOR
using EjoyFramework.Core.Unity;
using UnityEngine;
#endif

namespace EjoyFramework.Tests
{
    /// <summary>
    /// 数据加载链回归：验证 IConfigManager / ILocalizationManager / ConfigBlobComponent 完整加载与释放闭环。
    /// </summary>
    public class DataTrioLoadingTests
    {
        // ===== Config =====

        private sealed class StringConfigHelper : IConfigHelper
        {
            public int Releases;
            public bool ReadData(IConfigManager m, string a, object asset, object ud) => ParseData(m, (string)asset, ud);
            public bool ParseData(IConfigManager m, string text, object ud)
            {
                if (text == null) return false;
                foreach (var line in text.Split('\n'))
                {
                    if (string.IsNullOrWhiteSpace(line)) continue;
                    var c = line.Trim().Split('\t');
                    if (c.Length < 5) continue;
                    m.AddConfig(c[0], c[1], c[2], c[3], c[4]);
                }
                return true;
            }
            public void ReleaseDataAsset(object a) { Releases++; }
        }

        [Test]
        public void SameName_OutOfOrderLoadsReleaseBothAssets()
        {
            int released = 0;
            var coordinator = new EjoyFramework.Core.AssetLoadCoordinator((n, t, u) => { }, (n, e, u) => { },
                asset => released++, "", "");
            var first = new MockAssetLoadHandle { UserData = "asset" };
            var second = new MockAssetLoadHandle { UserData = "asset" };
            coordinator.BeginLoad("asset", first, "first", (n, asset, user) => asset == user);
            coordinator.BeginLoad("asset", second, "second", (n, asset, user) => asset == user);
            second.FireSuccess("second");
            first.FireSuccess("first");
            Assert.AreEqual(2, released);
            var pending = new MockAssetLoadHandle { UserData = "asset" };
            coordinator.BeginLoad("asset", pending, null, null);
            coordinator.Clear();
            Assert.IsTrue(pending.IsDone);
        }

        [Test]
        public void Config_LoadAsset_PopulatesAndFiresSuccess()
        {
            var res = new MockResourceManager { AssetFactory = _ => "Title\thello\ttrue\t42\t3.14" };
            var cm = new ConfigManager(res);
            var helper = new StringConfigHelper();
            cm.SetConfigHelper(helper);

            string ok = null;
            cm.LoadConfigSuccess += (s, e) => ok = e.ConfigAssetName;

            cm.LoadConfig("Config/Title.txt", 0, null);

            Assert.AreEqual("Config/Title.txt", ok);
            Assert.AreEqual(1, cm.Count);
            Assert.AreEqual("hello", cm.GetString("Title"));
            Assert.AreEqual(true, cm.GetBool("Title"));
            Assert.AreEqual(42, cm.GetInt("Title"));
            Assert.AreEqual(3.14f, cm.GetFloat("Title"), 0.001f);
            Assert.AreEqual(1, helper.Releases, "ReleaseDataAsset should be called once after ReadData");
        }

        [Test]
        public void Config_LoadAsset_LoadFailure_FiresFailure()
        {
            var res = new MockResourceManager { SyncSucceed = false };
            var cm = new ConfigManager(res);
            cm.SetConfigHelper(new StringConfigHelper());

            string err = null;
            cm.LoadConfigFailure += (s, e) => err = e.ErrorMessage;

            cm.LoadConfig("Config/Missing.txt", 0, null);
            Assert.IsNotNull(err);
            StringAssert.Contains("fake load failed", err);
        }

        [Test]
        public void Config_SyncCompletion_FiresSuccessExactlyOnce()
        {
            // MockResourceManager 同步模式：LoadAssetWithHandle 在返回前即 FireSuccess，
            // Completed 在 += 时同步回调 OnLoadCompleted。验证 B5 顺序修复后仍恰好成功一次。
            var res = new MockResourceManager { AssetFactory = _ => "Title\thello\ttrue\t42\t3.14" };
            var cm = new ConfigManager(res);
            cm.SetConfigHelper(new StringConfigHelper());

            int successCount = 0;
            cm.LoadConfigSuccess += (s, e) => successCount++;

            cm.LoadConfig("Config/Title.txt", 0, null);

            Assert.AreEqual(1, successCount, "同步完成路径应恰好触发一次成功事件");
            Assert.AreEqual(1, cm.Count);
        }

        [Test]
        public void Config_TryGet_DistinguishesAbsentFromZeroOrEmpty()
        {
            var cm = new ConfigManager(new MockResourceManager());
            cm.SetConfigHelper(new StringConfigHelper());
            // 存在但值为 0 / false / 空串。
            Assert.IsTrue(cm.AddConfig("Zero", "", "false", "0", "0"));

            Assert.IsTrue(cm.TryGetBool("Zero", out bool b), "存在键应返回 true");
            Assert.IsFalse(b);
            Assert.IsTrue(cm.TryGetInt("Zero", out int i));
            Assert.AreEqual(0, i);
            Assert.IsTrue(cm.TryGetFloat("Zero", out float f));
            Assert.AreEqual(0f, f, 1e-6f);
            Assert.IsTrue(cm.TryGetString("Zero", out string str));
            Assert.AreEqual("", str);

            // 缺失键：返回 false 且 out 为默认值。
            Assert.IsFalse(cm.TryGetBool("Absent", out bool b2));
            Assert.IsFalse(b2);
            Assert.IsFalse(cm.TryGetInt("Absent", out int i2));
            Assert.AreEqual(0, i2);
            Assert.IsFalse(cm.TryGetFloat("Absent", out float f2));
            Assert.AreEqual(0f, f2, 1e-6f);
            Assert.IsFalse(cm.TryGetString("Absent", out string s2));
            Assert.IsNull(s2);
        }

        [Test]
        public void Config_Getters_NullKey_DoNotThrow()
        {
            var cm = new ConfigManager(new MockResourceManager());
            cm.SetConfigHelper(new StringConfigHelper());

            Assert.IsFalse(cm.GetBool(null));
            Assert.AreEqual(0, cm.GetInt(null));
            Assert.AreEqual(0f, cm.GetFloat(null), 1e-6f);
            Assert.IsNull(cm.GetString(null));
            Assert.IsFalse(cm.TryGetBool(null, out _));
            Assert.IsFalse(cm.TryGetInt(null, out _));
            Assert.IsFalse(cm.TryGetFloat(null, out _));
            Assert.IsFalse(cm.TryGetString(null, out _));
        }

        // ===== Localization =====

        private sealed class StringLocHelper : ILocalizationHelper
        {
            public bool ReadData(ILocalizationManager m, string a, object asset, object ud) => ParseData(m, (string)asset, ud);
            public bool ParseData(ILocalizationManager m, string text, object ud)
            {
                if (text == null) return false;
                foreach (var line in text.Split('\n'))
                {
                    var s = line.Trim(); if (s.Length == 0) continue;
                    var tab = s.IndexOf('\t'); if (tab <= 0) continue;
                    m.AddRawString(s.Substring(0, tab), s.Substring(tab + 1));
                }
                return true;
            }
            public void ReleaseDataAsset(object a) { }
        }

        [Test]
        public void Localization_LoadDictionary_PopulatesAndFiresSuccess()
        {
            var res = new MockResourceManager { AssetFactory = _ => "greet\thello\nbye\tgoodbye" };
            var lm = new LocalizationManager(res);
            lm.SetLocalizationHelper(new StringLocHelper());

            string ok = null;
            lm.LoadDictionarySuccess += (s, e) => ok = e.DictionaryAssetName;

            lm.LoadDictionary("Loc/zh.txt", 0, null);

            Assert.AreEqual("Loc/zh.txt", ok);
            Assert.AreEqual(2, lm.EntryCount);
            Assert.AreEqual("hello", lm.GetRawString("greet"));
            Assert.AreEqual("goodbye", lm.GetRawString("bye"));
        }

        [Test]
        public void Localization_LoadDictionary_HelperReadDataReturnsFalse_FiresFailure()
        {
            // AssetFactory 返回 null → helper.ReadData 拿到 null → 返回 false → Manager 触发失败事件
            var res = new MockResourceManager { AssetFactory = _ => null };
            var lm = new LocalizationManager(res);
            lm.SetLocalizationHelper(new StringLocHelper());

            string err = null;
            lm.LoadDictionaryFailure += (s, e) => err = e.ErrorMessage;
            lm.LoadDictionary("Loc/bad.txt", 0, null);
            Assert.IsNotNull(err);
        }

#if UNITY_EDITOR
        // ===== ConfigBlobComponent =====

        private static byte[] BuildSampleItemsBlob(out ulong schemaHash)
        {
            schemaHash = 0x123456789ABCDEF0UL;
            var writer = new ConfigBlobWriter(schemaHash);
            writer.BeginTable("Items", 8);
            int r0 = writer.AddRow(1);
            writer.SetInt32(r0, 0, 1);
            writer.SetString(r0, 4, "one");
            int r1 = writer.AddRow(2);
            writer.SetInt32(r1, 0, 2);
            writer.SetString(r1, 4, "two");
            writer.EndTable();
            return writer.Build();
        }

        [Test]
        public void ConfigBlobStreamingAssets_RequiresRelativeAssetName()
        {
            var error = Assert.Throws<EjoyFramework.Core.FrameworkException>(() =>
                ConfigBlobStreamingAssets.Open("Tables/", 1));
            StringAssert.Contains("ConfigBlobStreamingAssets.Open", error.Message);
        }

        [TestCase(true)]
        [TestCase(false)]
        public async System.Threading.Tasks.Task PendingBlobLoad_CannotPublishAfterTeardown(bool destroy)
        {
            var go = new GameObject("PendingBlob");
            var asset = new TextAsset("unused after cancellation");
            var res = new MockResourceManager { Async = true, AssetFactory = _ => asset };
            try
            {
                EjoyFramework.Core.Framework.RegisterModule<EjoyFramework.Core.Resource.IResourceManager>(res);
                var component = go.AddComponent<ConfigBlobComponent>();
                var pending = component.LoadFromResourceAsync("Items.bytes", 1);
                Assert.IsFalse(pending.IsCompleted);
                if (destroy) Object.DestroyImmediate(go);
                else component.Unload();
                res.FlushAllPending();
                try { await pending; }
                catch (System.OperationCanceledException) { }
                Assert.IsTrue(pending.IsCanceled);
                Assert.AreEqual(1, res.UnloadCalls);
                Assert.IsNull(component.Current);
            }
            finally
            {
                if (go != null) Object.DestroyImmediate(go);
                Object.DestroyImmediate(asset);
                EjoyFramework.Core.Framework.Shutdown();
            }
        }

        [Test]
        public void ConfigBlobComponent_OpenFromBytes_SwapsAndReleasesPreviousBlob()
        {
            var go = new GameObject("ConfigBlobHost");
            try
            {
                var comp = go.AddComponent<ConfigBlobComponent>();
                byte[] bytesA = BuildSampleItemsBlob(out ulong hashA);
                ConfigBlob reloaded = null;
                comp.BlobReloaded += b => reloaded = b;

                ConfigBlob first = comp.OpenFromBytes(bytesA, hashA);
                Assert.IsTrue(comp.IsLoaded);
                Assert.AreSame(first, reloaded);
                Assert.AreEqual(1, comp.TableCount);
                Assert.IsTrue(comp.TryGetTable("Items", out ConfigTableView view));
                Assert.AreEqual(2, view.RowCount);
                Assert.AreEqual("two", first.ReadString(view.FindRowOffset(2) + 4).ToString());

                byte[] bytesB = BuildSampleItemsBlob(out ulong hashB);
                ConfigBlob second = comp.OpenFromBytes(bytesB, hashB);
                Assert.AreSame(second, comp.Current);
                Assert.AreEqual(0, first.ReferenceCount, "Swapping ConfigBlob must release previous native source.");

                comp.Unload();
                Assert.IsFalse(comp.IsLoaded);
                Assert.AreEqual(0, second.ReferenceCount);
            }
            finally
            {
                Object.DestroyImmediate(go);
                EjoyFramework.Core.Framework.Shutdown();
            }
        }
#endif
    }
}
