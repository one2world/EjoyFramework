//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core;
using EjoyFramework.Core.Localization;
using EjoyFramework.Core.Sound;
using EjoyFramework.Core.UI.Mvvm;
using EjoyFramework.Core.Unity;
using EjoyFramework.Core.Unity.Editor;
using EjoyFramework.Core.Unity.Editor.UI.Mvvm;
using EjoyFramework.Tests.TestSupport;
using NUnit.Framework;
using UnityEngine;
using UnityEngine.UI;

namespace EjoyFramework.Tests
{
    public sealed class TurnkeySolutionWorkflowTests
    {
        private readonly List<UnityEngine.Object> m_CreatedObjects = new List<UnityEngine.Object>();

        [SetUp]
        public void SetUp() => EjoyFramework.Core.Generated.FrameworkModuleRegistrations.RegisterAll();

        [TearDown]
        public void TearDown()
        {
            for (int i = m_CreatedObjects.Count - 1; i >= 0; i--)
            {
                if (m_CreatedObjects[i] != null)
                {
                    UnityEngine.Object.DestroyImmediate(m_CreatedObjects[i]);
                }
            }
            m_CreatedObjects.Clear();
            Framework.Shutdown();
        }

        private T Track<T>(T obj) where T : UnityEngine.Object
        {
            if (obj != null) m_CreatedObjects.Add(obj);
            return obj;
        }

        [Test]
        public void UIFormIdGenerator_EmitsUniqueValidNamesAndSingleLineComments()
        {
            var forms = new[]
            {
                new UIComponent.UIFormDefConfig { Id = 1, AssetPath = "class.prefab", GroupName = "A&B\n<C>" },
                new UIComponent.UIFormDefConfig { Id = 2, AssetPath = "UIFormId.prefab" },
                new UIComponent.UIFormDefConfig { Id = 3, AssetPath = "Menu_5.prefab" },
                new UIComponent.UIFormDefConfig { Id = 4, AssetPath = "Menu.prefab" },
                new UIComponent.UIFormDefConfig { Id = 5, AssetPath = "Other/Menu.prefab" },
            };
            string source = UIFormIdGenerator.BuildSource(forms, out int count);
            Assert.AreEqual(5, count);
            StringAssert.Contains("A&amp;B &lt;C&gt;", source);
            StringAssert.Contains("int _class = 1;", source);
            StringAssert.Contains("int UIFormId_2 = 2;", source);
            StringAssert.Contains("int Menu_5 = 3;", source);
            StringAssert.Contains("int Menu_5_ = 5;", source);
        }

        [Test]
        public void UIFormCodeGenerator_EmitsPartialViewModelAndViewRefsWithoutDestroyingHandwrittenContract()
        {
            var vmSpecs = new List<UIFormCodeGenerator.ResolvedMemberSpec>
            {
                new UIFormCodeGenerator.ResolvedMemberSpec
                {
                    MemberName = "Title",
                    CSharpTypeName = "string",
                    IsCommand = false,
                    IsObservableList = false,
                },
                new UIFormCodeGenerator.ResolvedMemberSpec
                {
                    MemberName = "ConfirmCommand",
                    CSharpTypeName = "EjoyFramework.Core.UI.Mvvm.ICommand",
                    IsCommand = true,
                    IsObservableList = false,
                },
                new UIFormCodeGenerator.ResolvedMemberSpec
                {
                    MemberName = "RewardItems",
                    CSharpTypeName = "ObservableList<BindableObject>",
                    IsCommand = false,
                    IsObservableList = true,
                },
            };

            string vmCode = UIFormCodeGenerator.BuildViewModelBindingsCode(
                "GameMain.UI", "RewardPopupViewModel", vmSpecs).ToString();

            StringAssert.Contains("public partial class RewardPopupViewModel : BindableObject", vmCode);
            StringAssert.Contains("if (SetField(ref m_Title, value))", vmCode);
            StringAssert.Contains("partial void OnTitleChanged(string value);", vmCode);
            StringAssert.Contains("new RelayCommand(ExecuteConfirm)", vmCode);
            StringAssert.Contains("partial void OnConfirmExecuted();", vmCode);
            StringAssert.Contains("public ObservableList<BindableObject> RewardItems", vmCode);

            var refSpecs = new List<UIFormCodeGenerator.ResolvedRefSpec>
            {
                new UIFormCodeGenerator.ResolvedRefSpec
                {
                    FieldName = "m_OpenAnimator",
                    PropertyName = "OpenAnimator",
                    ComponentTypeName = "UnityEngine.Animator",
                    RelativeTransformPath = "Root/Content",
                },
            };

            string viewCode = UIFormCodeGenerator.BuildViewRefsCode(
                "GameMain.UI", "RewardPopupForm", "RewardPopupViewModel", refSpecs).ToString();

            StringAssert.Contains("public partial class RewardPopupForm : MvvmView<RewardPopupViewModel>", viewCode);
            StringAssert.Contains("[SerializeField] private global::UnityEngine.Animator m_OpenAnimator = null;", viewCode);
            StringAssert.Contains("protected void ResolveGeneratedRefs()", viewCode);
            StringAssert.Contains("partial void InitializeViewModel(RewardPopupViewModel viewModel, object userData);", viewCode);
        }

