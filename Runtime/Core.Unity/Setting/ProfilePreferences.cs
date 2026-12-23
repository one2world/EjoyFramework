//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 固定键前缀的原生 PlayerPrefs 视图，保留旧档案的 int、float 和 string 类型。
    /// 在 Unity 主线程使用。批处理仅合并 Save，不提供回滚或跨实例事务。
    /// </summary>
    public sealed class ProfilePreferences
    {
        private readonly string m_Prefix;
        private readonly Dictionary<string, object> m_Temporary;
        private int m_BatchDepth;

        public ProfilePreferences(string prefix)
        {
            m_Prefix = prefix ?? throw new ArgumentNullException(nameof(prefix));
        }

        private ProfilePreferences() => m_Temporary = new Dictionary<string, object>(StringComparer.Ordinal);

        /// <summary>独立的空白练习档案，不读写持久化档案。退出时丢弃此实例。</summary>
        public static ProfilePreferences CreateTemporary() => new ProfilePreferences();

        public bool HasKey(string key) => m_Temporary != null
            ? m_Temporary.ContainsKey(key) : PlayerPrefs.HasKey(m_Prefix + key);

        public int GetInt(string key, int fallback = 0) => m_Temporary != null
            ? Read(key, fallback) : PlayerPrefs.GetInt(m_Prefix + key, fallback);

        public float GetFloat(string key, float fallback = 0) => m_Temporary != null
            ? Read(key, fallback) : PlayerPrefs.GetFloat(m_Prefix + key, fallback);

        public string GetString(string key, string fallback = "") => m_Temporary != null
            ? Read(key, fallback) : PlayerPrefs.GetString(m_Prefix + key, fallback);

        private T Read<T>(string key, T fallback) =>
            m_Temporary.TryGetValue(key, out var value) && value is T typed ? typed : fallback;

        public void SetInt(string key, int value)
        {
            if (m_Temporary != null) m_Temporary[key] = value;
            else PlayerPrefs.SetInt(m_Prefix + key, value);
        }

        public void SetFloat(string key, float value)
        {
            if (m_Temporary != null) m_Temporary[key] = value;
            else PlayerPrefs.SetFloat(m_Prefix + key, value);
        }

        public void SetString(string key, string value)
        {
            if (m_Temporary != null) m_Temporary[key] = value;
            else PlayerPrefs.SetString(m_Prefix + key, value);
        }

        public void DeleteKey(string key)
        {
            if (m_Temporary != null) m_Temporary.Remove(key);
            else PlayerPrefs.DeleteKey(m_Prefix + key);
        }

        public void Save()
        {
            if (m_Temporary != null) return;
            if (m_BatchDepth == 0) PlayerPrefs.Save();
        }

        /// <summary>最外层释放时调用一次 Save，包含未显式请求保存的修改。</summary>
        public IDisposable BeginSaveBatch() => new SaveScope(this);

        private sealed class SaveScope : IDisposable
        {
            private ProfilePreferences m_Owner;

            internal SaveScope(ProfilePreferences owner)
            {
                m_Owner = owner;
                owner.m_BatchDepth++;
            }

            public void Dispose()
            {
                var owner = m_Owner;
                if (owner == null) return;
                m_Owner = null;
                if (--owner.m_BatchDepth == 0) owner.Save();
            }
        }
    }
}
