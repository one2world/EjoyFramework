//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;

namespace EjoyFramework.Core.Input
{
    /// <summary>
    /// 输入管理器：把按键 / 轴抽象为业务命名（"MoveX" "Jump"），业务不直接耦合 Unity Input System。
    ///
    /// 用法：
    /// <code>
    /// input.SetBinding("Jump", InputBinding.Key("Space"));
    /// input.SetBinding("MoveX", InputBinding.CompositeAxis("A", "D", "LeftArrow", "RightArrow"));
    /// input.PushContext(InputContext.Game);
    /// if (input.GetButtonDown("Jump")) ...
    /// </code>
    /// </summary>
    public interface IInputManager
    {
        /// <summary>注入底层 Input 后端（Unity InputSystem 等）。</summary>
        void SetHelper(IInputHelper helper);

        /// <summary>注册或更新一个按键绑定（首次注册时自动记录为默认绑定，除非已显式调用 SetDefaultBinding）。
        /// 注意：会覆盖当前绑定。若玩家改键配置可能先于默认键加载，请改用 <see cref="SetDefaultBinding"/>。</summary>
        void SetBinding(string actionName, InputBinding binding);

        /// <summary>显式注册默认绑定；当 <paramref name="applyIfUnbound"/> 为 true 且当前未绑定时同步写入当前绑定。
        /// 推荐的启动顺序无关写法：玩法模块用本方法注册默认键，<see cref="ImportBindingsText"/> 导入的玩家配置不会被覆盖。</summary>
        void SetDefaultBinding(string actionName, InputBinding defaultBinding, bool applyIfUnbound = true);

        /// <summary>获取绑定（业务侧重映射 UI 用）。</summary>
        InputBinding GetBinding(string actionName);

        /// <summary>获取所有已注册动作绑定的只读视图（修改请走 SetBinding）。</summary>
        IReadOnlyDictionary<string, InputBinding> GetAllBindings();

        /// <summary>将单个动作恢复为默认绑定。</summary>
        bool ResetBinding(string actionName);

        /// <summary>将所有已记录默认值的动作恢复为默认绑定。</summary>
        void ResetToDefaults();

        /// <summary>清空所有绑定与默认值记录。</summary>
        void ClearBindings();

        /// <summary>
        /// 在改键监听状态下捕获当前帧新按下的规范化键名（如 "W", "LeftShift", "Mouse0", "Escape"）。
        /// 不受 <see cref="CurrentContext"/> 限制，可在 <see cref="InputContext.Menu"/> / <see cref="InputContext.UI"/> 下调用。
        /// </summary>
        bool TryCaptureTriggeredKey(out string keyName);

        /// <summary>
        /// 检测 <paramref name="keyName"/> 是否已被其他动作占用（大小写不敏感；忽略 <paramref name="ignoreActionName"/>）。
        /// </summary>
        bool TryFindConflict(string keyName, string ignoreActionName, out string conflictingActionName);

        /// <summary>
        /// 导出当前所有绑定为零反射确定性文本（单行无引号格式，可直接写入 <c>user.cfg</c> ConfigVar 或 <c>ISettingManager</c>）。
        /// </summary>
        string ExportBindingsText();

        /// <summary>
        /// 从 <see cref="ExportBindingsText"/> 导出的文本（兼容单行 <c>|</c> 分隔或多行换行分隔）恢复按键绑定。
        /// 导入的是玩家当前绑定，不会被记录为默认值。
        /// </summary>
        void ImportBindingsText(string text);

        /// <summary>当前 input context（栈式：UI 模式 push 后 game 操作不再生效）。</summary>
        InputContext CurrentContext { get; }

        /// <summary>压入 context。</summary>
        void PushContext(InputContext context);

        /// <summary>弹出 context（栈空时不动）。</summary>
        void PopContext();

        // 查询 API（仅 Game context 下生效；其他 context 全部返回 false/0）

        float GetAxis(string actionName);
        bool GetButton(string actionName);
        bool GetButtonDown(string actionName);
        bool GetButtonUp(string actionName);

