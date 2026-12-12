//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Collections.ObjectModel;
using System.Text;

namespace EjoyFramework.Core.Input
{
    internal sealed class InputManager : FrameworkModule, IInputManager
    {
        private readonly Dictionary<string, InputBinding> m_Bindings = new Dictionary<string, InputBinding>();
        private readonly Dictionary<string, InputBinding> m_DefaultBindings = new Dictionary<string, InputBinding>();
        private ReadOnlyDictionary<string, InputBinding> m_ReadOnlyBindings;
        private readonly Stack<InputContext> m_ContextStack = new Stack<InputContext>();
        private IInputHelper m_Helper;
        // 缓存 helper 方法委托：GetButton* 每帧调用，method-group→delegate 转换每次都会分配一个 Func。
        // 在 SetHelper 时一次性绑定，避免每帧 GC。helper 为空时三者均为 null（Query 据此早退）。
        private Func<string, bool> m_GetKey;
        private Func<string, bool> m_GetKeyDown;
        private Func<string, bool> m_GetKeyUp;

        public InputManager() { m_ContextStack.Push(InputContext.Game); }

        public override int Priority { get { return 0; } }

        // 必需配置自检：依赖外部注入的 IInputHelper 才能读取按键/轴；未注入时所有查询静默返回默认值。
        public override bool RequiresConfiguration { get { return true; } }
        public override bool IsModuleConfigured { get { return m_Helper != null; } }
        public override string ConfigurationHint { get { return "InputManager needs IInputHelper — call GameEntry.Input.SetHelper(...) (or the framework's helper-injection) before use."; } }

        public override void Update(float deltaTime, float unscaledDeltaTime) { }
        public override void Shutdown()
        {
            m_Bindings.Clear();
            m_DefaultBindings.Clear();
            m_ContextStack.Clear();
            m_ContextStack.Push(InputContext.Game);
        }

        public void SetHelper(IInputHelper helper)
        {
            Framework.EnsureMainThread(nameof(SetHelper));
            if (helper == null) throw new FrameworkException("Input helper is invalid.");
            m_Helper = helper;
            // 一次性缓存委托，供每帧 GetButton* 无分配复用。
            m_GetKey = helper.GetKey;
            m_GetKeyDown = helper.GetKeyDown;
            m_GetKeyUp = helper.GetKeyUp;
        }

        public void SetBinding(string actionName, InputBinding binding)
        {
            Framework.EnsureMainThread(nameof(SetBinding));
            ApplyBinding(actionName, binding, recordAsDefaultIfAbsent: true);
        }

        private void ApplyBinding(string actionName, InputBinding binding, bool recordAsDefaultIfAbsent)
        {
            if (string.IsNullOrEmpty(actionName)) throw new FrameworkException("actionName is empty.");
            if (binding == null) throw new FrameworkException("binding is null.");
            if (recordAsDefaultIfAbsent && !m_DefaultBindings.ContainsKey(actionName))
            {
                m_DefaultBindings[actionName] = binding.Clone();
            }
            m_Bindings[actionName] = binding;
        }

        public void SetDefaultBinding(string actionName, InputBinding defaultBinding, bool applyIfUnbound = true)
        {
            Framework.EnsureMainThread(nameof(SetDefaultBinding));
            if (string.IsNullOrEmpty(actionName)) throw new FrameworkException("actionName is empty.");
            if (defaultBinding == null) throw new FrameworkException("defaultBinding is null.");
            m_DefaultBindings[actionName] = defaultBinding.Clone();
            if (applyIfUnbound && !m_Bindings.ContainsKey(actionName))
            {
                m_Bindings[actionName] = defaultBinding.Clone();
            }
        }

        public InputBinding GetBinding(string actionName)
        {
            if (string.IsNullOrEmpty(actionName)) return null;
            return m_Bindings.TryGetValue(actionName, out var b) ? b : null;
        }

        public IReadOnlyDictionary<string, InputBinding> GetAllBindings()
        {
            return m_ReadOnlyBindings ?? (m_ReadOnlyBindings = new ReadOnlyDictionary<string, InputBinding>(m_Bindings));
        }

        public bool ResetBinding(string actionName)
        {
            Framework.EnsureMainThread(nameof(ResetBinding));
            if (string.IsNullOrEmpty(actionName)) return false;
            if (!m_DefaultBindings.TryGetValue(actionName, out var def)) return false;
            m_Bindings[actionName] = def.Clone();
            return true;
        }

        public void ResetToDefaults()
        {
            Framework.EnsureMainThread(nameof(ResetToDefaults));
            foreach (var kv in m_DefaultBindings)
            {
                m_Bindings[kv.Key] = kv.Value.Clone();
            }
        }

        public void ClearBindings()
        {
            Framework.EnsureMainThread(nameof(ClearBindings));
            m_Bindings.Clear();
            m_DefaultBindings.Clear();
        }

        public bool TryCaptureTriggeredKey(out string keyName)
        {
            if (m_Helper is IRebindableInputHelper rebindable)
            {
                return rebindable.TryCaptureTriggeredKey(out keyName);
            }
            keyName = null;
            return false;
        }

