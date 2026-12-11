//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System.Collections.Generic;
using EjoyFramework.Core;
using EjoyFramework.Core.Debugger;
using EjoyFramework.Core.Input;
using EjoyFramework.Core.Quality;
using NUnit.Framework;

namespace EjoyFramework.Tests
{
    public sealed class InputRebindAndPersistenceTests
    {
        private InputManager m_Input;
        private RebindMockHelper m_Helper;

        [SetUp]
        public void SetUp()
        {
            Framework.MarkMainThread();
            m_Input = new InputManager();
            m_Helper = new RebindMockHelper();
            m_Input.SetHelper(m_Helper);
        }

        [TearDown]
        public void TearDown()
        {
            m_Input.Shutdown();
        }

        [Test]
        public void CompositeAxis_SynthesizesBidirectionalValues_AndSupportsIndependentRebind()
        {
            m_Input.SetBinding("MoveX", InputBinding.CompositeAxis("A", "D", "LeftArrow", "RightArrow"));
            m_Input.SetBinding("LookX", InputBinding.Axis("Mouse X"));

            Assert.AreEqual(0f, m_Input.GetAxis("MoveX"), 1e-4f);

            m_Helper.PressedKeys.Add("A");
            Assert.AreEqual(-1f, m_Input.GetAxis("MoveX"), 1e-4f);

            // Pressing both negative and positive simultaneously cancels out to 0.
            m_Helper.PressedKeys.Add("RightArrow");
            Assert.AreEqual(0f, m_Input.GetAxis("MoveX"), 1e-4f);

            m_Helper.PressedKeys.Remove("A");
            Assert.AreEqual(1f, m_Input.GetAxis("MoveX"), 1e-4f);

            // Rebinding only negative primary to Q preserves positive primary/secondary and backward-compatible Axis.
            var moveBinding = m_Input.GetBinding("MoveX");
            moveBinding.NegativePrimary = "Q";
            m_Helper.PressedKeys.Clear();
            m_Helper.PressedKeys.Add("Q");
            m_Helper.Axes["Mouse X"] = 2.5f;

            Assert.AreEqual(-1f, m_Input.GetAxis("MoveX"), 1e-4f);
            Assert.AreEqual(2.5f, m_Input.GetAxis("LookX"), 1e-4f);

            // Non-Game context suppresses CompositeAxis gameplay queries.
            m_Input.PushContext(InputContext.Menu);
            Assert.AreEqual(0f, m_Input.GetAxis("MoveX"), 1e-4f);
            m_Input.PopContext();
        }

        [Test]
        public void TryCaptureTriggeredKey_WorksInMenuAndUIContext()
        {
            m_Input.PushContext(InputContext.Menu);
            Assert.IsFalse(m_Input.TryCaptureTriggeredKey(out var none));
            Assert.IsNull(none);

            m_Helper.TriggeredKeyThisFrame = "Mouse3";
            Assert.IsTrue(m_Input.TryCaptureTriggeredKey(out var captured));
            Assert.AreEqual("Mouse3", captured);
        }

        [Test]
        public void ConflictDetection_DefaultReset_AndGetAllBindings_WorkAcrossButtonAndCompositeAxis()
        {
            m_Input.SetBinding("MoveZ", InputBinding.CompositeAxis("S", "W", "DownArrow", "UpArrow"));
            m_Input.SetBinding("Jump", InputBinding.Key("Space", "Mouse2"));
            m_Input.SetBinding("Reload", InputBinding.Key("R"));
            m_Input.SetBinding("LookX", InputBinding.Axis("Mouse X"));

            Assert.AreEqual(4, m_Input.GetAllBindings().Count);

            // Case-insensitive conflict check against CompositeAxis slot
            Assert.IsTrue(m_Input.TryFindConflict("w", "Reload", out var conflict1));
            Assert.AreEqual("MoveZ", conflict1);

            // Ignoring the owning action itself reports no conflict
            Assert.IsFalse(m_Input.TryFindConflict("Space", "Jump", out var noConflict));
            Assert.IsNull(noConflict);

            // Secondary slot conflict
            Assert.IsTrue(m_Input.TryFindConflict("mouse2", "Reload", out var conflict2));
            Assert.AreEqual("Jump", conflict2);

            // Override Jump & MoveZ, then restore defaults
            m_Input.SetBinding("Jump", InputBinding.Key("LeftAlt"));
            m_Input.SetBinding("MoveZ", InputBinding.CompositeAxis("K", "I"));
            Assert.AreEqual("LeftAlt", m_Input.GetBinding("Jump").Primary);

            Assert.IsTrue(m_Input.ResetBinding("Jump"));
            Assert.AreEqual("Space", m_Input.GetBinding("Jump").Primary);
            Assert.AreEqual("Mouse2", m_Input.GetBinding("Jump").Secondary);

            m_Input.ResetToDefaults();
            Assert.AreEqual("S", m_Input.GetBinding("MoveZ").NegativePrimary);
            Assert.AreEqual("W", m_Input.GetBinding("MoveZ").PositivePrimary);
        }

