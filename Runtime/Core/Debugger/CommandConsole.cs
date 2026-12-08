//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using EjoyFramework.Core.Input;

namespace EjoyFramework.Core.Debugger
{
    /// <summary>
    /// 运行时命令控制台（对齐 UI04 / IN02）：
    /// 支持引号分词、<c>;</c> 串联、<c>wait &lt;frames&gt;</c> 帧延迟队列、<c>exec &lt;cfg&gt;</c>、
    /// <c>saveconfig</c>/<c>loadconfig</c>、启动参数 <c>+cmd</c>/<c>-var val</c>、历史上下翻阅、
    /// Tab 前缀自动补全，以及激活时联动 <see cref="IInputManager"/> 压入 <see cref="InputContext.UI"/> 阻断角色输入。
    /// </summary>
    public sealed class CommandConsole
    {
        private const int MaxExecDepth = 8;

        private sealed class CommandEntry
        {
            public string Name;
            public Func<string[], string> Handler;
            public string Help;
        }

        private readonly Dictionary<string, CommandEntry> m_Commands = new Dictionary<string, CommandEntry>(StringComparer.OrdinalIgnoreCase);
        private readonly List<string> m_PendingQueue = new List<string>();
        private readonly List<string> m_History = new List<string>();
        private readonly List<string> m_SegmentScratch = new List<string>();
        private readonly List<string> m_TokenScratch = new List<string>();

        private IInputManager m_InputManager;
        private bool m_IsOpen;
        private bool m_PushedInputContext;
        private int m_WaitFrames;
        private int m_ExecDepth;
        private int m_HistoryCursor = -1;
        private readonly int m_MaxHistory;

        public ConfigVarRegistry ConfigVars { get; }
        public string ConfigDirectory { get; set; } = string.Empty;
        public string DefaultConfigFileName { get; set; } = "settings.cfg";
        public bool CheatsEnabled { get; set; } = true;
        public int PendingCommandCount => m_PendingQueue.Count;
        public IReadOnlyList<string> History => m_History;

        public event Action<string> OutputWritten;

        public bool IsOpen
        {
            get => m_IsOpen;
            set
            {
                if (m_IsOpen == value) return;
                m_IsOpen = value;
                SyncInputContext();
            }
        }

        public CommandConsole(ConfigVarRegistry configVars = null, int maxHistory = 64)
        {
            ConfigVars = configVars ?? new ConfigVarRegistry();
            m_MaxHistory = Math.Max(8, maxHistory);
            RegisterBuiltInCommands();
        }

        public void BindInputManager(IInputManager inputManager)
        {
            if (ReferenceEquals(m_InputManager, inputManager)) return;
            ReleaseInputContextIfPushed();
            m_InputManager = inputManager;
            SyncInputContext();
        }

        public void Shutdown()
        {
            m_IsOpen = false;
            ReleaseInputContextIfPushed();
            m_PendingQueue.Clear();
            m_WaitFrames = 0;
        }

        public void RegisterCommand(string name, Func<string[], string> handler, string help = "")
        {
            if (string.IsNullOrEmpty(name)) throw new FrameworkException("Command name is invalid.");
            if (handler == null) throw new FrameworkException("Command handler is invalid.");
            m_Commands[name] = new CommandEntry
            {
                Name = name,
                Handler = handler,
                Help = help ?? string.Empty,
            };
        }

        public bool UnregisterCommand(string name)
        {
            return !string.IsNullOrEmpty(name) && m_Commands.Remove(name);
        }

        public IReadOnlyList<string> GetCommandNames()
        {
            var names = new List<string>(m_Commands.Count);
            foreach (var kv in m_Commands) names.Add(kv.Value.Name);
            names.Sort(StringComparer.OrdinalIgnoreCase);
            return names;
        }

        public string GetCommandHelp(string name)
        {
            return !string.IsNullOrEmpty(name) && m_Commands.TryGetValue(name, out var e) ? e.Help : null;
        }

