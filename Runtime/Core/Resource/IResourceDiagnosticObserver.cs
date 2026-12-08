//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;

namespace EjoyFramework.Core.Resource
{
    /// <summary>
    /// 可选同步执行能力接口（由支持强制同步加载开关的 IResourceLoader 实现）。
    /// 保持现有 IResourceLoader 契约向后兼容，不破坏既有测试替身与第三方 Loader。
    /// </summary>
    public interface ISynchronousResourceLoader
    {
        /// <summary>
        /// 是否开启强制同步加载。开启后冷加载（含依赖 Bundle 与主资产）在同一调用栈内同步完成并触发回调。
        /// </summary>
        bool ForceSynchronousLoad { get; set; }

        /// <summary>
        /// 当前 Loader 实际是否处于同步完成模式（例如 EditorSimulation 恒为 true；AssetBundle 取决于 ForceSynchronousLoad）。
        /// </summary>
        bool IsSynchronousExecution { get; }

        /// <summary>
        /// 注入可选的生命周期诊断观察者（null 表示关闭观测，零额外分配）。
        /// </summary>
        void SetDiagnosticObserver(IResourceDiagnosticObserver observer);
    }

    /// <summary>
    /// 引擎无关的资源生命周期诊断观察者接口。
    /// 外部独立的资源追踪模块可通过 <see cref="IResourceManager.SetDiagnosticObserver"/> 挂载，
    /// 使框架层对具体性能追踪 SDK 保持零依赖。
    /// </summary>
    public interface IResourceDiagnosticObserver
    {
        void OnLoadRequestEnter(long requestSequence, string assetName, Type assetType, bool isSynchronous, object userData);
        void OnLoadRequestExit(long requestSequence, string assetName, bool completedSynchronously);
        void OnLoadRequestCompleted(long requestSequence, string assetName, object asset, bool succeeded, LoadResourceStatus failureStatus, string errorMessage);

        void OnBundleLoaded(string bundleName, string fileHash, long sizeBytes, IReadOnlyList<string> dependencies, object bundleObject, bool isSynchronous);
        void OnBundleUnloaded(string bundleName, object bundleObject, bool unloadAllLoadedObjects);

        void OnAssetLoaded(string assetName, object assetObject, string ownerBundleName, int newRefCount, bool fromLoadedCache, bool isSynchronous);
        void OnAssetUnloaded(string assetName, object assetObject, string ownerBundleName, int remainingRefCount);

        void OnBatchPinned(int batchVersion, string assetName, object assetObject, int newPinCount);
        void OnBatchUnpinned(int batchVersion, string assetName, object assetObject, int remainingPinCount);
        void OnCacheAccessed(string assetName, object assetObject, bool hit);

        void OnUnloadUnusedAssets(bool performGCCollect);
    }
}
