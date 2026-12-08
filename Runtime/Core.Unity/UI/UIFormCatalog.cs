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
    /// 独立于启动场景的 UI 界面注册目录资产（解决多人并行新增 UI 时修改启动场景 UIComponent 导致的 Git 冲突）。
    /// 支持代码生成器自动写入/更新条目并分配稳定递增 ID，供 <see cref="UIComponent"/> 启动自动加载及 <c>UIFormIdGenerator</c> 离线生成常量。
    /// </summary>
    [CreateAssetMenu(fileName = "UIFormCatalog", menuName = "EjoyFramework/UI/UI Form Catalog")]
    public sealed class UIFormCatalog : ScriptableObject
    {
        public const int DefaultStartId = 1001;

        [SerializeField]
        private List<UIComponent.UIFormDefConfig> m_Forms = new List<UIComponent.UIFormDefConfig>();

        public IReadOnlyList<UIComponent.UIFormDefConfig> Forms => m_Forms;

        public bool TryGetById(int id, out UIComponent.UIFormDefConfig config)
        {
            for (int i = 0; i < m_Forms.Count; i++)
            {
                var c = m_Forms[i];
                if (c != null && c.Id == id)
                {
                    config = c;
                    return true;
                }
            }
            config = null;
            return false;
        }

        public bool TryGetByAssetPath(string assetPath, out UIComponent.UIFormDefConfig config)
        {
            if (!string.IsNullOrEmpty(assetPath))
            {
                string norm = NormalizePath(assetPath);
                for (int i = 0; i < m_Forms.Count; i++)
                {
                    var c = m_Forms[i];
                    if (c != null && string.Equals(NormalizePath(c.AssetPath), norm, StringComparison.OrdinalIgnoreCase))
                    {
                        config = c;
                        return true;
                    }
                }
            }
            config = null;
            return false;
        }

        /// <summary>
        /// 按资源路径新增或更新一条界面注册定义；已存在时保留原有稳定 <c>Id</c>，新增时自动分配下一个未占用 <c>Id</c>。
        /// </summary>
        public UIComponent.UIFormDefConfig Upsert(
            string assetPath,
            string groupName = "Window",
            int priority = 0,
            bool pauseCovered = false,
            bool modal = false,
            bool allowMultiple = false,
            bool reusable = true)
        {
            if (string.IsNullOrWhiteSpace(assetPath))
                throw new ArgumentException("UIForm assetPath is required.", nameof(assetPath));

            string normalized = NormalizePath(assetPath);
            if (TryGetByAssetPath(normalized, out var existing))
            {
                existing.AssetPath = normalized;
                existing.GroupName = string.IsNullOrEmpty(groupName) ? "Window" : groupName;
                existing.Priority = priority;
                existing.PauseCoveredUIForm = pauseCovered;
                existing.Modal = modal;
                existing.AllowMultiple = allowMultiple;
                existing.Reusable = reusable;
                return existing;
            }

            int nextId = AllocateNextId();
            var created = new UIComponent.UIFormDefConfig
            {
                Id = nextId,
                AssetPath = normalized,
                GroupName = string.IsNullOrEmpty(groupName) ? "Window" : groupName,
                Priority = priority,
                PauseCoveredUIForm = pauseCovered,
                Modal = modal,
                AllowMultiple = allowMultiple,
                Reusable = reusable,
            };
            m_Forms.Add(created);
            return created;
        }

        private int AllocateNextId()
        {
            int maxId = DefaultStartId - 1;
            for (int i = 0; i < m_Forms.Count; i++)
            {
                var c = m_Forms[i];
                if (c != null && c.Id > maxId) maxId = c.Id;
            }
            return maxId + 1;
        }

        private static string NormalizePath(string path)
        {
            return string.IsNullOrEmpty(path) ? string.Empty : path.Trim().Replace('\\', '/');
        }
    }
}
