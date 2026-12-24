//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.IO;
using System.Collections.Generic;
using System.Security.Cryptography;
using EjoyFramework.Core.Resource;
// ReSharper disable RedundantUsingDirective

namespace EjoyFramework.Core.Patch
{
    /// <summary>
    /// 资源热更管理器实现。串行下载（避免移动设备带宽抖动），按 PendingBundles 顺序逐个下载。
    ///
    /// 写入语义（原子 + 校验 + 提交）：
    ///   1) 每批下载使用独立暂存目录，避免半截文件污染正式路径；
    ///   2) 完成后校验大小（SizeBytes&gt;0 时）与 MD5（Md5 非空时）；任一不符即视为失败、删除 tmp、不提交；
    ///   3) 校验通过后用 File.Replace 原子替换已有文件；首次落地则直接 Move；
    ///   4) 全部 bundle 成功后，把远程 manifest 写入 ReadWritePath/manifest.json（committed state），
    ///      下次启动 ManifestComparer 读取的是已落地的本地 manifest，避免重复下载/加载陈旧条目。
    /// </summary>
    internal sealed class PatchManager : FrameworkModule, IPatchManager
    {
        private const string ManifestFileName = "manifest.json";

        private IDownloadHelper m_DownloadHelper;
        private string m_ReadWritePath;
        private PatchProgress m_Progress;

        // 安全开关：
        //   m_RequireIntegrity（默认 true）：清单条目缺少完整性元数据（Md5 为空或 Size<=0）时判校验失败，
        //     防止“空 Md5/0 Size”这类降级攻击悄悄关闭完整性校验。设为 false 仅供受控测试 / 直写场景。
        //   m_AllowInsecureHttp（默认 false）：base URL 必须为 https://，否则拒绝下载；
        //     设为 true 仅供本地 / 局域网调试，会打印醒目告警。
        private bool m_RequireIntegrity = true;
        private bool m_AllowInsecureHttp = false;

        /// <summary>
        /// 无参构造函数。<b>必须保留</b>：本类型作为 FrameworkModule 经
        /// <c>Framework.GetModule&lt;IPatchManager&gt;()</c> 由 <c>Activator.CreateInstance</c> 解析，
        /// 而 Activator 仅识别真正的零参构造函数（带默认值的单参构造函数不算）。默认 m_RequireIntegrity=true。
        /// </summary>
        public PatchManager() : this(true)
        {
        }

        /// <summary>
        /// 构造函数。<paramref name="requireIntegrity"/> 默认 true：强制每个 bundle 的清单条目带有完整性元数据
        /// （非空 Md5 且 Size&gt;0），缺失即判失败。仅在受控测试 / helper 自负落地与校验的场景下传 false。
        /// </summary>
        public PatchManager(bool requireIntegrity = true)
        {
            m_RequireIntegrity = requireIntegrity;
        }

        // Priority 15：在 Resource (20) 之后、业务模块 (0) 之前，便于 ProcedureCheckVersion 调用。
        public override int Priority { get { return 15; } }
        public override void Update(float deltaTime, float unscaledDeltaTime) { }
        public override void Shutdown()
        {
            m_Active = null;
            m_PendingBundles = null;
            m_PendingRemoteManifest = null;
            m_CheckedFiles = null;
            m_DownloadHelper = null;
        }

        // 必需配置自检：依赖外部注入的 IDownloadHelper 才能执行任何下载（与 ResourceManager 对 IResourceLoader 的处理一致）。
        public override bool RequiresConfiguration { get { return true; } }
        public override bool IsModuleConfigured { get { return m_DownloadHelper != null && !string.IsNullOrEmpty(m_ReadWritePath); } }
        public override string ConfigurationHint { get { return "Call SetDownloadHelper(...) and SetReadWritePath(...) before use."; } }

        public PatchProgress CurrentProgress { get { return m_Progress; } }

