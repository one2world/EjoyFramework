//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using NUnit.Framework;
using EjoyFramework.Core;
using EjoyFramework.Core.Debugger;

namespace EjoyFramework.Tests
{
    /// <summary>
    /// GM 命令台（DebuggerManager 命令注册/执行）测试。
    /// </summary>
    public class GmConsoleTests
    {
        private DebuggerManager NewManager()
        {
            Framework.MarkMainThread();
            return new DebuggerManager();
        }

        [Test]
        public void Execute_RegisteredCommand_ReturnsHandlerOutput()
        {
            var dm = NewManager();
            dm.RegisterCommand("add", args => (int.Parse(args[0]) + int.Parse(args[1])).ToString());
            Assert.AreEqual("7", dm.ExecuteCommand("add 3 4"));
        }

        [Test]
        public void Execute_MultiArg_ParsedAndNameExcluded()
        {
            var dm = NewManager();
            string[] captured = null;
            dm.RegisterCommand("cap", args => { captured = args; return ""; });
            dm.ExecuteCommand("cap  a   b\tc");   // 多空白折叠
            Assert.AreEqual(new[] { "a", "b", "c" }, captured);
        }

        [Test]
        public void Execute_NoArgs_PassesEmptyArray()
        {
            var dm = NewManager();
            int len = -1;
            dm.RegisterCommand("noargs", args => { len = args.Length; return ""; });
            dm.ExecuteCommand("noargs");
            Assert.AreEqual(0, len);
        }

        [Test]
        public void Execute_UnknownCommand_ReturnsError_NoThrow()
        {
            var dm = NewManager();
            string r = dm.ExecuteCommand("nope x");
            StringAssert.Contains("Unknown command", r);
        }

        [Test]
        public void Execute_HandlerThrows_ReturnsError_DoesNotPropagate()
        {
            var dm = NewManager();
            dm.RegisterCommand("boom", args => throw new System.InvalidOperationException("kaboom"));
            string r = dm.ExecuteCommand("boom");
            StringAssert.Contains("kaboom", r);
        }

        [Test]
        public void Execute_EmptyOrWhitespace_ReturnsEmpty()
        {
            var dm = NewManager();
            Assert.AreEqual("", dm.ExecuteCommand(""));
            Assert.AreEqual("", dm.ExecuteCommand("   "));
            Assert.AreEqual("", dm.ExecuteCommand(null));
        }

        [Test]
        public void Command_CaseInsensitive()
        {
            var dm = NewManager();
            dm.RegisterCommand("Foo", args => "ok");
            Assert.AreEqual("ok", dm.ExecuteCommand("foo"));
            Assert.AreEqual("ok", dm.ExecuteCommand("FOO"));
        }

        [Test]
        public void BuiltIns_HelpAndEcho()
        {
            var dm = NewManager();
            StringAssert.Contains("hello world", dm.ExecuteCommand("echo hello world"));
            StringAssert.Contains("help", dm.ExecuteCommand("help"));   // help lists itself
            StringAssert.Contains("echo", dm.ExecuteCommand("help echo"));
        }

        [Test]
        public void Unregister_RemovesCommand()
        {
            var dm = NewManager();
            dm.RegisterCommand("temp", args => "x");
            Assert.IsTrue(dm.UnregisterCommand("temp"));
            Assert.IsFalse(dm.UnregisterCommand("temp"));
            StringAssert.Contains("Unknown command", dm.ExecuteCommand("temp"));
        }

        [Test]
        public void Register_DuplicateName_Overwrites()
        {
            var dm = NewManager();
            dm.RegisterCommand("c", args => "first");
            dm.RegisterCommand("c", args => "second");
            Assert.AreEqual("second", dm.ExecuteCommand("c"));
        }

        [Test]
        public void GetCommandNames_IncludesBuiltInsAndCustom_Sorted()
        {
            var dm = NewManager();
            dm.RegisterCommand("zzz", args => "");
            var names = dm.GetCommandNames();
            CollectionAssert.Contains((System.Collections.IEnumerable)names, "echo");
            CollectionAssert.Contains((System.Collections.IEnumerable)names, "help");
            CollectionAssert.Contains((System.Collections.IEnumerable)names, "zzz");
        }

