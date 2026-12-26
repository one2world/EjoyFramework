//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using EjoyFramework.Core.Scheduling;

namespace EjoyFramework.Core.UI.Mvvm
{
    /// <summary>
    /// 异步命令。执行期间 IsExecuting=true、CanExecute 自动返回 false（防重入），
    /// 任务结束后自动 RaiseCanExecuteChanged 让 binder 恢复 interactable。
    ///
    /// 业务侧典型用法：
    ///   LoginCommand = new AsyncRelayCommand(LoginAsync, () => !string.IsNullOrEmpty(Username));
    ///   private async GameOperation LoginAsync() { await api.Login(Username, Password); ... }
    /// </summary>
    public sealed class AsyncRelayCommand : ICommand
    {
        private readonly Func<GameOperation> m_Execute;
        private readonly Func<bool> m_CanExecute;
        private FastEvent m_CanExecuteChanged;
        private bool m_IsExecuting;

        public AsyncRelayCommand(Func<GameOperation> execute, Func<bool> canExecute = null)
        {
            if (execute == null) throw new ArgumentNullException(nameof(execute));
            m_Execute = execute;
            m_CanExecute = canExecute;
        }

        public bool IsExecuting => m_IsExecuting;

        public bool CanExecute(object parameter)
        {
            if (m_IsExecuting) return false;
            return m_CanExecute == null || m_CanExecute();
        }

        public void Execute(object parameter) =>
            ExecuteCore(parameter).Forget();

        private async GameOperation ExecuteCore(object parameter)
        {
            if (!CanExecute(parameter)) return;
            m_IsExecuting = true;
            RaiseCanExecuteChanged();
            try
            {
                await m_Execute();
            }
            catch (Exception ex)
            {
                FrameworkLog.Error("[AsyncRelayCommand] Execute threw: {0}", ex);
            }
            finally
            {
                m_IsExecuting = false;
                RaiseCanExecuteChanged();
            }
        }

        public event Action CanExecuteChanged
        {
            add { (m_CanExecuteChanged ??= new FastEvent()).Add(value); }
            remove { m_CanExecuteChanged?.Remove(value); }
        }

        public void RaiseCanExecuteChanged() { m_CanExecuteChanged?.Invoke("AsyncRelayCommand"); }
    }
}
