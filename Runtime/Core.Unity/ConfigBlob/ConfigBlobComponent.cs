//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.IO;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Blobs;
using EjoyFramework.Core.Resource;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 零解析二进制配置表（<see cref="ConfigBlob"/>）运行时托管组件。
    /// 全面取代旧版逐行文本解析的 <c>DataTableComponent</c>，统一管理二进制配置容器的加载、热更覆盖、原子热替换与退出释放。
    ///
    /// 支持三种打开路径：
    /// <list type="number">
    /// <item><see cref="Open"/>：优先检查 <c>persistentDataPath</c> 热更沙盒下的 <c>.ejcb</c>，未命中则回退 <see cref="ConfigBlobStreamingAssets.Open"/>（PC/iOS mmap，Android APK 区间零拷贝）。</item>
    /// <item><see cref="LoadFromResourceAsync"/>：通过 <see cref="IResourceManager"/> 异步加载 <see cref="TextAsset"/>（<c>.bytes</c>）并拷入堆外只读内存，适合走 AssetBundle 热更或 WebGL 平台。</item>
    /// <item><see cref="OpenFromBytes"/> / <see cref="OpenFromFile"/>：直接从内存字节或指定磁盘路径装载（适合测试与动态下发）。</item>
    /// </list>
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("EjoyFramework/Core/ConfigBlob")]
    public sealed class ConfigBlobComponent : GameFrameworkComponent
    {
        [SerializeField]
        [Tooltip("StreamingAssets 下的默认二进制配置表相对路径")]
        private string m_StreamingAssetFileName = "ConfigTables.ejcb";

        [SerializeField]
        [Tooltip("启用后 Open() 会优先检查 Application.persistentDataPath 下的热更覆盖文件")]
        private bool m_PreferPersistentHotUpdate = true;

        [SerializeField]
        [Tooltip("相对 Application.persistentDataPath 的热更配置表路径")]
        private string m_HotUpdateRelativePath = "ConfigBlob/ConfigTables.ejcb";

        private ConfigBlob m_Current;
        private CancellationTokenSource m_PendingLoad;

        /// <summary>当前已打开的活跃 <see cref="ConfigBlob"/> 实例（未加载时为 null）。</summary>
        public ConfigBlob Current
        {
            get { return m_Current; }
        }

        /// <summary>是否已成功装载配置表容器。</summary>
        public bool IsLoaded
        {
            get { return m_Current != null; }
        }

        /// <summary>当前容器内的配置表数量。</summary>
        public int TableCount
        {
            get { return m_Current != null ? m_Current.TableCount : 0; }
        }

        /// <summary>当前容器的 SchemaHash（未加载时为 0）。</summary>
        public ulong SchemaHash
        {
            get { return m_Current != null ? m_Current.SchemaHash : 0UL; }
        }

        /// <summary>配置表首次装载或运行时热替换完成事件。</summary>
        public event Action<ConfigBlob> BlobReloaded;

        /// <summary>
        /// 按默认策略打开二进制配置容器（优先沙盒热更文件，其次 StreamingAssets），校验 <paramref name="expectedSchemaHash"/> 并原子替换当前实例。
        /// </summary>
        public ConfigBlob Open(ulong expectedSchemaHash, string streamingFileNameOverride = null)
        {
            string fileName = string.IsNullOrEmpty(streamingFileNameOverride)
                ? m_StreamingAssetFileName
                : streamingFileNameOverride;

            if (m_PreferPersistentHotUpdate && !string.IsNullOrEmpty(m_HotUpdateRelativePath))
            {
                if (!Utility.Path.IsSafeRelativePath(m_HotUpdateRelativePath))
                    throw new FrameworkException("ConfigBlobComponent requires a relative hot update path.");
                string hotPath = Path.Combine(Application.persistentDataPath, m_HotUpdateRelativePath.Replace('\\', '/'));
                if (File.Exists(hotPath))
                {
                    bool allowMmap = !Application.isEditor;
                    ConfigBlob hotBlob = ConfigBlobFile.OpenFile(hotPath, expectedSchemaHash, allowMmap);
                    SwapCurrent(hotBlob);
                    return hotBlob;
                }
            }

            ConfigBlob blob = ConfigBlobStreamingAssets.Open(fileName, expectedSchemaHash);
            SwapCurrent(blob);
            return blob;
        }

        /// <summary>
        /// 从指定磁盘路径打开配置表容器并原子替换当前实例。
        /// </summary>
        public ConfigBlob OpenFromFile(string filePath, ulong expectedSchemaHash, bool allowMemoryMapping = true)
        {
            bool effectiveMmap = allowMemoryMapping && !Application.isEditor;
            ConfigBlob blob = ConfigBlobFile.OpenFile(filePath, expectedSchemaHash, effectiveMmap);
            SwapCurrent(blob);
            return blob;
        }

        /// <summary>
        /// 从内存字节数组打开配置表容器（拷入堆外非托管内存，零托管常驻开销）并原子替换当前实例。
        /// </summary>
        public ConfigBlob OpenFromBytes(byte[] bytes, ulong expectedSchemaHash)
        {
            if (bytes == null) throw new ArgumentNullException(nameof(bytes));
            ConfigBlob blob = ConfigBlob.Open(new NativeAllocBlobSource(bytes), expectedSchemaHash);
            SwapCurrent(blob);
            return blob;
        }

        /// <summary>
        /// 通过 <see cref="IResourceManager"/> 异步加载打包为 <see cref="TextAsset"/>（如 <c>ConfigTables.bytes</c>）的二进制表，
        /// 仅最后一次请求可发布结果。卸载、销毁或成功同步替换会取消在途请求。
        /// 装载进堆外内存后立即释放 <see cref="TextAsset"/> 引用计数。
        /// </summary>
        public async GameOperation<ConfigBlob> LoadFromResourceAsync(
            string assetPath,
            ulong expectedSchemaHash,
            int priority = 0,
            CancellationToken cancellationToken = default)
        {
            cancellationToken.ThrowIfCancellationRequested();
            if (this == null) throw new ObjectDisposedException(nameof(ConfigBlobComponent));
            if (string.IsNullOrEmpty(assetPath)) throw new FrameworkException("Asset path is invalid.");

            IResourceManager res = Framework.GetModule<IResourceManager>();
            if (res == null)
            {
                throw new FrameworkException("ConfigBlobComponent.LoadFromResourceAsync: IResourceManager is invalid.");
            }

            using var request = cancellationToken.CanBeCanceled
                ? CancellationTokenSource.CreateLinkedTokenSource(cancellationToken, default)
                : new CancellationTokenSource();
            var previous = m_PendingLoad;
            m_PendingLoad = request;
            try
            {
                previous?.Cancel();
                using var lease = await res.LoadAssetLeaseAsync<TextAsset>(assetPath, priority, request.Token);
                request.Token.ThrowIfCancellationRequested();
                if (this == null || request != m_PendingLoad) throw new OperationCanceledException();
                m_PendingLoad = null;
                return OpenFromBytes(lease.Asset.bytes, expectedSchemaHash);
            }
            finally
            {
                if (m_PendingLoad == request) m_PendingLoad = null;
            }
        }

        /// <summary>按表名哈希在当前容器中二分查找表视图。</summary>
        public bool TryGetTable(ulong nameHash, out ConfigTableView table)
        {
            if (m_Current == null)
            {
                table = default;
                return false;
            }
            return m_Current.TryGetTable(nameHash, out table);
        }

        /// <summary>按表名在当前容器中查找表视图。</summary>
        public bool TryGetTable(string tableName, out ConfigTableView table)
        {
            if (m_Current == null || string.IsNullOrEmpty(tableName))
            {
                table = default;
                return false;
            }
            return m_Current.TryGetTable(tableName, out table);
        }

        /// <summary>卸载并释放当前持有的 <see cref="ConfigBlob"/>（幂等）。</summary>
        public void Unload()
        {
            var old = m_Current;
            m_Current = null;
            old?.Release();
            CancelPendingLoad();
        }

        protected override void OnDestroy()
        {
            Unload();
            base.OnDestroy();
        }

        private void CancelPendingLoad()
        {
            var pending = m_PendingLoad;
            m_PendingLoad = null;
            pending?.Cancel();
        }

        private void SwapCurrent(ConfigBlob next)
        {
            ConfigBlob prev = m_Current;
            m_Current = next;
            if (prev != null && !ReferenceEquals(prev, next))
            {
                prev.Release();
            }

            CancelPendingLoad();
            if (m_Current != next) return;
            try
            {
                BlobReloaded?.Invoke(next);
            }
            catch (Exception ex)
            {
                Log.Error("ConfigBlobComponent.BlobReloaded listener threw: {0}", ex);
            }
        }
    }
}
