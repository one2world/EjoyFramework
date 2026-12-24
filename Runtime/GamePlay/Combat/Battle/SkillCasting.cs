using System;
using System.Collections.Generic;
using EjoyFramework.GamePlay.Attributes;

namespace EjoyFramework.GamePlay.Battle
{
    [Flags]
    public enum SkillCapabilities { None = 0, CastTime = 1, Mana = 2, Area = 4, All = CastTime | Mana | Area }

    public interface ISkillCost
    {
        bool CanPay(IBattleEntity caster, int amount);
        bool TrySpend(IBattleEntity caster, int amount);
    }

    /// <summary>Spend an unmodified resource balance. Max mana and regeneration may use separate modifiers.</summary>
    public sealed class AttributeSkillCost : ISkillCost
    {
        private readonly Func<IBattleEntity, GameplayAttribute> balance;
        public AttributeSkillCost(Func<IBattleEntity, GameplayAttribute> balance)
            => this.balance = balance ?? throw new ArgumentNullException(nameof(balance));

        public bool CanPay(IBattleEntity caster, int amount) => amount >= 0 && balance(caster)?.BaseValue >= amount;

        public bool TrySpend(IBattleEntity caster, int amount)
        {
            var mana = balance(caster);
            if (amount < 0 || mana == null || !(mana.BaseValue >= amount)) return false;
            mana.BaseValue -= amount;
            return true;
        }
    }

    /// <summary>Fill in deterministic hit order. The list belongs to the caller.</summary>
    public delegate void AreaTargetResolver(IBattleEntity caster, SkillDef skill, IBattleEntity primary,
        List<IBattleEntity> targets);

    public interface ISkillCasting
    {
        SkillCapabilities Capabilities { get; }
        void ConfigureCasting(ISkillCost cost = null, AreaTargetResolver area = null);
        bool Interrupt(IBattleEntity caster);
        bool IsCasting(IBattleEntity caster);
    }

    public static class SkillValidation
    {
        public static string Error(SkillDef skill, SkillCapabilities available)
        {
            if (skill == null) return "Missing skill definition.";
            if (!(skill.CooldownSeconds >= 0) || float.IsInfinity(skill.CooldownSeconds)) return "Invalid CooldownSeconds.";
            if (!(skill.CastTimeSeconds >= 0) || float.IsInfinity(skill.CastTimeSeconds)) return "Invalid CastTimeSeconds.";
            if (skill.ManaCost < 0) return "Invalid ManaCost.";
            if (skill.ManaCost > 0 && (available & SkillCapabilities.Mana) == 0) return "ManaCost requires ISkillCost.";
            if (skill.CastTimeSeconds > 0 && (available & SkillCapabilities.CastTime) == 0) return "CastTimeSeconds requires ConfigureCasting.";
            if (skill.Targeting == TargetingMode.AreaOfEffect && (available & SkillCapabilities.Area) == 0)
                return "AreaOfEffect requires an AreaTargetResolver.";
            return null;
        }

        public static string ValidateSet(IReadOnlyList<SkillDef> skills, SkillCapabilities available)
        {
            using var lease = global::EjoyFramework.Core.HashSetPool<int>.Get(out var ids);
            foreach (var skill in skills)
            {
                if (skill == null) continue;
                if (!ids.Add(skill.SkillId)) return $"Duplicate skill ID {skill.SkillId}.";
                var error = Error(skill, available);
                if (error != null) return $"Skill {skill.SkillId}: {error}";
            }
            return null;
        }
    }
}