        /// <summary>
        /// 是否要求清单条目带有完整性元数据（非空 Md5 且 Size&gt;0）。默认 true。
        /// 设为 false 会跳过“元数据缺失”这一硬性失败，并在校验时打印醒目告警；仅供受控测试 / 直写场景。
        /// </summary>
        public void SetRequireIntegrity(bool requireIntegrity)
        {
            Framework.EnsureMainThread(nameof(SetRequireIntegrity));
            m_Active = null;
            m_RequireIntegrity = requireIntegrity;
        }

        /// <summary>
        /// 是否允许非 https 的 base URL。默认 false（仅允许 https://）。
        /// 设为 true 仅供本地 / 局域网调试，使用时会打印醒目告警。
        /// </summary>
        public void SetAllowInsecureHttp(bool allow)
        {
            Framework.EnsureMainThread(nameof(SetAllowInsecureHttp));
            m_Active = null;
            m_AllowInsecureHttp = allow;
        }

        public void SetDownloadHelper(IDownloadHelper helper)
        {
            Framework.EnsureMainThread(nameof(SetDownloadHelper));
            if (helper == null) throw new FrameworkException("Download helper is invalid.");
            m_Active = null;
            m_DownloadHelper = helper;
        }

        public void SetReadWritePath(string path)
        {
            Framework.EnsureMainThread(nameof(SetReadWritePath));
            if (string.IsNullOrEmpty(path)) throw new FrameworkException("ReadWritePath is invalid.");
            m_Active = null;
            m_ReadWritePath = path;
            if (!Directory.Exists(m_ReadWritePath)) Directory.CreateDirectory(m_ReadWritePath);
        }

        // 缓存最近一次 CheckUpdate 的远程 manifest：DownloadAsync 全部成功后据此提交本地 manifest。
        private AssetManifest m_PendingRemoteManifest;
        private PatchBundleInfo[] m_CheckedFiles;
        private PatchBundleInfo[] m_PendingBundles;

        public PatchCheckResult CheckUpdate(AssetManifest local, AssetManifest remote)
        {
            Framework.EnsureMainThread(nameof(CheckUpdate));
            // 记住远程 manifest，下载完成后提交为本地 committed manifest。
            m_Active = null;
            var result = ManifestComparer.Compare(local, remote);
            m_PendingRemoteManifest = result.HasUpdate ? remote.Snapshot() : null;
            m_PendingBundles = result.HasUpdate ? result.PendingBundles : null;
            m_CheckedFiles = result.HasUpdate ? CopyFiles(m_PendingBundles) : null;
            if (m_PendingBundles != null)
                foreach (var item in m_PendingBundles) item.Plan = m_PendingBundles;
            return result;
        }

        public void DownloadAsync(string baseUrl, PatchBundleInfo[] bundles,
            Action<PatchProgress> onProgress,
            Action onComplete,
            Action<string> onError)
        {
            Framework.EnsureMainThread(nameof(DownloadAsync));
            if (m_DownloadHelper == null) { onError?.Invoke("PatchManager: download helper not set."); return; }

            // HTTPS 强制：base URL 必须为 https://，除非显式放行（m_AllowInsecureHttp）。
            // 防止热更资源走明文 http 被中间人篡改/替换。放行时打印醒目告警。
            string baseUrlError = ValidateBaseUrl(baseUrl);
            if (baseUrlError != null) { onError?.Invoke(baseUrlError); return; }

            // Only the complete plan returned by CheckUpdate may publish its manifest.
            bool publishManifest = m_PendingRemoteManifest != null && ReferenceEquals(bundles, m_PendingBundles);
            if (publishManifest) bundles = m_CheckedFiles;
            if (!publishManifest && (bundles == null || bundles.Length == 0)) { onComplete?.Invoke(); return; }
            foreach (var item in bundles)
                if (item.Plan != null && item.Plan != m_PendingBundles)
                {
                    onError?.Invoke("PatchManager: obsolete download plan.");
                    return;
                }
            if (string.IsNullOrEmpty(m_ReadWritePath)) { onError?.Invoke("PatchManager: ReadWritePath is not set."); return; }

            if (!publishManifest) bundles = CopyFiles(bundles);
            m_Progress = new PatchProgress
            {
                CompletedBundleCount = 0,
                TotalBundleCount = bundles.Length,
                DownloadedBytes = 0L,
                TotalBytes = 0L,
                CurrentBundleProgress = 0f,
                CurrentBundleName = null,
            };
            long totalBytes = 0L;
            foreach (var b in bundles) totalBytes += b.SizeBytes;
            m_Progress.TotalBytes = totalBytes;

            m_Active = new UpdateSession(this, baseUrl, bundles, publishManifest ? m_PendingRemoteManifest : null,
                onProgress, onComplete, onError);
            m_Active.Start();
        }