        /// <summary>
        /// 提交交互式输入（写入历史记录并执行）。
        /// </summary>
        public string SubmitInteractive(string commandLine)
        {
            if (!string.IsNullOrWhiteSpace(commandLine))
            {
                string trimmed = commandLine.Trim();
                if (m_History.Count == 0 || !string.Equals(m_History[m_History.Count - 1], trimmed, StringComparison.Ordinal))
                {
                    if (m_History.Count >= m_MaxHistory) m_History.RemoveAt(0);
                    m_History.Add(trimmed);
                }
                m_HistoryCursor = m_History.Count;
            }
            return ExecuteCommand(commandLine);
        }

        public string NavigateHistoryUp()
        {
            if (m_History.Count == 0) return string.Empty;
            if (m_HistoryCursor < 0 || m_HistoryCursor > m_History.Count)
            {
                m_HistoryCursor = m_History.Count;
            }
            if (m_HistoryCursor > 0) m_HistoryCursor--;
            return m_History[m_HistoryCursor];
        }

        public string NavigateHistoryDown()
        {
            if (m_History.Count == 0) return string.Empty;
            if (m_HistoryCursor < m_History.Count - 1)
            {
                m_HistoryCursor++;
                return m_History[m_HistoryCursor];
            }
            m_HistoryCursor = m_History.Count;
            return string.Empty;
        }

        /// <summary>
        /// 前缀 Tab 自动补全（同时匹配已注册命令与 ConfigVar）。
        /// 唯一命中时自动补全末尾空格；多项命中时补全最长公共前缀并返回候选列表。
        /// </summary>
        public string CompleteInput(string currentInput, out IReadOnlyList<string> matches)
        {
            string prefix = (currentInput ?? string.Empty).TrimStart();
            // 若已包含空白参数部分，不再补全首词
            for (int i = 0; i < prefix.Length; i++)
            {
                if (char.IsWhiteSpace(prefix[i]))
                {
                    matches = Array.Empty<string>();
                    return currentInput ?? string.Empty;
                }
            }

            var found = new List<string>();
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);

            foreach (var kv in m_Commands)
            {
                if (kv.Value.Name.StartsWith(prefix, StringComparison.OrdinalIgnoreCase) && seen.Add(kv.Value.Name))
                {
                    found.Add(kv.Value.Name);
                }
            }
            var vars = ConfigVars.GetAll();
            for (int i = 0; i < vars.Count; i++)
            {
                if (vars[i].Name.StartsWith(prefix, StringComparison.OrdinalIgnoreCase) && seen.Add(vars[i].Name))
                {
                    found.Add(vars[i].Name);
                }
            }

            found.Sort(StringComparer.OrdinalIgnoreCase);
            matches = found;

            if (found.Count == 0) return currentInput ?? string.Empty;
            if (found.Count == 1) return found[0] + " ";

            string common = found[0];
            for (int i = 1; i < found.Count && common.Length > 0; i++)
            {
                string other = found[i];
                int maxLen = Math.Min(common.Length, other.Length);
                int len = 0;
                while (len < maxLen && char.ToLowerInvariant(common[len]) == char.ToLowerInvariant(other[len]))
                {
                    len++;
                }
                common = common.Substring(0, len);
            }
            return common.Length > prefix.Length ? common : prefix;
        }