        public bool TryFindConflict(string keyName, string ignoreActionName, out string conflictingActionName)
        {
            conflictingActionName = null;
            if (string.IsNullOrEmpty(keyName)) return false;

            foreach (var kv in m_Bindings)
            {
                if (!string.IsNullOrEmpty(ignoreActionName) &&
                    string.Equals(kv.Key, ignoreActionName, StringComparison.Ordinal))
                {
                    continue;
                }

                if (kv.Value != null && kv.Value.ContainsKey(keyName))
                {
                    conflictingActionName = kv.Key;
                    return true;
                }
            }
            return false;
        }

        public string ExportBindingsText()
        {
            if (m_Bindings.Count == 0) return string.Empty;

            var names = new List<string>(m_Bindings.Count);
            foreach (var key in m_Bindings.Keys) names.Add(key);
            names.Sort(StringComparer.Ordinal);

            var sb = new StringBuilder(names.Count * 32);
            for (int i = 0; i < names.Count; i++)
            {
                string action = names[i];
                var b = m_Bindings[action];
                if (b == null) continue;
                if (sb.Length > 0) sb.Append('|');

                EscapeToken(sb, action);
                sb.Append(':');
                switch (b.Kind)
                {
                    case BindingKind.Axis:
                        sb.Append("Axis:");
                        EscapeToken(sb, b.Primary);
                        break;
                    case BindingKind.CompositeAxis:
                        sb.Append("CompositeAxis:");
                        EscapeToken(sb, b.NegativePrimary);
                        sb.Append(',');
                        EscapeToken(sb, b.NegativeSecondary);
                        sb.Append(',');
                        EscapeToken(sb, b.PositivePrimary);
                        sb.Append(',');
                        EscapeToken(sb, b.PositiveSecondary);
                        break;
                    default:
                        sb.Append("Button:");
                        EscapeToken(sb, b.Primary);
                        sb.Append(',');
                        EscapeToken(sb, b.Secondary);
                        break;
                }
            }
            return sb.ToString();
        }

        public void ImportBindingsText(string text)
        {
            Framework.EnsureMainThread(nameof(ImportBindingsText));
            if (string.IsNullOrWhiteSpace(text)) return;

            int start = 0;
            int len = text.Length;
            while (start < len)
            {
                int end = start;
                while (end < len && text[end] != '|' && text[end] != '\n' && text[end] != '\r')
                {
                    end++;
                }

                if (end > start)
                {
                    ParseBindingRecord(text, start, end - start);
                }
                start = end + 1;
            }
        }

        public InputContext CurrentContext
        {
            get { return m_ContextStack.Count > 0 ? m_ContextStack.Peek() : InputContext.Game; }
        }

        public void PushContext(InputContext context)
        {
            Framework.EnsureMainThread(nameof(PushContext));
            m_ContextStack.Push(context);
        }

        public void PopContext()
        {
            Framework.EnsureMainThread(nameof(PopContext));
            if (m_ContextStack.Count > 1) m_ContextStack.Pop();
        }

        public bool TryGetPointerPosition(out float x, out float y)
        {
            x = y = 0;
            if (CurrentContext != InputContext.Game || !(m_Helper is IPointerInputHelper pointer)) return false;
            if (pointer.TryGetPointerPosition(out x, out y)) return true;
            x = y = 0; return false;
        }

        // ===== 查询 =====
        // 只在 InputContext.Game 下生效；其他 context 屏蔽业务输入

        public float GetAxis(string actionName)
        {
            if (CurrentContext != InputContext.Game || m_Helper == null) return 0f;
            if (!m_Bindings.TryGetValue(actionName, out var b) || b == null) return 0f;
            if (b.Kind == BindingKind.Axis)
            {
                return m_Helper.GetAxisRaw(b.Primary);
            }
            if (b.Kind == BindingKind.CompositeAxis)
            {
                float value = 0f;
                bool neg = (!string.IsNullOrEmpty(b.NegativePrimary) && m_Helper.GetKey(b.NegativePrimary))
                        || (!string.IsNullOrEmpty(b.NegativeSecondary) && m_Helper.GetKey(b.NegativeSecondary));
                bool pos = (!string.IsNullOrEmpty(b.PositivePrimary) && m_Helper.GetKey(b.PositivePrimary))
                        || (!string.IsNullOrEmpty(b.PositiveSecondary) && m_Helper.GetKey(b.PositiveSecondary));
                if (neg) value -= 1f;
                if (pos) value += 1f;
                return value;
            }
            // 按键模式映射到 0 / 1
            bool pressed = (!string.IsNullOrEmpty(b.Primary) && m_Helper.GetKey(b.Primary))
                        || (!string.IsNullOrEmpty(b.Secondary) && m_Helper.GetKey(b.Secondary));
            return pressed ? 1f : 0f;
        }

        public bool GetButton(string actionName) => Query(actionName, m_GetKey);
        public bool GetButtonDown(string actionName) => Query(actionName, m_GetKeyDown);
        public bool GetButtonUp(string actionName) => Query(actionName, m_GetKeyUp);

