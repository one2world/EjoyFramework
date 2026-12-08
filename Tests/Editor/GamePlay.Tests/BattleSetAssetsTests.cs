//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using EjoyFramework.GamePlay.Battle;
using NUnit.Framework;
using UnityEngine;

namespace EjoyFramework.GamePlay.Tests
{
    public sealed class BattleSetAssetsTests
    {
        [Test]
        public void SkillSetAsset_And_BuffSetAsset_LiveInRuntimeAssemblyAndRegisterDefinitions()
        {
            Assert.AreEqual("EjoyFramework.GamePlay.Unity", typeof(SkillSetAsset).Assembly.GetName().Name);
            Assert.AreEqual("EjoyFramework.GamePlay.Unity", typeof(BuffSetAsset).Assembly.GetName().Name);

            SkillSetAsset skillSet = ScriptableObject.CreateInstance<SkillSetAsset>();
            BuffSetAsset buffSet = ScriptableObject.CreateInstance<BuffSetAsset>();
            try
            {
                skillSet.Skills.Add(new SkillDef
                {
                    SkillId = 101,
                    Name = "Fireball",
                    CooldownSeconds = 3f,
                    BaseDamage = 40,
                    DamageScaling = 1.2f,
                    Targeting = TargetingMode.SingleTarget,
                    BuffsApplied = new[] { 201 },
                });

                buffSet.Buffs.Add(new BuffDef
                {
                    BuffId = 201,
                    Name = "Burn",
                    Kind = BuffKind.DOT,
                    DurationSeconds = 4f,
                    TickIntervalSeconds = 1f,
                    TickAmount = 10,
                    Stacking = StackRule.Refresh,
                    MaxStacks = 1,
                });

                var skillMgr = new SkillManager();
                var buffMgr = new BuffManager();

                Assert.AreEqual(1, skillSet.RegisterAll(skillMgr));
                Assert.AreEqual(1, buffSet.RegisterAll(buffMgr));
                Assert.IsNotNull(skillMgr.GetSkill(101));
                Assert.AreEqual("Fireball", skillMgr.GetSkill(101).Name);
            }
            finally
            {
                Object.DestroyImmediate(skillSet);
                Object.DestroyImmediate(buffSet);
            }
        }
    }
}
