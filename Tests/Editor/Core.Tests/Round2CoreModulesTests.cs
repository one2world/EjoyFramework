//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Collections.Generic;
using EjoyFramework.Core;
using EjoyFramework.Core.Quality;
using EjoyFramework.Core.UI.Mvvm;
using EjoyFramework.Core.Unity;
using NUnit.Framework;
using TMPro;
using UnityEngine;

namespace EjoyFramework.Tests
{
    public sealed class Round2CoreModulesTests
    {
        private readonly List<Object> m_Cleanup = new List<Object>();

        private sealed class OptionsViewModel : BindableObject
        {
            private string m_PlayerName = "Alpha";
            private int m_ResolutionIndex = 2;
            private ObservableList<string> m_Resolutions = new ObservableList<string>
            {
                "1280x720",
                "1920x1080",
                "2560x1440",
            };

            public string PlayerName
            {
                get => m_PlayerName;
                set => SetField(ref m_PlayerName, value);
            }

            public int ResolutionIndex
            {
                get => m_ResolutionIndex;
                set => SetField(ref m_ResolutionIndex, value);
            }

            public ObservableList<string> Resolutions
            {
                get => m_Resolutions;
                set => SetField(ref m_Resolutions, value);
            }
        }

        [SetUp]
        public void SetUp()
        {
            Framework.MarkMainThread();
            PropertyAccessor.Register(
                typeof(OptionsViewModel),
                nameof(OptionsViewModel.PlayerName),
                static o => ((OptionsViewModel)o).PlayerName,
                static (o, v) => ((OptionsViewModel)o).PlayerName = (string)v);
            PropertyAccessor.Register(
                typeof(OptionsViewModel),
                nameof(OptionsViewModel.ResolutionIndex),
                static o => ((OptionsViewModel)o).ResolutionIndex,
                static (o, v) => ((OptionsViewModel)o).ResolutionIndex = (int)v);
            PropertyAccessor.Register(
                typeof(OptionsViewModel),
                nameof(OptionsViewModel.Resolutions),
                static o => ((OptionsViewModel)o).Resolutions,
                static (o, v) => ((OptionsViewModel)o).Resolutions = (ObservableList<string>)v);
        }

        [TearDown]
        public void TearDown()
        {
            for (int i = m_Cleanup.Count - 1; i >= 0; i--)
            {
                if (m_Cleanup[i] != null)
                {
                    Object.DestroyImmediate(m_Cleanup[i]);
                }
            }
            m_Cleanup.Clear();
        }

        private GameObject TrackGo(string name)
        {
            var go = new GameObject(name);
            m_Cleanup.Add(go);
            return go;
        }

        [Test]
        public void TMPInputFieldBinder_SupportsLiveAndEndEditTwoWaySync_WithoutReentryLoop()
        {
            var go = TrackGo("TMPInputHost");
            go.AddComponent<RectTransform>();
            var input = go.AddComponent<TMP_InputField>();
            var binder = go.AddComponent<TMPInputFieldBinder>();
            binder.PropertyPath = nameof(OptionsViewModel.PlayerName);

            var vm = new OptionsViewModel();
            int changedCount = 0;
            vm.PropertyChanged += (_, prop) => { if (prop == nameof(OptionsViewModel.PlayerName)) changedCount++; };

            binder.Bind(vm);
            Assert.AreEqual(BindingMode.TwoWay, binder.Mode);
            Assert.AreEqual("Alpha", input.text);

            // VM -> View
            vm.PlayerName = "Bravo";
            Assert.AreEqual("Bravo", input.text);
            Assert.AreEqual(1, changedCount);

            // View -> VM (live onValueChanged)
            input.onValueChanged.Invoke("Charlie");
            Assert.AreEqual("Charlie", vm.PlayerName);
            Assert.AreEqual(2, changedCount);

            // Switch to UpdateOnEndEdit mode
            binder.UpdateOnEndEdit = true;
            input.onValueChanged.Invoke("DraftNotCommitted");
            Assert.AreEqual("Charlie", vm.PlayerName);
            input.onEndEdit.Invoke("DeltaCommitted");
            Assert.AreEqual("DeltaCommitted", vm.PlayerName);
            Assert.AreEqual(3, changedCount);
        }