        [Test]
        public void ExportAndImportBindingsText_RoundTripsThroughConfigVarCfgFormat()
        {
            m_Input.SetBinding("Jump", InputBinding.Key("Space", "Mouse4"));
            m_Input.SetBinding("PrimaryFire", InputBinding.Key("Mouse0"));
            m_Input.SetBinding("MoveX", InputBinding.CompositeAxis("A", "D", "LeftArrow", "RightArrow"));
            m_Input.SetBinding("LookX", InputBinding.Axis("Mouse X"));
            m_Input.SetBinding("Special:Action|1", InputBinding.Key("Alpha1", "Keypad1"));

            string exported = m_Input.ExportBindingsText();
            Assert.IsFalse(string.IsNullOrEmpty(exported));
            Assert.IsFalse(exported.Contains("\n"), "Exported text must be single-line safe for user.cfg.");

            // Verify compatibility with ConfigVarRegistry .cfg persistence
            var registry = new ConfigVarRegistry();
            var cv = registry.RegisterString("input.bindings", "", "Serialized keybindings", ConfigVarFlags.Save);
            cv.Value = exported;
            string cfgText = registry.SerializeSaveVars();
            Assert.IsTrue(cfgText.Contains("input.bindings \""));

            // Import into a fresh InputManager
            var restored = new InputManager();
            restored.SetHelper(m_Helper);
            restored.ImportBindingsText(exported);

            Assert.AreEqual(5, restored.GetAllBindings().Count);
            Assert.AreEqual(BindingKind.Button, restored.GetBinding("Jump").Kind);
            Assert.AreEqual("Space", restored.GetBinding("Jump").Primary);
            Assert.AreEqual("Mouse4", restored.GetBinding("Jump").Secondary);

            Assert.AreEqual(BindingKind.Button, restored.GetBinding("PrimaryFire").Kind);
            Assert.AreEqual("Mouse0", restored.GetBinding("PrimaryFire").Primary);
            Assert.IsNull(restored.GetBinding("PrimaryFire").Secondary);

            var moveX = restored.GetBinding("MoveX");
            Assert.AreEqual(BindingKind.CompositeAxis, moveX.Kind);
            Assert.AreEqual("A", moveX.NegativePrimary);
            Assert.AreEqual("LeftArrow", moveX.NegativeSecondary);
            Assert.AreEqual("D", moveX.PositivePrimary);
            Assert.AreEqual("RightArrow", moveX.PositiveSecondary);

            Assert.AreEqual(BindingKind.Axis, restored.GetBinding("LookX").Kind);
            Assert.AreEqual("Mouse X", restored.GetBinding("LookX").Primary);

            var special = restored.GetBinding("Special:Action|1");
            Assert.NotNull(special);
            Assert.AreEqual("Alpha1", special.Primary);
            Assert.AreEqual("Keypad1", special.Secondary);

            restored.Shutdown();
        }