        [Test]
        public void ConfigVars_Chaining_Wait_Exec_StartupArgs_TabComplete_AndInputBlocking()
        {
            var dm = NewManager();
            var console = dm.Console;

            // 1) Startup args before AND after ConfigVar registration
            console.ApplyCommandLineArgs(new[] { "-sv_tickrate", "60", "-cl_fov", "105.5", "+echo", "booted ok" });
            var tickVar = dm.ConfigVars.RegisterInt("sv_tickrate", 30, "Server tick rate", ConfigVarFlags.Save);
            var fovVar = dm.ConfigVars.RegisterFloat("cl_fov", 90f, "Field of view", ConfigVarFlags.Save);
            var nameVar = dm.ConfigVars.RegisterString("cl_name", "Ranger", "Player name", ConfigVarFlags.Save);

            Assert.AreEqual(60, tickVar.IntValue);
            Assert.AreEqual(105.5f, fovVar.FloatValue, 1e-3f);
            Assert.IsFalse(dm.ConfigVars.IsSaveDirty, "Startup overrides should not dirty settings.cfg.");

            // 2) Semicolon chaining, quoted semicolons, and frame-deferred wait
            var log = new System.Collections.Generic.List<string>();
            dm.RegisterCommand("mark", args => { log.Add(args[0]); return args[0]; });
            console.SubmitInteractive("mark \"step;1\"; wait 2; mark step2");

            Assert.AreEqual(new[] { "step;1" }, log);
            Assert.AreEqual(1, console.PendingCommandCount);

            dm.Update(0.016f, 0.016f); // wait frame 1 -> 1 remaining
            Assert.AreEqual(1, log.Count);
            dm.Update(0.016f, 0.016f); // wait frame 2 -> executes step2!
            Assert.AreEqual(new[] { "step;1", "step2" }, log);

            // 3) History & Tab completion
            console.SubmitInteractive("cl_name \"Iron Wolf\"");
            Assert.AreEqual("Iron Wolf", nameVar.Value);
            Assert.AreEqual("cl_name \"Iron Wolf\"", console.NavigateHistoryUp());
            Assert.AreEqual("mark \"step;1\"; wait 2; mark step2", console.NavigateHistoryUp());
            Assert.AreEqual("cl_name \"Iron Wolf\"", console.NavigateHistoryDown());

            string completedUnique = console.CompleteInput("sv_tick", out var matchesUnique);
            Assert.AreEqual("sv_tickrate ", completedUnique);
            Assert.AreEqual(1, matchesUnique.Count);

            string completedMulti = console.CompleteInput("cl_", out var matchesMulti);
            Assert.AreEqual("cl_", completedMulti);
            Assert.AreEqual(2, matchesMulti.Count);

            // 4) .cfg save & load roundtrip
            string tempDir = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "ejoy_cfg_test_" + System.Guid.NewGuid().ToString("N"));
            try
            {
                console.ConfigDirectory = tempDir;
                console.ExecuteCommand("saveconfig user.cfg");
                Assert.IsFalse(dm.ConfigVars.IsSaveDirty);

                fovVar.FloatValue = 70f;
                nameVar.Value = "Changed";
                console.ExecuteCommand("exec user.cfg");
                Assert.AreEqual(105.5f, fovVar.FloatValue, 1e-3f);
                Assert.AreEqual("Iron Wolf", nameVar.Value);

                // Path traversal outside ConfigDirectory must be rejected
                StringAssert.Contains("Unsafe config path", console.ExecuteCommand("exec ../outside.cfg"));
                // URLs containing '//' and hex colors containing '#' inside arguments must NOT be truncated as comments
                Assert.AreEqual("http://127.0.0.1:8080 #FF00AA", console.ExecuteCommand("echo http://127.0.0.1:8080 #FF00AA // trailing comment"));
            }
            finally
            {
                if (System.IO.Directory.Exists(tempDir)) System.IO.Directory.Delete(tempDir, recursive: true);
            }

            // 5) InputContext.UI blocking when console opens & closes
            var inputMgr = new EjoyFramework.Core.Input.InputManager();
            Assert.AreEqual(EjoyFramework.Core.Input.InputContext.Game, inputMgr.CurrentContext);
            console.BindInputManager(inputMgr);
            console.IsOpen = true;
            Assert.AreEqual(EjoyFramework.Core.Input.InputContext.UI, inputMgr.CurrentContext);
            console.IsOpen = false;
            Assert.AreEqual(EjoyFramework.Core.Input.InputContext.Game, inputMgr.CurrentContext);
        }
    }
}