        public bool IsTouchSupported => m_Helper != null && m_Helper.IsTouchSupported;

        private bool Query(string actionName, Func<string, bool> getter)
        {
            if (CurrentContext != InputContext.Game || getter == null) return false;
            if (!m_Bindings.TryGetValue(actionName, out var b) || b == null) return false;
            if (b.Kind == BindingKind.Button)
            {
                if (!string.IsNullOrEmpty(b.Primary) && getter(b.Primary)) return true;
                if (!string.IsNullOrEmpty(b.Secondary) && getter(b.Secondary)) return true;
            }
            return false;
        }

        private void ParseBindingRecord(string text, int offset, int length)
        {
            // Trim leading/trailing spaces
            int end = offset + length;
            while (offset < end && char.IsWhiteSpace(text[offset])) offset++;
            while (end > offset && char.IsWhiteSpace(text[end - 1])) end--;
            if (offset >= end || text[offset] == '#') return;

            int firstColon = IndexOfChar(text, ':', offset, end);
            if (firstColon < 0) return;
            int secondColon = IndexOfChar(text, ':', firstColon + 1, end);
            if (secondColon < 0) return;

            string actionName = UnescapeToken(text.Substring(offset, firstColon - offset));
            if (string.IsNullOrEmpty(actionName)) return;

            string kindStr = text.Substring(firstColon + 1, secondColon - firstColon - 1);
            string payload = text.Substring(secondColon + 1, end - secondColon - 1);

            if (string.Equals(kindStr, "Axis", StringComparison.OrdinalIgnoreCase))
            {
                ApplyBinding(actionName, InputBinding.Axis(NullIfEmpty(UnescapeToken(payload))), recordAsDefaultIfAbsent: false);
            }
            else if (string.Equals(kindStr, "CompositeAxis", StringComparison.OrdinalIgnoreCase))
            {
                string[] parts = payload.Split(',');
                string negPri = parts.Length > 0 ? NullIfEmpty(UnescapeToken(parts[0])) : null;
                string negSec = parts.Length > 1 ? NullIfEmpty(UnescapeToken(parts[1])) : null;
                string posPri = parts.Length > 2 ? NullIfEmpty(UnescapeToken(parts[2])) : null;
                string posSec = parts.Length > 3 ? NullIfEmpty(UnescapeToken(parts[3])) : null;
                ApplyBinding(actionName, InputBinding.CompositeAxis(negPri, posPri, negSec, posSec), recordAsDefaultIfAbsent: false);
            }
            else if (string.Equals(kindStr, "Button", StringComparison.OrdinalIgnoreCase) ||
                     string.Equals(kindStr, "Key", StringComparison.OrdinalIgnoreCase))
            {
                int comma = payload.IndexOf(',');
                if (comma < 0)
                {
                    ApplyBinding(actionName, InputBinding.Key(NullIfEmpty(UnescapeToken(payload))), recordAsDefaultIfAbsent: false);
                }
                else
                {
                    string pri = NullIfEmpty(UnescapeToken(payload.Substring(0, comma)));
                    string sec = NullIfEmpty(UnescapeToken(payload.Substring(comma + 1)));
                    ApplyBinding(actionName, InputBinding.Key(pri, sec), recordAsDefaultIfAbsent: false);
                }
            }
        }

        private static int IndexOfChar(string s, char ch, int start, int end)
        {
            for (int i = start; i < end; i++)
            {
                if (s[i] == ch) return i;
            }
            return -1;
        }

        private static string NullIfEmpty(string value)
            => string.IsNullOrEmpty(value) ? null : value;

        private static void EscapeToken(StringBuilder sb, string value)
        {
            if (string.IsNullOrEmpty(value)) return;
            for (int i = 0; i < value.Length; i++)
            {
                char c = value[i];
                switch (c)
                {
                    case '%': sb.Append("%25"); break;
                    case '|': sb.Append("%7C"); break;
                    case ':': sb.Append("%3A"); break;
                    case ',': sb.Append("%2C"); break;
                    case '\n': sb.Append("%0A"); break;
                    case '\r': sb.Append("%0D"); break;
                    default: sb.Append(c); break;
                }
            }
        }

        private static string UnescapeToken(string value)
        {
            if (string.IsNullOrEmpty(value) || value.IndexOf('%') < 0) return value;
            var sb = new StringBuilder(value.Length);
            for (int i = 0; i < value.Length; i++)
            {
                if (value[i] == '%' && i + 2 < value.Length)
                {
                    int hi = HexVal(value[i + 1]);
                    int lo = HexVal(value[i + 2]);
                    if (hi >= 0 && lo >= 0)
                    {
                        sb.Append((char)((hi << 4) | lo));
                        i += 2;
                        continue;
                    }
                }
                sb.Append(value[i]);
            }
            return sb.ToString();
        }

        private static int HexVal(char c)
        {
            if (c >= '0' && c <= '9') return c - '0';
            if (c >= 'A' && c <= 'F') return c - 'A' + 10;
            if (c >= 'a' && c <= 'f') return c - 'a' + 10;
            return -1;
        }
    }
}