        /// <summary>
        /// 解析启动命令行参数：<c>-varName value</c> 覆盖 ConfigVar，<c>+cmd args...</c> 入队执行命令。
        /// </summary>
        public void ApplyCommandLineArgs(IReadOnlyList<string> args)
        {
            if (args == null || args.Count == 0) return;

            int i = 0;
            while (i < args.Count)
            {
                string token = args[i];
                if (string.IsNullOrWhiteSpace(token)) { i++; continue; }

                if (token.Length > 1 && token[0] == '+')
                {
                    var sb = new StringBuilder(token.Substring(1));
                    i++;
                    while (i < args.Count && !StartsOption(args[i]))
                    {
                        sb.Append(' ').Append(QuoteIfNeeded(args[i]));
                        i++;
                    }
                    m_PendingQueue.Add(sb.ToString());
                    continue;
                }

                if (token.Length > 1 && token[0] == '-' && token[1] != '-')
                {
                    string varName = token.Substring(1);
                    if (ConfigVarRegistry.IsValidVarName(varName)
                        && i + 1 < args.Count
                        && !StartsOption(args[i + 1]))
                    {
                        ConfigVars.SetStartupOverride(varName, args[i + 1]);
                        i += 2;
                        continue;
                    }
                }

                i++;
            }

            DrainPendingUntilWait();
        }

        /// <summary>
        /// 执行一行（或多段 <c>;</c> 串联）命令。若遇到 <c>wait N</c>，后续串联段自动转入帧延迟队列。
        /// </summary>
        public string ExecuteCommand(string commandLine)
        {
            if (string.IsNullOrWhiteSpace(commandLine)) return string.Empty;

            var segments = new List<string>();
            SplitChainedCommands(commandLine, segments);
            if (segments.Count == 0) return string.Empty;

            var outputs = new StringBuilder();
            for (int i = 0; i < segments.Count; i++)
            {
                if (m_WaitFrames > 0)
                {
                    // 当前已进入帧等待：把剩余串联命令按序压入挂起队列头部（保持在已有后续队列之前）
                    int insertPos = 0;
                    for (int rest = i; rest < segments.Count; rest++)
                    {
                        m_PendingQueue.Insert(insertPos++, segments[rest]);
                    }
                    break;
                }

                string singleOut = ExecuteSingleSegment(segments[i]);
                if (!string.IsNullOrEmpty(singleOut))
                {
                    if (outputs.Length > 0) outputs.Append('\n');
                    outputs.Append(singleOut);
                }
            }

            if (m_WaitFrames == 0 && m_PendingQueue.Count > 0)
            {
                string queuedOut = DrainPendingUntilWait();
                if (!string.IsNullOrEmpty(queuedOut))
                {
                    if (outputs.Length > 0) outputs.Append('\n');
                    outputs.Append(queuedOut);
                }
            }

            string finalResult = outputs.ToString();
            if (!string.IsNullOrEmpty(finalResult))
            {
                OutputWritten?.Invoke(finalResult);
            }
            return finalResult;
        }

        /// <summary>
        /// 每帧驱动延迟命令队列（<c>wait &lt;frames&gt;</c> 倒计时结束后继续执行后续命令）。
        /// </summary>
        public void TickFrame()
        {
            if (m_WaitFrames > 0)
            {
                m_WaitFrames--;
                if (m_WaitFrames > 0) return;
            }

            if (m_PendingQueue.Count == 0) return;
            string result = DrainPendingUntilWait();
            if (!string.IsNullOrEmpty(result))
            {
                OutputWritten?.Invoke(result);
            }
        }

        public string ExecuteConfigText(string cfgContent)
        {
            if (string.IsNullOrWhiteSpace(cfgContent)) return string.Empty;

            var lines = new List<string>();
            using (var reader = new StringReader(cfgContent))
            {
                string line;
                while ((line = reader.ReadLine()) != null)
                {
                    string trimmed = line.Trim();
                    if (trimmed.Length == 0 || trimmed.StartsWith("#", StringComparison.Ordinal) || trimmed.StartsWith("//", StringComparison.Ordinal))
                        continue;
                    SplitChainedCommands(trimmed, lines);
                }
            }

            for (int i = 0; i < lines.Count; i++)
            {
                m_PendingQueue.Insert(i, lines[i]);
            }

            return m_WaitFrames == 0 ? DrainPendingUntilWait() : string.Empty;
        }