        [Test]
        public void UIFormCatalog_Upsert_PreservesStableIdAndUpdatesMetadata()
        {
            var catalog = Track(ScriptableObject.CreateInstance<UIFormCatalog>());

            var first = catalog.Upsert("Assets/GameMain/UI/Forms/LoginForm.prefab", "Window", priority: 10, modal: false);
            Assert.AreEqual(1001, first.Id);
            Assert.AreEqual("Window", first.GroupName);

            var second = catalog.Upsert("Assets/GameMain/UI/Forms/HudForm.prefab", "HUD", priority: 0, modal: false);
            Assert.AreEqual(1002, second.Id);

            var updatedFirst = catalog.Upsert("Assets/GameMain/UI/Forms/LoginForm.prefab", "Modal", priority: 50, modal: true);
            Assert.AreEqual(1001, updatedFirst.Id, "Re-upserting an existing prefab path must preserve its allocated FormId.");
            Assert.AreEqual("Modal", updatedFirst.GroupName);
            Assert.IsTrue(updatedFirst.Modal);
            Assert.AreEqual(50, updatedFirst.Priority);
            Assert.AreEqual(2, catalog.Forms.Count);
        }

        [Test]
        public void AssetRef_LeaseAndInstantiateAsync_ReleasesReferenceDeterministically()
        {
            var prefabTemplate = Track(new GameObject("HeroTemplate"));
            var mockRes = new MockResourceManager
            {
                AssetFactory = _ => prefabTemplate
            };

            var assetRef = new AssetRef<GameObject>("Assets/Game/Prefabs/Hero.prefab", "0123456789abcdef0123456789abcdef");
            Assert.IsTrue(assetRef.IsValid);
            Assert.AreEqual(typeof(GameObject), assetRef.ValueType);

            // 1) Scoped lease mode: Dispose unloads once
            using (AssetLease<GameObject> lease = mockRes.LoadAssetLeaseAsync(assetRef).GetAwaiter().GetResult())
            {
                Assert.AreSame(prefabTemplate, lease.Asset);
                Assert.IsTrue(lease.OwnsReference);
                Assert.AreEqual(0, mockRes.UnloadCalls);
            }
            Assert.AreEqual(1, mockRes.UnloadCalls);

            // 2) InstantiateAsync mode: binds AutoReleaseAsset; destroying clone unloads asset once
            GameObject instance = Track(mockRes.InstantiateAsync(assetRef).GetAwaiter().GetResult());
            Assert.IsNotNull(instance);
            var releaser = instance.GetComponent<AutoReleaseAsset>();
            Assert.IsNotNull(releaser);
            Assert.IsTrue(releaser.HasBoundReference);
            Assert.AreEqual(1, mockRes.UnloadCalls, "Asset must stay pinned while instantiated clone is alive.");

            UnityEngine.Object.DestroyImmediate(instance);
            Assert.AreEqual(2, mockRes.UnloadCalls, "Destroying instantiated clone must unload underlying prefab reference.");
        }

        [Test]
        public void AssetRef_LoadAssetLeaseAsync_Cancellation_CancelsHandleWithoutLeaking()
        {
            var mockRes = new MockResourceManager { Async = true };
            var cts = new CancellationTokenSource();
            var spriteRef = AssetRef<Sprite>.FromPath("Assets/Game/UI/Icon.png");

            GameOperation<AssetLease<Sprite>> task = mockRes.LoadAssetLeaseAsync(spriteRef, cancellationToken: cts.Token);
            Assert.IsFalse(task.IsCompleted);

            cts.Cancel();
            Assert.IsTrue(task.IsCanceled);

            mockRes.FlushAllPending();
            Assert.AreEqual(1, mockRes.UnloadCalls, "Late-arriving cancelled load must be unloaded.");
        }

        private sealed class FakeSoundHelper : ISoundHelper, ISoundPlaybackInspector
        {
            public readonly HashSet<int> ActiveSerials = new HashSet<int>();
            public int PlayCalls;
            public object LastClip;
            public float LastVolume;
            public float LastPitch;

            public void RegisterSoundGroup(string groupName) { }
            public void UnregisterSoundGroup(string groupName) { }

