//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using EjoyFramework.Core.Unity;
using NUnit.Framework;
using UnityEngine;

namespace EjoyFramework.Tests
{
    public sealed class ProfilePreferencesTests
    {
        [Test]
        public void LegacyTypesAndIndependentSlotsSurviveNestedBatches()
        {
            string key = Guid.NewGuid().ToString("N");
            var legacy = new ProfilePreferences("");
            var second = new ProfilePreferences("Slot1.");
            try
            {
                PlayerPrefs.SetInt(key, 42);
                Assert.AreEqual(42, legacy.GetInt(key));
                using (second.BeginSaveBatch())
                {
                    var inner = second.BeginSaveBatch();
                    second.SetString(key, "other");
                    second.Save();
                    inner.Dispose();
                    inner.Dispose();
                    second.SetFloat(key + ".scale", 1.5f);
                }
                Assert.AreEqual("other", PlayerPrefs.GetString("Slot1." + key));
                Assert.AreEqual(1.5f, PlayerPrefs.GetFloat("Slot1." + key + ".scale"));
                Assert.AreEqual(42, PlayerPrefs.GetInt(key));
            }
            finally
            {
                legacy.DeleteKey(key);
                second.DeleteKey(key);
                second.DeleteKey(key + ".scale");
                second.Save();
            }
        }

        [Test]
        public void TemporarySessionNeverFallsThroughToDisk()
        {
            string key = Guid.NewGuid().ToString("N");
            try
            {
                PlayerPrefs.SetInt(key, 42);
                var profile = ProfilePreferences.CreateTemporary();
                Assert.IsFalse(profile.HasKey(key));
                Assert.AreEqual(7, profile.GetInt(key, 7));
                using (profile.BeginSaveBatch())
                {
                    profile.SetInt(key, 1);
                    Assert.AreEqual(1, profile.GetInt(key));
                    profile.DeleteKey(key);
                    profile.SetString(key, "practice");
                    Assert.AreEqual("practice", profile.GetString(key));
                }
                Assert.IsFalse(ProfilePreferences.CreateTemporary().HasKey(key));
                Assert.AreEqual(42, PlayerPrefs.GetInt(key));
            }
            finally { PlayerPrefs.DeleteKey(key); }
        }
    }
}
