//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;

using EjoyFramework.Core;
namespace EjoyFramework.GamePlay.Battle
{
    /// <summary>技能配置定义（业务通过 ConfigBlob 或 SkillSetAsset 配置）。</summary>
    [Serializable]
    public sealed class SkillDef
    {
        public int SkillId;
        public string Name;
        public float CooldownSeconds;
        public float CastTimeSeconds;
        public int BaseDamage;
        public float DamageScaling;       // attacker.Attack * DamageScaling = bonus
        public int ManaCost;
        public TargetingMode Targeting;
        public int[] BuffsApplied;        // 命中目标后施加的 BuffId 列表
    }

    public enum TargetingMode
    {
        SingleTarget,
        AreaOfEffect,
        Self,
    }

    /// <summary>技能管理器接口。</summary>
    public interface ISkillManager
    {
        void RegisterSkill(SkillDef def);
        SkillDef GetSkill(int skillId);
        bool CanCast(IBattleEntity caster, int skillId);
        bool Cast(IBattleEntity caster, int skillId, IBattleEntity target, IBuffManager buffManager = null, IDamageCalculator damageCalculator = null);
        float GetRemainingCooldown(IBattleEntity caster, int skillId);

        event Action<IBattleEntity, SkillDef, IBattleEntity> SkillCast;
        event Action<IBattleEntity, SkillDef, IBattleEntity, int> SkillHit;   // caster, def, target, damage
    }

    /// <summary>伤害计算器抽象：业务可注入自家公式。</summary>
    public interface IDamageCalculator
    {
        int Calculate(IBattleEntity attacker, IBattleEntity defender, SkillDef skill);
    }

    /// <summary>默认伤害公式：(baseDamage + attacker.Attack * scaling) * (1 - defense/(defense+100))，向下取整 1+。</summary>
    public sealed class DefaultDamageCalculator : IDamageCalculator
    {
        /// <summary>共享无状态实例：Cast 未注入计算器时复用此实例，避免每次施法分配。</summary>
        public static readonly DefaultDamageCalculator Instance = new DefaultDamageCalculator();

        public int Calculate(IBattleEntity attacker, IBattleEntity defender, SkillDef skill)
        {
            int rawAttack = (int)(skill.BaseDamage + attacker.Attack * skill.DamageScaling);
            float reduction = defender.Defense / (defender.Defense + 100f);
            int dmg = (int)(rawAttack * (1f - reduction));
            return dmg < 1 ? 1 : dmg;
        }
    }

    public sealed class SkillManager : FrameworkModule, ISkillManager, ISkillCasting
    {
        private readonly Dictionary<int, SkillDef> m_Skills = new Dictionary<int, SkillDef>();
        // (casterEntityId, skillId) → lastCastTime
        private readonly Dictionary<long, float> m_LastCastTime = new Dictionary<long, float>();
        private readonly List<long> m_ExpiredCooldownKeys = new List<long>();
        private float m_NowSeconds;

        public event Action<IBattleEntity, SkillDef, IBattleEntity> SkillCast;
        public event Action<IBattleEntity, SkillDef, IBattleEntity, int> SkillHit;

        public override int Priority { get { return 0; } }
        public override void Update(float deltaTime, float unscaledDeltaTime)
        {
            m_NowSeconds += deltaTime;
            if (m_Pending.Count != 0) AdvanceCasts();
            if (m_LastCastTime.Count == 0) return;

            m_ExpiredCooldownKeys.Clear();
            foreach (var pair in m_LastCastTime)
            {
                int skillId = unchecked((int)(uint)pair.Key);
                if (!m_Skills.TryGetValue(skillId, out var def)
                    || pair.Value + def.CooldownSeconds <= m_NowSeconds)
                {
                    m_ExpiredCooldownKeys.Add(pair.Key);
                }
            }
            for (int i = 0; i < m_ExpiredCooldownKeys.Count; i++)
            {
                m_LastCastTime.Remove(m_ExpiredCooldownKeys[i]);
            }
            m_ExpiredCooldownKeys.Clear();
        }

        public override void Shutdown()
        {
            m_Skills.Clear();
            m_Busy.Clear();
            m_Pending.Clear();
            m_Cost = null;
            m_Area = null;
            SkillCast = null;
            SkillHit = null;
            Capabilities = SkillCapabilities.None;
            m_LastCastTime.Clear();
            m_ExpiredCooldownKeys.Clear();
            m_NowSeconds = 0f;
        }

        public void RegisterSkill(SkillDef def)
        {
            Framework.EnsureMainThread(nameof(RegisterSkill));
            if (def == null) throw new FrameworkException("def is null.");
            string error = SkillValidation.Error(def, Capabilities);
            if (error != null) throw new FrameworkException(error);
            m_Skills[def.SkillId] = def;
        }

        private struct CastRequest
        {
            public IBattleEntity Caster, Target;
            public SkillDef Skill;
            public IBuffManager Buffs;
            public IDamageCalculator Damage;
            public float Due;
        }

        private readonly List<CastRequest> m_Pending = new List<CastRequest>();
        private readonly HashSet<int> m_Busy = new HashSet<int>();
        private ISkillCost m_Cost;
        private AreaTargetResolver m_Area;
        public SkillCapabilities Capabilities { get; private set; }

        public void ConfigureCasting(ISkillCost cost = null, AreaTargetResolver area = null)
        {
            Framework.EnsureMainThread(nameof(ConfigureCasting));
            if (m_Skills.Count != 0) throw new InvalidOperationException("Configure casting before registration.");
            m_Cost = cost;
            m_Area = area;
            Capabilities = SkillCapabilities.CastTime;
            if (cost != null) Capabilities |= SkillCapabilities.Mana;
            if (area != null) Capabilities |= SkillCapabilities.Area;
        }