        private string DrainPendingUntilWait()
        {
            var sb = new StringBuilder();
            while (m_PendingQueue.Count > 0 && m_WaitFrames == 0)
            {
                string next = m_PendingQueue[0];
                m_PendingQueue.RemoveAt(0);
                string res = ExecuteSingleSegment(next);
                if (!string.IsNullOrEmpty(res))
                {
                    if (sb.Length > 0) sb.Append('\n');
                    sb.Append(res);
                }
            }
            return sb.ToString();
        }

        private string ExecuteSingleSegment(string segment)
        {
            m_TokenScratch.Clear();
            Tokenize(segment, m_TokenScratch);
            if (m_TokenScratch.Count == 0) return string.Empty;

            string name = m_TokenScratch[0];
            string[] args = m_TokenScratch.Count > 1 ? new string[m_TokenScratch.Count - 1] : Array.Empty<string>();
            for (int i = 1; i < m_TokenScratch.Count; i++) args[i - 1] = m_TokenScratch[i];

            if (m_Commands.TryGetValue(name, out var cmd))
            {
                try
                {
                    return cmd.Handler(args) ?? string.Empty;
                }
                catch (Exception ex)
                {
                    FrameworkLog.Error("GM command '{0}' threw: {1}", name, ex);
                    return Utility.Text.Format("Command '{0}' error: {1}", name, ex.Message);
                }
            }

            if (ConfigVars.TryGet(name, out var cvar))
            {
                if (args.Length == 0)
                {
                    return Utility.Text.Format("{0} = \"{1}\" (default: \"{2}\")", cvar.Name, cvar.Value, cvar.DefaultValue);
                }
                if ((cvar.Flags & ConfigVarFlags.ReadOnly) != 0)
                {
                    return Utility.Text.Format("ConfigVar '{0}' is read-only.", cvar.Name);
                }
                if ((cvar.Flags & ConfigVarFlags.Cheat) != 0 && !CheatsEnabled)
                {
                    return Utility.Text.Format("ConfigVar '{0}' requires cheats enabled.", cvar.Name);
                }
                string joined = args.Length == 1 ? args[0] : string.Join(" ", args);
                cvar.Value = joined;
                return Utility.Text.Format("{0} = \"{1}\"", cvar.Name, cvar.Value);
            }

            return Utility.Text.Format("Unknown command: '{0}'. Type 'help' for the list.", name);
        }