        [Test]
        public void TMPDropdownBinder_PopulatesObservableOptionsBeforeApplyingInitialIndex_AndSyncsTwoWay()
        {
            var go = TrackGo("TMPDropdownHost");
            go.AddComponent<RectTransform>();
            var dropdown = go.AddComponent<TMP_Dropdown>();
            dropdown.options.Clear();

            var binder = go.AddComponent<TMPDropdownBinder>();
            binder.PropertyPath = nameof(OptionsViewModel.ResolutionIndex);
            binder.OptionsPropertyPath = nameof(OptionsViewModel.Resolutions);

            var vm = new OptionsViewModel(); // initial ResolutionIndex = 2 ("2560x1440")
            binder.Bind(vm);

            Assert.AreEqual(3, dropdown.options.Count);
            Assert.AreEqual("2560x1440", dropdown.options[2].text);
            Assert.AreEqual(2, dropdown.value, "Options must populate before applying initial index 2.");

            // Dynamic ObservableList mutation updates options and preserves valid index
            vm.Resolutions.Add("3840x2160");
            Assert.AreEqual(4, dropdown.options.Count);
            Assert.AreEqual("3840x2160", dropdown.options[3].text);

            // View -> VM
            dropdown.onValueChanged.Invoke(3);
            Assert.AreEqual(3, vm.ResolutionIndex);

            // VM -> View
            vm.ResolutionIndex = 1;
            Assert.AreEqual(1, dropdown.value);

            // Options shrink below the selected index: the clamped selection must be written back to the VM.
            vm.ResolutionIndex = 3;
            Assert.AreEqual(3, dropdown.value);
            vm.Resolutions.RemoveAt(3);
            vm.Resolutions.RemoveAt(2);
            Assert.AreEqual(2, dropdown.options.Count);
            Assert.AreEqual(1, dropdown.value);
            Assert.AreEqual(1, vm.ResolutionIndex, "TwoWay binder must not leave the VM with an out-of-range index.");
        }

        [Test]
        public void PooledVfxDirector_PrewarmsTracksFollowWithoutReparentDestroyAndAutoRecycles()
        {
            var host = TrackGo("VfxDirectorHost");
            var director = host.AddComponent<PooledVfxDirector>();

            var prefab = TrackGo("MuzzleFlashPrefab");
            var ps = prefab.AddComponent<ParticleSystem>();
            var main = ps.main;
            main.playOnAwake = false;
            main.duration = 0.25f;
            main.startLifetime = 0.15f;
            prefab.SetActive(false);

            director.Prewarm(prefab, 2);
            Assert.AreEqual(2, director.GetIdleCount(prefab));
            Assert.AreEqual(0, director.ActiveCount);

            var muzzleAnchor = new GameObject("WeaponMuzzle");
            muzzleAnchor.transform.position = new Vector3(1f, 2f, 3f);

            var vfxInstance = director.Spawn(prefab, muzzleAnchor.transform.position, Quaternion.identity, durationOverride: 0.5f, follow: muzzleAnchor.transform);
            Assert.NotNull(vfxInstance);
            Assert.IsTrue(vfxInstance.activeSelf);
            Assert.AreEqual(1, director.GetIdleCount(prefab));
            Assert.AreEqual(1, director.ActiveCount);

            // Move follow target and verify VFX tracks without being parented under muzzleAnchor
            muzzleAnchor.transform.position = new Vector3(10f, 20f, 30f);
            director.Tick(0.2f);
            Assert.AreEqual(new Vector3(10f, 20f, 30f), vfxInstance.transform.position);

            // Destroying the follow target must NOT destroy the pooled VFX GameObject!
            Object.DestroyImmediate(muzzleAnchor);
            Assert.IsTrue(vfxInstance != null);

            // Expire remaining lifetime -> returned to idle pool
            director.Tick(0.35f);
            Assert.AreEqual(0, director.ActiveCount);
            Assert.AreEqual(2, director.GetIdleCount(prefab));
            Assert.IsFalse(vfxInstance.activeSelf);

            // Next Spawn reuses the exact recycled instance
            var reused = director.Spawn(prefab, Vector3.zero, Quaternion.identity, durationOverride: 0.2f);
            Assert.AreSame(vfxInstance, reused);
        }