            public bool PlaySound(int serialId, string groupName, object clip, PlaySoundParams p)
            {
                PlayCalls++;
                LastClip = clip;
                LastVolume = p != null ? p.Volume : 1f;
                LastPitch = p != null ? p.Pitch : 1f;
                ActiveSerials.Add(serialId);
                return true;
            }

            public bool StopSound(int serialId, float fadeOutSeconds) => ActiveSerials.Remove(serialId);
            public void StopAllLoadedSounds(float fadeOutSeconds) => ActiveSerials.Clear();
            public void PauseSound(int serialId, float fadeOutSeconds) { }
            public void ResumeSound(int serialId, float fadeInSeconds) { }
            public void OnGroupVolumeChanged(string groupName, float volume) { }
            public void OnGroupMuteChanged(string groupName, bool mute) { }
            public void Shutdown() => ActiveSerials.Clear();
            public bool IsSoundActive(int serialId) => ActiveSerials.Contains(serialId);
        }

        [Test]
        public void SoundEventAsset_EnforcesNoImmediateRepeatCooldownAndMaxConcurrent()
        {
            var clipA = Track(AudioClip.Create("FootstepA", 128, 1, 8000, false));
            var clipB = Track(AudioClip.Create("FootstepB", 128, 1, 8000, false));
            var clipC = Track(AudioClip.Create("FootstepC", 128, 1, 8000, false));

            var evt = Track(ScriptableObject.CreateInstance<SoundEventAsset>());
            evt.SoundGroupName = "Footsteps";
            evt.AutoCreateGroupIfMissing = true;
            evt.Clips = new[] { clipA, clipB, clipC };
            evt.VolumeRange = new Vector2(0.75f, 0.75f);
            evt.PitchRange = new Vector2(1.1f, 1.1f);
            evt.CooldownSeconds = 0.25f;
            evt.MaxConcurrent = 2;

            // 1) Multi-clip randomization never repeats back-to-back
            AudioClip prev = evt.SelectNextClip();
            for (int i = 0; i < 16; i++)
            {
                AudioClip next = evt.SelectNextClip();
                Assert.IsNotNull(next);
                Assert.AreNotSame(prev, next, "Consecutive clip picks must avoid immediate repetition.");
                prev = next;
            }

            // 2) Cooldown + MaxConcurrent + AutoCreateGroup
            evt.ResetRuntimeState();
            ISoundManager soundMgr = Framework.GetModule<ISoundManager>();
            var helper = new FakeSoundHelper();
            soundMgr.SetSoundHelper(helper);

            int s1 = evt.Play(soundMgr, helper, Vector3.zero, currentTimeOverride: 1.00f);
            Assert.Greater(s1, 0);
            Assert.IsTrue(soundMgr.HasSoundGroup("Footsteps"));
            Assert.AreEqual(0.75f, helper.LastVolume, 1e-4f);
            Assert.AreEqual(1.1f, helper.LastPitch, 1e-4f);

            int throttledByCooldown = evt.Play(soundMgr, helper, Vector3.zero, currentTimeOverride: 1.10f);
            Assert.AreEqual(0, throttledByCooldown, "Trigger within CooldownSeconds must be suppressed.");

            int s2 = evt.Play(soundMgr, helper, Vector3.zero, currentTimeOverride: 1.30f);
            Assert.Greater(s2, 0);

            int throttledByConcurrency = evt.Play(soundMgr, helper, Vector3.zero, currentTimeOverride: 1.70f);
            Assert.AreEqual(0, throttledByConcurrency, "3rd voice while 2 voices are active must be capped by MaxConcurrent.");

            helper.ActiveSerials.Remove(s1);
            int s3 = evt.Play(soundMgr, helper, Vector3.zero, currentTimeOverride: 2.00f);
            Assert.Greater(s3, 0, "Playback must resume once an active voice finishes.");
        }

        [Test]
        public void UILocalizedText_RefreshesOnEnableFormatArgsAndLanguageSwitch()
        {
            ILocalizationManager loc = Framework.GetModule<ILocalizationManager>();
            loc.AddRawString("ui.welcome", "欢迎，{0}！");

            var go = Track(new GameObject("WelcomeLabel"));
            Text legacyText = go.AddComponent<Text>();
            legacyText.text = "Placeholder";

            UILocalizedText localized = go.AddComponent<UILocalizedText>();
            localized.Key = "ui.welcome";
            localized.SetFormatArgs("指挥官");

            Assert.AreEqual("欢迎，指挥官！", legacyText.text);

            // Simulate runtime language dictionary hot-swap
            loc.RemoveAllRawStrings();
            loc.AddRawString("ui.welcome", "Welcome, {0}!");
            UILocalizedText.NotifyLanguageChanged();

            Assert.AreEqual("Welcome, 指挥官!", legacyText.text);
        }
    }
}
