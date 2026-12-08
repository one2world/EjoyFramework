//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;

namespace EjoyFramework.Core.Debugger
{
    [Flags]
    public enum ConfigVarFlags : byte
    {
        None = 0,
        Save = 1 << 0,
        Cheat = 1 << 1,
        ServerInfo = 1 << 2,
        ClientInfo = 1 << 3,
        ReadOnly = 1 << 4,
    }

    public enum ConfigVarType : byte
    {
        String = 0,
        Int = 1,
        Float = 2,
    }

    /// <summary>
    /// 零反射配置变量（兼容 IL2CPP 裁剪），支持 Int / Float / String 视图、默认值恢复与变更检测。
    /// </summary>
    public sealed class ConfigVar
    {
        private string m_StringValue;
        private int m_IntValue;
        private float m_FloatValue;
        private bool m_Changed;
        private readonly Action<ConfigVar> m_OnDirty;

        public string Name { get; }
        public string Description { get; }
        public ConfigVarType Type { get; }
        public ConfigVarFlags Flags { get; }
        public string DefaultValue { get; }
        public bool HasChanged => m_Changed;

        public event Action<ConfigVar> ValueChanged;

        internal ConfigVar(
            string name,
            ConfigVarType type,
            string defaultValue,
            string description,
            ConfigVarFlags flags,
            Action<ConfigVar> onDirty)
        {
            Name = name;
            Type = type;
            DefaultValue = defaultValue ?? string.Empty;
            Description = description ?? string.Empty;
            Flags = flags;
            m_OnDirty = onDirty;
            ApplyValueInternal(DefaultValue, markDirty: false, raiseEvents: false);
        }

        public string Value
        {
            get => m_StringValue;
            set => ApplyValueInternal(value ?? string.Empty, markDirty: true, raiseEvents: true);
        }

        public int IntValue
        {
            get => m_IntValue;
            set => Value = value.ToString(CultureInfo.InvariantCulture);
        }

        public float FloatValue
        {
            get => m_FloatValue;
            set => Value = value.ToString("R", CultureInfo.InvariantCulture);
        }

        public bool BoolValue
        {
            get => m_IntValue != 0;
            set => IntValue = value ? 1 : 0;
        }

        public bool ConsumeChange()
        {
            if (!m_Changed) return false;
            m_Changed = false;
            return true;
        }

        public void ResetToDefault()
        {
            ApplyValueInternal(DefaultValue, markDirty: true, raiseEvents: true);
        }

        internal void ApplyStartupOverride(string rawValue)
        {
            ApplyValueInternal(rawValue ?? string.Empty, markDirty: false, raiseEvents: true);
        }

        private void ApplyValueInternal(string raw, bool markDirty, bool raiseEvents)
        {
            string normalized = raw ?? string.Empty;
            int parsedInt = 0;
            float parsedFloat = 0f;

            switch (Type)
            {
                case ConfigVarType.Int:
                    if (int.TryParse(normalized, NumberStyles.Integer, CultureInfo.InvariantCulture, out parsedInt))
                    {
                        parsedFloat = parsedInt;
                        normalized = parsedInt.ToString(CultureInfo.InvariantCulture);
                    }
                    else if (float.TryParse(normalized, NumberStyles.Float, CultureInfo.InvariantCulture, out parsedFloat) && float.IsFinite(parsedFloat))
                    {
                        parsedInt = (int)parsedFloat;
                        parsedFloat = parsedInt;
                        normalized = parsedInt.ToString(CultureInfo.InvariantCulture);
                    }
                    else
                    {
                        if (!raiseEvents)
                        {
                            parsedInt = 0;
                            parsedFloat = 0f;
                            normalized = "0";
                        }
                        else
                        {
                            return;
                        }
                    }
                    break;

                case ConfigVarType.Float:
                    if (float.TryParse(normalized, NumberStyles.Float, CultureInfo.InvariantCulture, out parsedFloat) && float.IsFinite(parsedFloat))
                    {
                        parsedInt = (int)parsedFloat;
                        normalized = parsedFloat.ToString("R", CultureInfo.InvariantCulture);
                    }
                    else
                    {
                        if (!raiseEvents)
                        {
                            parsedInt = 0;
                            parsedFloat = 0f;
                            normalized = "0";
                        }
                        else
                        {
                            return;
                        }
                    }
                    break;

                default:
                    int.TryParse(normalized, NumberStyles.Integer, CultureInfo.InvariantCulture, out parsedInt);
                    if (!float.TryParse(normalized, NumberStyles.Float, CultureInfo.InvariantCulture, out parsedFloat) || !float.IsFinite(parsedFloat))
                    {
                        parsedFloat = 0f;
                    }
                    break;
            }

            if (m_StringValue != null && string.Equals(m_StringValue, normalized, StringComparison.Ordinal))
            {
                return;
            }

            m_StringValue = normalized;
            m_IntValue = parsedInt;
            m_FloatValue = parsedFloat;

            if (raiseEvents)
            {
                m_Changed = true;
                if (markDirty)
                {
                    m_OnDirty?.Invoke(this);
                }
                ValueChanged?.Invoke(this);
            }
        }
    }