        private UpdateSession m_Active;

        private static PatchBundleInfo[] CopyFiles(PatchBundleInfo[] files) =>
            Array.ConvertAll(files, f => new PatchBundleInfo
            {
                RelativePath = f.RelativePath, BundleName = f.BundleName, Md5 = f.Md5, SizeBytes = f.SizeBytes
            });

        // One owner for staging, progress and publication. A synchronous helper can complete
        // inside DownloadAsync, so use a pump instead of recursing once per bundle.
        private sealed class UpdateSession
        {
            private readonly PatchManager owner;
            private readonly string root, staging, url;
            private readonly PatchBundleInfo[] files;
            private readonly AssetManifest manifest;
            private readonly Action<PatchProgress> progress;
            private readonly Action complete;
            private readonly Action<string> error;
            private int next;
            private bool pumping, waiting, finished;

            public UpdateSession(PatchManager owner, string url, PatchBundleInfo[] files, AssetManifest manifest,
                Action<PatchProgress> progress, Action complete, Action<string> error)
            {
                this.owner = owner;
                this.url = url.TrimEnd('/') + "/";
                this.files = files;
                this.manifest = manifest;
                this.progress = progress;
                this.complete = complete;
                this.error = error;
                root = owner.m_ReadWritePath;
                staging = Path.Combine(root, ".patch-" + Guid.NewGuid().ToString("N"));
            }

            public void Start()
            {
                var paths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
                foreach (var file in files)
                {
                    if (!Utility.Path.IsSafeRelativePath(file.RelativePath) ||
                        !Utility.Path.IsContainedIn(root, Path.Combine(root, file.RelativePath)) ||
                        !paths.Add(Path.GetFullPath(Path.Combine(root, file.RelativePath))) ||
                        string.Equals(file.RelativePath, ManifestFileName, StringComparison.OrdinalIgnoreCase))
                    {
                        Finish("PatchManager: unsafe or duplicate relative path " + file.RelativePath);
                        return;
                    }
                }
                try { Directory.CreateDirectory(staging); }
                catch (Exception ex) { Finish(ex.Message); return; }
                Pump();
            }

            private bool Current()
            {
                if (finished) return false;
                if (owner.m_Active == this) return true;
                Finish("PatchManager: update superseded.");
                return false;
            }

            private string Part(int index) => Path.Combine(staging, index + ".part");

            private void Pump()
            {
                if (pumping) return;
                pumping = true;
                try
                {
                    while (!waiting && Current())
                    {
                        if (next == files.Length)
                        {
                            string failure = null;
                            try { Publish(); }
                            catch (Exception ex) { failure = "Patch publication failed: " + ex.Message; }
                            Finish(failure);
                            break;
                        }
                        int index = next;
                        var file = files[index];
                        owner.m_Progress.CurrentBundleName = file.BundleName;
                        Report(0);
                        if (!Current()) break;
                        waiting = true;
                        try
                        {
                            owner.m_DownloadHelper.DownloadAsync(url + file.RelativePath, Part(index),
                                fraction => { if (owner.m_Active == this && Accept(index)) Report(fraction); },
                                bytes => Received(index, bytes),
                                reason => { if (Accept(index)) Finish($"Bundle '{file.BundleName}' download failed: {reason}"); });
                        }
                        catch (Exception ex)
                        {
                            if (!waiting || finished) throw;
                            Finish(ex.Message);
                        }
                    }
                }
                finally { pumping = false; }
            }