        [Test]
        public void SurfaceDecalPool_AppliesNormalOffsetEvictsOldestInRingBufferAndExpiresByLifetime()
        {
            var host = TrackGo("DecalPoolHost");
            var pool = host.AddComponent<SurfaceDecalPool>();
            pool.Configure(maxDecals: 3, prewarmAll: true);

            var shader = Shader.Find("Sprites/Default") ?? Shader.Find("Unlit/Color");
            Material mat = shader != null ? new Material(shader) : null;
            if (mat != null) m_Cleanup.Add(mat);

            var d0 = pool.SpawnDecal(mat, new Vector3(0f, 0f, 5f), Vector3.back, size: 0.2f, normalOffset: 0.01f, lifetime: 10f);
            Assert.AreEqual(new Vector3(0f, 0f, 4.99f), d0.transform.position);
            Assert.AreEqual(1, pool.ActiveCount);

            // Horizontal floor normal (collinear with Vector3.up) must orient cleanly without NaN
            var d1 = pool.SpawnDecal(mat, new Vector3(1f, 0f, 1f), Vector3.up, size: 0.3f, normalOffset: 0.005f, lifetime: 2f);
            Assert.AreEqual(0.005f, d1.transform.position.y, 1e-5f);
            var d2 = pool.SpawnDecal(mat, new Vector3(2f, 0f, 1f), Vector3.right, size: 0.25f, normalOffset: 0.005f, lifetime: 10f);
            Assert.NotNull(d2);
            Assert.AreEqual(3, pool.ActiveCount);

            // 4th spawn evicts oldest slot (d0) in-place; ActiveCount stays strictly capped at 3
            var d3 = pool.SpawnDecal(mat, new Vector3(9f, 9f, 9f), Vector3.up, size: 0.4f, normalOffset: 0.01f, lifetime: 10f);
            Assert.AreSame(d0, d3);
            Assert.AreEqual(3, pool.ActiveCount);
            Assert.AreEqual(4UL, pool.TotalSpawnedCount);

            // Advance 2.5s -> d1 (lifetime 2s) expires and hides; d2 and d3 remain active
            pool.Tick(2.5f);
            Assert.AreEqual(2, pool.ActiveCount);
            Assert.IsFalse(d1.activeSelf);
            Assert.IsTrue(d2.activeSelf);
            Assert.IsTrue(d3.activeSelf);
        }

        [Test]
        public void UnityQualityApplier_AppliesDesktopVSyncAntiAliasingAndAnisotropicSettings()
        {
            int prevVSync = QualitySettings.vSyncCount;
            int prevAA = QualitySettings.antiAliasing;
            AnisotropicFiltering prevAniso = QualitySettings.anisotropicFiltering;

            var qm = new QualityManager();
            try
            {
                qm.AutoAdjust = false;
                qm.DefineKnob(QualityKnobs.VSyncCount, "VSyncCount", new[] { 0f, 0f, 0f, 1f, 2f });
                var applier = new UnityQualityApplier
                {
                    ApplyRenderScale = false,
                    ApplyTargetFrameRate = false,
                    ApplyVSyncCount = true,
                    ApplyAntiAliasing = true,
                    ApplyAnisotropicMode = true,
                };
                Assert.IsFalse(new UnityQualityApplier().ApplyVSyncCount, "Display knobs must be opt-in by default.");
                Assert.IsFalse(new UnityQualityApplier().ApplyAntiAliasing);
                Assert.IsFalse(new UnityQualityApplier().ApplyAnisotropicMode);
                qm.AddApplier(applier);

                var profile = new DeviceProfile
                {
                    IsMobile = false,
                    CpuCores = 16,
                    CpuFrequencyMHz = 4200,
                    SystemMemoryMB = 32768,
                    GraphicsMemoryMB = 12288,
                    GraphicsShaderLevel = 50,
                };
                qm.ClassifyDevice(in profile, new DeviceTierClassifier());

                qm.SetUserLevel(0);
                Assert.AreEqual(0, QualitySettings.vSyncCount);
                Assert.AreEqual(0, QualitySettings.antiAliasing);
                Assert.AreEqual(AnisotropicFiltering.Disable, QualitySettings.anisotropicFiltering);

                qm.SetUserLevel(4);
                Assert.AreEqual(2, QualitySettings.vSyncCount);
                Assert.AreEqual(8, QualitySettings.antiAliasing);
                Assert.AreEqual(AnisotropicFiltering.ForceEnable, QualitySettings.anisotropicFiltering);
            }
            finally
            {
                qm.Shutdown();
                QualitySettings.vSyncCount = prevVSync;
                QualitySettings.antiAliasing = prevAA;
                QualitySettings.anisotropicFiltering = prevAniso;
            }
        }
    }
}