    /// <summary>
    /// 零反射 ConfigVar 注册表：支持显式注册、启动参数预设覆盖与 <c>.cfg</c> 持久化读写。
    /// </summary>
    public sealed class ConfigVarRegistry
    {
        private readonly Dictionary<string, ConfigVar> m_Vars = new Dictionary<string, ConfigVar>(StringComparer.OrdinalIgnoreCase);
        private readonly Dictionary<string, string> m_PendingStartupOverrides = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);

        public int Count => m_Vars.Count;
        public ConfigVarFlags DirtyFlags { get; private set; }
        public bool IsSaveDirty => (DirtyFlags & ConfigVarFlags.Save) != 0;

        public ConfigVar RegisterInt(string name, int defaultValue, string description = "", ConfigVarFlags flags = ConfigVarFlags.None)
            => RegisterInternal(name, ConfigVarType.Int, defaultValue.ToString(CultureInfo.InvariantCulture), description, flags);

        public ConfigVar RegisterFloat(string name, float defaultValue, string description = "", ConfigVarFlags flags = ConfigVarFlags.None)
            => RegisterInternal(name, ConfigVarType.Float, defaultValue.ToString("R", CultureInfo.InvariantCulture), description, flags);

        public ConfigVar RegisterString(string name, string defaultValue, string description = "", ConfigVarFlags flags = ConfigVarFlags.None)
            => RegisterInternal(name, ConfigVarType.String, defaultValue ?? string.Empty, description, flags);

        public bool Unregister(string name)
        {
            return !string.IsNullOrEmpty(name) && m_Vars.Remove(name);
        }

        public bool TryGet(string name, out ConfigVar variable)
        {
            if (!string.IsNullOrEmpty(name))
            {
                return m_Vars.TryGetValue(name, out variable);
            }
            variable = null;
            return false;
        }

        public IReadOnlyList<ConfigVar> GetAll()
        {
            var list = new List<ConfigVar>(m_Vars.Count);
            foreach (var v in m_Vars.Values) list.Add(v);
            list.Sort((a, b) => string.Compare(a.Name, b.Name, StringComparison.OrdinalIgnoreCase));
            return list;
        }

        public void ResetAllToDefault()
        {
            foreach (var v in m_Vars.Values)
            {
                v.ResetToDefault();
            }
        }

        public void SetStartupOverride(string name, string value)
        {
            if (string.IsNullOrWhiteSpace(name)) return;
            string key = name.Trim();
            if (m_Vars.TryGetValue(key, out var existing))
            {
                existing.ApplyStartupOverride(value);
            }
            else
            {
                m_PendingStartupOverrides[key] = value ?? string.Empty;
            }
        }

        public string SerializeSaveVars()
        {
            var sb = new StringBuilder(256);
            var sorted = GetAll();
            for (int i = 0; i < sorted.Count; i++)
            {
                var v = sorted[i];
                if ((v.Flags & ConfigVarFlags.Save) == 0) continue;
                sb.Append(v.Name).Append(" \"");
                EscapeConfigString(sb, v.Value);
                sb.AppendLine("\"");
            }
            return sb.ToString();
        }

        public void SaveToFile(string filePath, bool onlyIfDirty = false)
        {
            if (string.IsNullOrWhiteSpace(filePath))
                throw new ArgumentException("Config file path is invalid.", nameof(filePath));
            if (onlyIfDirty && !IsSaveDirty) return;

            string dir = Path.GetDirectoryName(filePath);
            if (!string.IsNullOrEmpty(dir) && !Directory.Exists(dir))
            {
                Directory.CreateDirectory(dir);
            }

            File.WriteAllText(filePath, SerializeSaveVars(), Encoding.UTF8);
            DirtyFlags &= ~ConfigVarFlags.Save;
        }

        public void ClearSaveDirtyFlag()
        {
            DirtyFlags &= ~ConfigVarFlags.Save;
        }

        private ConfigVar RegisterInternal(
            string name,
            ConfigVarType type,
            string defaultValue,
            string description,
            ConfigVarFlags flags)
        {
            if (!IsValidVarName(name))
                throw new FrameworkException(Utility.Text.Format("Invalid ConfigVar name: '{0}'.", name ?? "<null>"));

            if (m_Vars.TryGetValue(name, out var existing))
            {
                return existing;
            }

            var created = new ConfigVar(name, type, defaultValue, description, flags, OnVarDirty);
            m_Vars.Add(name, created);

            if (m_PendingStartupOverrides.TryGetValue(name, out string startupVal))
            {
                m_PendingStartupOverrides.Remove(name);
                created.ApplyStartupOverride(startupVal);
            }

            return created;
        }

        private void OnVarDirty(ConfigVar variable)
        {
            DirtyFlags |= variable.Flags;
        }

        public static bool IsValidVarName(string name)
        {
            if (string.IsNullOrEmpty(name)) return false;
            char first = name[0];
            if (!(char.IsLetter(first) || first == '_')) return false;
            for (int i = 1; i < name.Length; i++)
            {
                char c = name[i];
                if (!(char.IsLetterOrDigit(c) || c == '_' || c == '.' || c == '-'))
                    return false;
            }
            return true;
        }

        private static void EscapeConfigString(StringBuilder sb, string value)
        {
            if (string.IsNullOrEmpty(value)) return;
            for (int i = 0; i < value.Length; i++)
            {
                char c = value[i];
                if (c == '"' || c == '\\') sb.Append('\\');
                sb.Append(c);
            }
        }
    }
}