        private void RegisterBuiltInCommands()
        {
            RegisterCommand("help", args =>
            {
                if (args.Length > 0)
                {
                    string h = GetCommandHelp(args[0]);
                    if (h != null) return args[0] + ": " + h;
                    if (ConfigVars.TryGet(args[0], out var cv))
                        return Utility.Text.Format("{0} ({1}, default \"{2}\"): {3}", cv.Name, cv.Type, cv.DefaultValue, cv.Description);
                    return Utility.Text.Format("No such command: '{0}'.", args[0]);
                }
                var names = GetCommandNames();
                var sb = new StringBuilder("Commands (" + names.Count + "): ");
                for (int i = 0; i < names.Count; i++)
                {
                    if (i > 0) sb.Append(", ");
                    sb.Append(names[i]);
                }
                return sb.ToString();
            }, "help [command] — 列出所有命令，或显示某命令/变量的帮助。");

            RegisterCommand("echo", args => string.Join(" ", args), "echo <text...> — 原样返回参数。");

            RegisterCommand("vars", args =>
            {
                string filter = args.Length > 0 ? args[0] : string.Empty;
                var all = ConfigVars.GetAll();
                var sb = new StringBuilder();
                int count = 0;
                for (int i = 0; i < all.Count; i++)
                {
                    var v = all[i];
                    if (!string.IsNullOrEmpty(filter) && !v.Name.StartsWith(filter, StringComparison.OrdinalIgnoreCase))
                        continue;
                    if (count > 0) sb.Append('\n');
                    sb.Append(v.Name).Append(" = \"").Append(v.Value).Append('"');
                    count++;
                }
                return count == 0 ? "No matching ConfigVars." : sb.ToString();
            }, "vars [prefix] — 列出已注册的 ConfigVar。");

            RegisterCommand("resetvars", _ =>
            {
                ConfigVars.ResetAllToDefault();
                return "All ConfigVars reset to defaults.";
            }, "resetvars — 将全部 ConfigVar 恢复为默认值。");

            RegisterCommand("wait", args =>
            {
                int frames = 1;
                if (args.Length > 0 && int.TryParse(args[0], NumberStyles.Integer, CultureInfo.InvariantCulture, out int parsed))
                {
                    frames = Math.Max(0, parsed);
                }
                m_WaitFrames += frames;
                return string.Empty;
            }, "wait [frames] — 暂停命令队列指定帧数（默认 1 帧）。");

            RegisterCommand("exec", args =>
            {
                if (args.Length == 0 || string.IsNullOrWhiteSpace(args[0]))
                    return "Usage: exec <filename>";
                if (m_ExecDepth >= MaxExecDepth)
                    return "Exec recursion limit exceeded.";

                if (!TryResolveConfigPath(args[0], out string path, out string pathErr))
                    return pathErr;
                if (!File.Exists(path))
                    return Utility.Text.Format("Config file not found: '{0}'.", path);

                m_ExecDepth++;
                try
                {
                    string text = File.ReadAllText(path, Encoding.UTF8);
                    return ExecuteConfigText(text);
                }
                finally
                {
                    m_ExecDepth--;
                }
            }, "exec <filename> — 执行指定 .cfg 配置文件中的命令。");

            RegisterCommand("saveconfig", args =>
            {
                string fileName = args.Length > 0 && !string.IsNullOrWhiteSpace(args[0]) ? args[0] : DefaultConfigFileName;
                if (!TryResolveConfigPath(fileName, out string path, out string pathErr))
                    return pathErr;
                ConfigVars.SaveToFile(path, onlyIfDirty: false);
                return "Saved config: " + path;
            }, "saveconfig [filename] — 将标记 Save 的 ConfigVar 持久化到 .cfg。");

            RegisterCommand("loadconfig", args =>
            {
                string fileName = args.Length > 0 && !string.IsNullOrWhiteSpace(args[0]) ? args[0] : DefaultConfigFileName;
                if (!TryResolveConfigPath(fileName, out string path, out string pathErr))
                    return pathErr;
                if (!File.Exists(path))
                    return Utility.Text.Format("Config file not found: '{0}'.", path);
                string text = File.ReadAllText(path, Encoding.UTF8);
                string res = ExecuteConfigText(text);
                ConfigVars.ClearSaveDirtyFlag();
                return string.IsNullOrEmpty(res) ? ("Loaded config: " + path) : res;
            }, "loadconfig [filename] — 加载并应用 .cfg 配置文件。");
        }

        private bool TryResolveConfigPath(string fileName, out string resolvedPath, out string errorMessage)
        {
            resolvedPath = null;
            errorMessage = null;
            if (string.IsNullOrWhiteSpace(fileName))
            {
                errorMessage = "Config filename is empty.";
                return false;
            }

            if (string.IsNullOrEmpty(ConfigDirectory))
            {
                resolvedPath = fileName;
                return true;
            }

            if (!Utility.Path.IsSafeRelativePath(fileName))
            {
                errorMessage = Utility.Text.Format("Unsafe config path rejected: '{0}'.", fileName);
                return false;
            }

            string combined = Path.Combine(ConfigDirectory, fileName);
            if (!Utility.Path.IsContainedIn(ConfigDirectory, combined))
            {
                errorMessage = Utility.Text.Format("Config path escapes ConfigDirectory: '{0}'.", fileName);
                return false;
            }

            resolvedPath = combined;
            return true;
        }