        /// <summary>Current primary pointer in screen pixels; suppressed outside Game context.
        /// Returns false for helpers without pointer support. Coordinates are zero on failure.</summary>
        bool TryGetPointerPosition(out float x, out float y);

        // 通用指针

        bool IsTouchSupported { get; }
    }

    /// <summary>底层 Input 后端（Unity InputSystem 适配点）。</summary>
    public interface IInputHelper
    {
        bool IsTouchSupported { get; }
        bool GetKey(string keyName);
        bool GetKeyDown(string keyName);
        bool GetKeyUp(string keyName);
        float GetAxisRaw(string axisName);
    }

    /// <summary>Optional pointer backend capability; existing keyboard-only helpers remain valid.</summary>
    public interface IPointerInputHelper
    {
        bool TryGetPointerPosition(out float x, out float y);
    }

    /// <summary>
    /// 可选交互式改键捕获能力：在 UI/Menu 改键弹窗激活时返回当前帧新触发的规范化按键或鼠标按钮名称。
    /// </summary>
    public interface IRebindableInputHelper
    {
        bool TryCaptureTriggeredKey(out string keyName);
    }

    /// <summary>输入上下文：Game / UI / Menu 互斥栈式。</summary>
    public enum InputContext
    {
        /// <summary>正常游戏内输入。</summary>
        Game,
        /// <summary>UI 优先（如打开菜单时禁用 game 输入）。</summary>
        UI,
        /// <summary>过场动画 / 加载时全部禁用。</summary>
        Cutscene,
        /// <summary>暂停 / 菜单。</summary>
        Menu,
    }

    /// <summary>输入绑定：可重映射的按键、原生轴或四键复合方向轴。</summary>
    [Serializable]
    public sealed class InputBinding
    {
        public BindingKind Kind;
        public string Primary;              // key name / axis name
        public string Secondary;            // alt key (optional)
        public string NegativePrimary;      // composite axis -1 primary key
        public string NegativeSecondary;    // composite axis -1 alt key (optional)
        public string PositivePrimary;      // composite axis +1 primary key
        public string PositiveSecondary;    // composite axis +1 alt key (optional)

        public static InputBinding Key(string key, string altKey = null)
            => new InputBinding { Kind = BindingKind.Button, Primary = key, Secondary = altKey };

        public static InputBinding Axis(string axisName)
            => new InputBinding { Kind = BindingKind.Axis, Primary = axisName };

        public static InputBinding CompositeAxis(
            string negativePrimary,
            string positivePrimary,
            string negativeSecondary = null,
            string positiveSecondary = null)
            => new InputBinding
            {
                Kind = BindingKind.CompositeAxis,
                NegativePrimary = negativePrimary,
                PositivePrimary = positivePrimary,
                NegativeSecondary = negativeSecondary,
                PositiveSecondary = positiveSecondary,
            };

        public InputBinding Clone()
            => new InputBinding
            {
                Kind = Kind,
                Primary = Primary,
                Secondary = Secondary,
                NegativePrimary = NegativePrimary,
                NegativeSecondary = NegativeSecondary,
                PositivePrimary = PositivePrimary,
                PositiveSecondary = PositiveSecondary,
            };

        /// <summary>检查当前绑定是否占用了指定按键（大小写不敏感；原生 Axis 不视为按键占用）。</summary>
        public bool ContainsKey(string keyName)
        {
            if (string.IsNullOrEmpty(keyName)) return false;
            switch (Kind)
            {
                case BindingKind.Button:
                    return KeyEquals(Primary, keyName) || KeyEquals(Secondary, keyName);
                case BindingKind.CompositeAxis:
                    return KeyEquals(NegativePrimary, keyName)
                        || KeyEquals(NegativeSecondary, keyName)
                        || KeyEquals(PositivePrimary, keyName)
                        || KeyEquals(PositiveSecondary, keyName);
                default:
                    return false;
            }
        }

        private static bool KeyEquals(string a, string b)
            => !string.IsNullOrEmpty(a) && string.Equals(a, b, StringComparison.OrdinalIgnoreCase);
    }

    public enum BindingKind
    {
        Button = 0,
        Axis = 1,
        CompositeAxis = 2,
    }
}