            private bool Accept(int index) => waiting && index == next && Current();

            private void Received(int index, long bytes)
            {
                if (!Accept(index)) return;
                waiting = false;
                var failure = owner.VerifyBundle(Part(index), files[index]);
                if (failure != null) { Finish($"Bundle '{files[index].BundleName}' {failure}"); return; }
                owner.m_Progress.CompletedBundleCount = ++next;
                owner.m_Progress.DownloadedBytes += bytes;
                Report(1);
                Pump();
            }

            private void Report(float value)
            {
                owner.m_Progress.CurrentBundleProgress = value;
                try { progress?.Invoke(owner.m_Progress); }
                catch (Exception ex) { FrameworkLog.Error("Patch progress subscriber: {0}", ex); }
            }

            // No callbacks between the ownership check and the final manifest replacement.
            private void Publish()
            {
                string json = manifest == null ? null : Utility.Json.ToJson(manifest);
                if (manifest != null && string.IsNullOrWhiteSpace(json)) throw new InvalidDataException("Empty manifest JSON.");
                if (owner.m_Active != this) throw new InvalidOperationException("Update superseded.");
                var installed = new Stack<(string path, string backup)>();
                try
                {
                    for (int i = 0; i < files.Length; i++)
                    {
                        if (!owner.m_RequireIntegrity && !File.Exists(Part(i))) continue;
                        var path = Path.Combine(root, files[i].RelativePath);
                        Directory.CreateDirectory(Path.GetDirectoryName(path));
                        string backup = null;
                        if (File.Exists(path))
                        {
                            backup = Path.Combine(staging, i + ".previous");
                            File.Replace(Part(i), path, backup);
                        }
                        else File.Move(Part(i), path);
                        installed.Push((path, backup));
                    }
                    if (manifest != null)
                    {
                        WriteAllTextAtomic(Path.Combine(root, ManifestFileName), json);
                        owner.m_PendingBundles = null;
                        owner.m_PendingRemoteManifest = null;
                        owner.m_CheckedFiles = null;
                    }
                }
                catch
                {
                    while (installed.Count > 0)
                    {
                        var item = installed.Pop();
                        if (item.backup == null) File.Delete(item.path);
                        else ReplaceFile(item.backup, item.path);
                    }
                    throw;
                }
            }

            private void Finish(string failure)
            {
                finished = true;
                if (owner.m_Active == this) owner.m_Active = null;
                try
                {
                    if (Directory.Exists(staging) && (failure == null || Directory.GetFiles(staging, "*.previous").Length == 0))
                        Directory.Delete(staging, true);
                }
                catch (Exception ex) when (ex is IOException || ex is UnauthorizedAccessException)
                { FrameworkLog.Warning("Patch cleanup: {0}", ex.Message); }
                if (failure == null) complete?.Invoke();
                else error?.Invoke(failure);
            }
        }