        private void SyncInputContext()
        {
            if (m_IsOpen && !m_PushedInputContext && m_InputManager != null)
            {
                m_InputManager.PushContext(InputContext.UI);
                m_PushedInputContext = true;
            }
            else if (!m_IsOpen)
            {
                ReleaseInputContextIfPushed();
            }
        }

        private void ReleaseInputContextIfPushed()
        {
            if (!m_PushedInputContext) return;
            m_PushedInputContext = false;
            m_InputManager?.PopContext();
        }

        public static void SplitChainedCommands(string line, List<string> output)
        {
            if (output == null) throw new ArgumentNullException(nameof(output));
            if (string.IsNullOrWhiteSpace(line)) return;

            bool inQuotes = false;
            int start = 0;
            bool seenSegmentTokenChar = false;
            for (int i = 0; i < line.Length; i++)
            {
                char c = line[i];
                if (c == '\\' && inQuotes && i + 1 < line.Length)
                {
                    i++;
                    continue;
                }
                if (c == '"')
                {
                    inQuotes = !inQuotes;
                    seenSegmentTokenChar = true;
                    continue;
                }
                if (!inQuotes)
                {
                    bool atTokenBoundary = i == start || char.IsWhiteSpace(line[i - 1]);
                    bool isLineHashComment = !seenSegmentTokenChar && c == '#';
                    bool isSlashComment = atTokenBoundary && c == '/' && i + 1 < line.Length && line[i + 1] == '/';
                    if (isLineHashComment || isSlashComment)
                    {
                        string beforeComment = line.Substring(start, i - start).Trim();
                        if (beforeComment.Length > 0) output.Add(beforeComment);
                        return;
                    }
                    if (c == ';')
                    {
                        string seg = line.Substring(start, i - start).Trim();
                        if (seg.Length > 0) output.Add(seg);
                        start = i + 1;
                        seenSegmentTokenChar = false;
                        continue;
                    }
                    if (!char.IsWhiteSpace(c))
                    {
                        seenSegmentTokenChar = true;
                    }
                }
            }

            if (start < line.Length)
            {
                string tail = line.Substring(start).Trim();
                if (tail.Length > 0) output.Add(tail);
            }
        }

        public static void Tokenize(string segment, List<string> tokens)
        {
            if (tokens == null) throw new ArgumentNullException(nameof(tokens));
            if (string.IsNullOrWhiteSpace(segment)) return;

            int i = 0;
            var sb = new StringBuilder();
            while (i < segment.Length)
            {
                while (i < segment.Length && char.IsWhiteSpace(segment[i])) i++;
                if (i >= segment.Length) break;

                sb.Clear();
                if (segment[i] == '"')
                {
                    i++; // skip opening quote
                    while (i < segment.Length)
                    {
                        char c = segment[i++];
                        if (c == '\\' && i < segment.Length)
                        {
                            char esc = segment[i++];
                            switch (esc)
                            {
                                case 'n': sb.Append('\n'); break;
                                case 't': sb.Append('\t'); break;
                                default: sb.Append(esc); break;
                            }
                            continue;
                        }
                        if (c == '"') break;
                        sb.Append(c);
                    }
                    tokens.Add(sb.ToString());
                }
                else
                {
                    while (i < segment.Length && !char.IsWhiteSpace(segment[i]))
                    {
                        sb.Append(segment[i++]);
                    }
                    tokens.Add(sb.ToString());
                }
            }
        }

        private static bool StartsOption(string arg)
        {
            return !string.IsNullOrEmpty(arg) && (arg[0] == '+' || (arg[0] == '-' && arg.Length > 1 && !char.IsDigit(arg[1])));
        }

        private static string QuoteIfNeeded(string arg)
        {
            if (string.IsNullOrEmpty(arg)) return "\"\"";
            for (int i = 0; i < arg.Length; i++)
            {
                if (char.IsWhiteSpace(arg[i]) || arg[i] == ';' || arg[i] == '"')
                {
                    return "\"" + arg.Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";
                }
            }
            return arg;
        }
    }
}
