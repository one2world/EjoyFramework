//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.Core.Input;

namespace EjoyFramework.Core.Debugger
{
    internal sealed class DebuggerManager : FrameworkModule, IDebuggerManager
    {
        private readonly Dictionary<string, IDebuggerWindow> m_Windows = new Dictionary<string, IDebuggerWindow>(StringComparer.Ordinal);
        private readonly ConfigVarRegistry m_ConfigVars = new ConfigVarRegistry();
        private readonly CommandConsole m_Console;
        private bool m_Active;

        public DebuggerManager()
        {
            m_Console = new CommandConsole(m_ConfigVars);
        }

        public ConfigVarRegistry ConfigVars => m_ConfigVars;
        public CommandConsole Console => m_Console;

        // Priority 0：调试模块，独立于业务依赖图。
        public override int Priority => 0;

        public override void Update(float elapseSeconds, float realElapseSeconds)
        {
            // 始终推进 wait 延迟命令队列（即使调试窗口处于收起状态）
            m_Console.TickFrame();

            if (!m_Active) return;
            foreach (var kv in m_Windows)
            {
                try { kv.Value.OnUpdate(elapseSeconds, realElapseSeconds); }
                catch (Exception e) { FrameworkLog.Error("Debugger window '{0}' OnUpdate: {1}", kv.Key, e); }
            }
        }

        public override void Shutdown()
        {
            m_Active = false;
            m_Console.Shutdown();
            foreach (var kv in m_Windows)
            {
                try { kv.Value.Shutdown(); }
                catch (Exception e) { FrameworkLog.Error("Debugger window '{0}' Shutdown: {1}", kv.Key, e); }
            }
            m_Windows.Clear();
        }

        public bool ActiveWindow
        {
            get => m_Active;
            set
            {
                if (m_Active == value) return;
                m_Active = value;
                if (value && Framework.HasModule<IInputManager>())
                {
                    m_Console.BindInputManager(Framework.GetModule<IInputManager>());
                }
                m_Console.IsOpen = value;
            }
        }

        public void RegisterDebuggerWindow(string path, IDebuggerWindow w)
        {
            Framework.EnsureMainThread(nameof(RegisterDebuggerWindow));
            if (string.IsNullOrEmpty(path)) throw new FrameworkException("Path is invalid.");
            if (w == null) throw new FrameworkException("Debugger window is invalid.");
            if (m_Windows.ContainsKey(path)) throw new FrameworkException(Utility.Text.Format("Debugger window '{0}' already exists.", path));
            m_Windows.Add(path, w);
        }

        public void UnregisterDebuggerWindow(string path)
        {
            Framework.EnsureMainThread(nameof(UnregisterDebuggerWindow));
            if (m_Windows.TryGetValue(path, out var w))
            {
                try { w.Shutdown(); } catch (Exception e) { FrameworkLog.Error("Debugger window '{0}' Shutdown: {1}", path, e); }
                m_Windows.Remove(path);
            }
        }

        public IDebuggerWindow GetDebuggerWindow(string path)
        {
            return path != null && m_Windows.TryGetValue(path, out var w) ? w : null;
        }

        // ===== GM / 控制台命令转发 =====

        public void RegisterCommand(string name, Func<string[], string> handler, string help = "")
        {
            Framework.EnsureMainThread(nameof(RegisterCommand));
            m_Console.RegisterCommand(name, handler, help);
        }

        public bool UnregisterCommand(string name)
        {
            Framework.EnsureMainThread(nameof(UnregisterCommand));
            return m_Console.UnregisterCommand(name);
        }

        public string ExecuteCommand(string commandLine)
        {
            Framework.EnsureMainThread(nameof(ExecuteCommand));
            return m_Console.ExecuteCommand(commandLine);
        }

        public IReadOnlyList<string> GetCommandNames() => m_Console.GetCommandNames();

        public string GetCommandHelp(string name) => m_Console.GetCommandHelp(name);
    }
}