        [Test]
        public void ImportBeforeDefaults_PreservesUserBindings_AndResetRestoresRegisteredDefaults()
        {
            // Typical boot order: user.cfg is loaded before gameplay modules register their default keys.
            m_Input.ImportBindingsText("Jump:Button:Mouse4,|MoveX:CompositeAxis:J,,L,");

            m_Input.SetDefaultBinding("Jump", InputBinding.Key("Space"));
            m_Input.SetDefaultBinding("MoveX", InputBinding.CompositeAxis("A", "D"));
            m_Input.SetDefaultBinding("Reload", InputBinding.Key("R"));

            Assert.AreEqual("Mouse4", m_Input.GetBinding("Jump").Primary, "Imported user binding must survive default registration.");
            Assert.AreEqual("J", m_Input.GetBinding("MoveX").NegativePrimary);
            Assert.AreEqual("R", m_Input.GetBinding("Reload").Primary, "Unbound actions receive their default.");

            Assert.IsTrue(m_Input.ResetBinding("Jump"));
            Assert.AreEqual("Space", m_Input.GetBinding("Jump").Primary, "Reset must restore the registered default, not the imported value.");

            // Imported values never become defaults even when no default was registered.
            m_Input.ImportBindingsText("Melee:Button:V,");
            Assert.IsFalse(m_Input.ResetBinding("Melee"));

            Assert.IsFalse(m_Input.GetAllBindings() is Dictionary<string, InputBinding>, "GetAllBindings must not expose the mutable backing dictionary.");
        }

        [Test]
        public void QualityKnobs_DefinesDesktopVSyncAntiAliasingAndAnisotropicDefaults()
        {
            var qm = new QualityManager();
            try
            {
                Assert.IsTrue(qm.HasKnob(QualityKnobs.VSyncCount));
                Assert.IsTrue(qm.HasKnob(QualityKnobs.AntiAliasing));
                Assert.IsTrue(qm.HasKnob(QualityKnobs.AnisotropicMode));

                Assert.AreEqual(0f, qm.GetKnobAt(QualityKnobs.AntiAliasing, 0));
                Assert.AreEqual(2f, qm.GetKnobAt(QualityKnobs.AntiAliasing, 2));
                Assert.AreEqual(4f, qm.GetKnobAt(QualityKnobs.AntiAliasing, 3));
                Assert.AreEqual(8f, qm.GetKnobAt(QualityKnobs.AntiAliasing, 4));

                Assert.AreEqual((float)QualityAnisotropicMode.Disable, qm.GetKnobAt(QualityKnobs.AnisotropicMode, 0));
                Assert.AreEqual((float)QualityAnisotropicMode.Enable, qm.GetKnobAt(QualityKnobs.AnisotropicMode, 2));
                Assert.AreEqual((float)QualityAnisotropicMode.ForceEnable, qm.GetKnobAt(QualityKnobs.AnisotropicMode, 4));

                Assert.AreEqual(0, QualityKnobs.NormalizeAntiAliasingSamples(-1));
                Assert.AreEqual(0, QualityKnobs.NormalizeAntiAliasingSamples(1));
                Assert.AreEqual(2, QualityKnobs.NormalizeAntiAliasingSamples(3));
                Assert.AreEqual(4, QualityKnobs.NormalizeAntiAliasingSamples(6));
                Assert.AreEqual(8, QualityKnobs.NormalizeAntiAliasingSamples(16));

                Assert.AreEqual(0, QualityKnobs.ClampVSyncCount(-2));
                Assert.AreEqual(2, QualityKnobs.ClampVSyncCount(2));
                Assert.AreEqual(4, QualityKnobs.ClampVSyncCount(9));

                Assert.AreEqual(QualityAnisotropicMode.Disable, QualityKnobs.ClampAnisotropicMode(-1));
                Assert.AreEqual(QualityAnisotropicMode.Enable, QualityKnobs.ClampAnisotropicMode(1));
                Assert.AreEqual(QualityAnisotropicMode.ForceEnable, QualityKnobs.ClampAnisotropicMode(5));
            }
            finally
            {
                qm.Shutdown();
            }
        }

        private sealed class RebindMockHelper : IInputHelper, IRebindableInputHelper
        {
            public bool IsTouchSupported => false;
            public readonly HashSet<string> PressedKeys = new HashSet<string>();
            public readonly Dictionary<string, float> Axes = new Dictionary<string, float>();
            public string TriggeredKeyThisFrame;

            public bool GetKey(string keyName) => PressedKeys.Contains(keyName);
            public bool GetKeyDown(string keyName) => PressedKeys.Contains(keyName);
            public bool GetKeyUp(string keyName) => false;
            public float GetAxisRaw(string axisName) => Axes.TryGetValue(axisName, out var v) ? v : 0f;

            public bool TryCaptureTriggeredKey(out string keyName)
            {
                if (!string.IsNullOrEmpty(TriggeredKeyThisFrame))
                {
                    keyName = TriggeredKeyThisFrame;
                    return true;
                }
                keyName = null;
                return false;
            }
        }
    }
}
