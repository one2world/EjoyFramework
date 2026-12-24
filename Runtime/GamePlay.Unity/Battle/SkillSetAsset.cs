//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using UnityEngine;

namespace EjoyFramework.GamePlay.Battle
{
    /// <summary>
    /// 技能配置集合资产（运行时可随 AssetBundle 打包加载，也可由编辑器 <c>SkillBuffConfigWindow</c> 可视化编辑）。
    /// </summary>
    [CreateAssetMenu(fileName = "SkillSet", menuName = "EjoyFramework/GamePlay/Battle/Skill Set")]
    public sealed class SkillSetAsset : ScriptableObject
    {
        public List<SkillDef> Skills = new List<SkillDef>();

        /// <summary>
        /// 将本资产配置的全部有效 <see cref="SkillDef"/> 一键注册进运行时 <see cref="ISkillManager"/>。
        /// </summary>
        public int RegisterAll(ISkillManager skillManager)
        {
            if (skillManager == null) throw new ArgumentNullException(nameof(skillManager));
            if (Skills == null || Skills.Count == 0) return 0;

            if (skillManager is ISkillCasting casting)
            {
                string error = SkillValidation.ValidateSet(Skills, casting.Capabilities);
                if (error != null) throw new ArgumentException(error);
            }
            int count = 0;
            for (int i = 0; i < Skills.Count; i++)
            {
                SkillDef def = Skills[i];
                if (def == null) continue;
                skillManager.RegisterSkill(def);
                count++;
            }
            return count;
        }
    }
}
