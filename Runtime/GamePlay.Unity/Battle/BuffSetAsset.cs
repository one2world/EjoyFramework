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
    /// Buff 配置集合资产（运行时可随 AssetBundle 打包加载，也可由编辑器 <c>SkillBuffConfigWindow</c> 可视化编辑）。
    /// </summary>
    [CreateAssetMenu(fileName = "BuffSet", menuName = "EjoyFramework/GamePlay/Battle/Buff Set")]
    public sealed class BuffSetAsset : ScriptableObject
    {
        public List<BuffDef> Buffs = new List<BuffDef>();

        /// <summary>
        /// 将本资产配置的全部有效 <see cref="BuffDef"/> 一键注册进运行时 <see cref="IBuffManager"/>。
        /// </summary>
        public int RegisterAll(IBuffManager buffManager)
        {
            if (buffManager == null) throw new ArgumentNullException(nameof(buffManager));
            if (Buffs == null || Buffs.Count == 0) return 0;

            int count = 0;
            for (int i = 0; i < Buffs.Count; i++)
            {
                BuffDef def = Buffs[i];
                if (def == null) continue;
                buffManager.RegisterBuff(def);
                count++;
            }
            return count;
        }
    }
}