        private string VerifyBundle(string tempPath, PatchBundleInfo bundle)
        {
            // C2：先做完整性元数据存在性检查，且必须在 File.Exists 短路之前，
            // 避免“tmp 不存在”路径绕过元数据校验。
            bool hasMd5 = !string.IsNullOrEmpty(bundle.Md5);
            bool hasSize = bundle.SizeBytes > 0;
            if (!hasMd5 || !hasSize)
            {
                if (m_RequireIntegrity)
                {
                    return string.Format(
                        "manifest entry missing integrity metadata (Md5='{0}', Size={1}); rejecting per RequireIntegrity.",
                        bundle.Md5 ?? string.Empty, bundle.SizeBytes);
                }
                FrameworkLog.Warning(
                    "PatchManager INTEGRITY SKIPPED for bundle '{0}': manifest entry missing Md5/Size and RequireIntegrity is OFF. This is INSECURE.",
                    bundle.BundleName);
            }

            // 测试 / 直写场景（仅当 RequireIntegrity == false 时放行）：helper 未生成 tmp 文件（或直接写入目标）。
            // 生产默认（RequireIntegrity == true）下缺失临时文件必须硬失败，绝不允许跳过校验并固化本地 manifest。
            if (!File.Exists(tempPath))
            {
                if (m_RequireIntegrity)
                {
                    return string.Format(
                        "downloaded temporary file '{0}' is missing; rejecting per RequireIntegrity.",
                        tempPath);
                }
                return null;
            }

            try
            {
                // 大小校验（SizeBytes > 0 时才校验）。
                if (bundle.SizeBytes > 0)
                {
                    long actual = new FileInfo(tempPath).Length;
                    if (actual != bundle.SizeBytes)
                        return string.Format("size mismatch: expected {0}, got {1}.", bundle.SizeBytes, actual);
                }

                // MD5 校验（Md5 非空时才校验）。不符即失败，绝不提交。
                if (!string.IsNullOrEmpty(bundle.Md5))
                {
                    string actualMd5 = ComputeMd5(tempPath);
                    if (!string.Equals(actualMd5, bundle.Md5, StringComparison.OrdinalIgnoreCase))
                        return string.Format("MD5 mismatch: expected {0}, got {1}.", bundle.Md5, actualMd5);
                }


                return null;
            }
            catch (Exception ex)
            {
                return "verify/commit failed: " + ex.Message;
            }
        }

        /// <summary>
        /// 校验 base URL：要求以 https:// 开头；非 https 时除非 m_AllowInsecureHttp 显式放行，否则拒绝。
        /// 返回 null 表示通过；否则返回错误描述（供 onError 上报）。
        /// </summary>
        private string ValidateBaseUrl(string baseUrl)
        {
            if (string.IsNullOrEmpty(baseUrl)) return "PatchManager: base URL is empty.";

            if (baseUrl.StartsWith("https://", StringComparison.OrdinalIgnoreCase)) return null;

            if (m_AllowInsecureHttp)
            {
                FrameworkLog.Warning(
                    "PatchManager using INSECURE non-https base URL '{0}' because AllowInsecureHttp is ON. Patches are NOT protected against tampering.",
                    baseUrl);
                return null;
            }

            FrameworkLog.Error("PatchManager rejected non-https base URL '{0}'. Set AllowInsecureHttp to override (debug only).", baseUrl);
            return string.Format("PatchManager: insecure base URL '{0}' rejected (https required).", baseUrl);
        }

        private static string ComputeMd5(string path)
        {
            using (var md5 = MD5.Create())
            using (var stream = File.OpenRead(path))
            {
                byte[] hash = md5.ComputeHash(stream);
                var sb = new System.Text.StringBuilder(hash.Length * 2);
                for (int i = 0; i < hash.Length; i++) sb.Append(hash[i].ToString("x2"));
                return sb.ToString();
            }
        }

        internal static void WriteAllTextAtomic(string path, string text)
        {
            string dir = Path.GetDirectoryName(path);
            if (!string.IsNullOrEmpty(dir)) Directory.CreateDirectory(dir);
            string temp = path + ".tmp";
            File.WriteAllText(temp, text);
            ReplaceFile(temp, path);
        }

        internal static void ReplaceFile(string temp, string dst)
        {
            if (File.Exists(dst))
            {
                File.Replace(temp, dst, destinationBackupFileName: null);
            }
            else
            {
                File.Move(temp, dst);
            }
        }
    }
}