        public bool IsCasting(IBattleEntity caster) => caster != null && m_Busy.Contains(caster.EntityId);

        public bool Interrupt(IBattleEntity caster)
        {
            Framework.EnsureMainThread(nameof(Interrupt));
            for (int i = 0; i < m_Pending.Count; i++)
            {
                if (!ReferenceEquals(m_Pending[i].Caster, caster)) continue;
                m_Pending.RemoveAt(i);
                m_Busy.Remove(caster.EntityId);
                return true;
            }
            return false;
        }

        private void AdvanceCasts()
        {
            for (int i = m_Pending.Count - 1; i >= 0; i--)
            {
                var cast = m_Pending[i];
                if (cast.Caster.IsAlive && (cast.Skill.Targeting != TargetingMode.SingleTarget || cast.Target?.IsAlive == true))
                    continue;
                m_Pending.RemoveAt(i);
                m_Busy.Remove(cast.Caster.EntityId);
            }
            while (m_Pending.Count > 0 && m_Pending[0].Due <= m_NowSeconds)
            {
                var cast = m_Pending[0];
                m_Pending.RemoveAt(0);
                Resolve(cast);
            }
        }

        public SkillDef GetSkill(int skillId)
        {
            return m_Skills.TryGetValue(skillId, out var d) ? d : null;
        }

        public bool CanCast(IBattleEntity caster, int skillId)
        {
            if (caster == null || !caster.IsAlive) return false;
            if (!m_Skills.TryGetValue(skillId, out var def)) return false;
            return !IsCasting(caster) && GetRemainingCooldown(caster, skillId) <= 0f &&
                (def.ManaCost == 0 || m_Cost.CanPay(caster, def.ManaCost));
        }

        public float GetRemainingCooldown(IBattleEntity caster, int skillId)
        {
            if (caster == null) return 0f;
            if (!m_Skills.TryGetValue(skillId, out var def)) return 0f;
            long key = MakeKey(caster.EntityId, skillId);
            if (!m_LastCastTime.TryGetValue(key, out float last)) return 0f;
            float remaining = (last + def.CooldownSeconds) - m_NowSeconds;
            return remaining > 0f ? remaining : 0f;
        }

        public bool Cast(IBattleEntity caster, int skillId, IBattleEntity target,
            IBuffManager buffManager = null, IDamageCalculator damageCalculator = null)
        {
            Framework.EnsureMainThread(nameof(Cast));
            if (!CanCast(caster, skillId)) return false;
            var def = m_Skills[skillId];
            if (def.Targeting == TargetingMode.SingleTarget && target?.IsAlive != true) return false;
            var cast = new CastRequest
            {
                Caster = caster, Target = target, Skill = def, Buffs = buffManager,
                Damage = damageCalculator ?? DefaultDamageCalculator.Instance, Due = m_NowSeconds + def.CastTimeSeconds
            };
            if (!m_Busy.Add(caster.EntityId)) return false;
            if (def.CastTimeSeconds == 0) return Resolve(cast);
            int index = m_Pending.Count;
            while (index > 0 && m_Pending[index - 1].Due > cast.Due) index--;
            m_Pending.Insert(index, cast);
            return true;
        }

        private bool Resolve(in CastRequest cast)
        {
            var caster = cast.Caster;
            var def = cast.Skill;
            try
            {
                if (!caster.IsAlive) return false;
                if (def.Targeting != TargetingMode.AreaOfEffect)
                {
                    var target = def.Targeting == TargetingMode.Self ? caster : cast.Target;
                    if (target?.IsAlive != true || !Commit(cast)) return false;
                    Apply(cast, target);
                    return true;
                }

                using var targetsLease = ListPool<IBattleEntity>.Get(out var targets);
                using var idsLease = HashSetPool<int>.Get(out var ids);
                m_Area(caster, def, cast.Target, targets);
                int count = 0;
                for (int i = 0; i < targets.Count; i++)
                {
                    var target = targets[i];
                    if (target?.IsAlive == true && ids.Add(target.EntityId)) targets[count++] = target;
                }
                if (count == 0 || !Commit(cast)) return false;
                for (int i = 0; i < count; i++) Apply(cast, targets[i]);
                return true;
            }
            finally { m_Busy.Remove(caster.EntityId); }
        }

        private bool Commit(in CastRequest cast)
        {
            var skill = cast.Skill;
            if (skill.ManaCost > 0 && !m_Cost.TrySpend(cast.Caster, skill.ManaCost)) return false;
            m_LastCastTime[MakeKey(cast.Caster.EntityId, skill.SkillId)] = m_NowSeconds;
            try { SkillCast?.Invoke(cast.Caster, skill, cast.Target); }
            catch (Exception ex) { FrameworkLog.Error("SkillCast handler threw: {0}", ex); }
            return true;
        }

        private void Apply(in CastRequest cast, IBattleEntity target)
        {
            if (!target.IsAlive) return;
            if (cast.Skill.Targeting != TargetingMode.Self)
            {
                int damage = cast.Damage.Calculate(cast.Caster, target, cast.Skill);
                target.ApplyDamage(damage, cast.Caster);
                try { SkillHit?.Invoke(cast.Caster, cast.Skill, target, damage); }
                catch (Exception ex) { FrameworkLog.Error("SkillHit handler threw: {0}", ex); }
            }
            if (cast.Buffs != null && cast.Skill.BuffsApplied != null)
                foreach (int id in cast.Skill.BuffsApplied) cast.Buffs.ApplyBuff(target, id, cast.Caster);
        }

        private static long MakeKey(int entityId, int skillId) => ((long)entityId << 32) | (uint)skillId;
    }
}
