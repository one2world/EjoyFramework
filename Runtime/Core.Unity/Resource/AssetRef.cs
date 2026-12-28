//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Threading;
using EjoyFramework.Core.Scheduling;
using EjoyFramework.Core.Resource;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 非泛型资产软引用只读契约（供反射与离线资产检查工具统一读取）。
    /// </summary>
    public interface IAssetRef
    {
        string AssetGuid { get; }
        string AssetPath { get; }
        bool IsValid { get; }
        Type ValueType { get; }
    }

    /// <summary>
    /// 可序列化强类型资产软引用。
    /// 在 Inspector 中支持像原生 Object 引用一样直接拖拽并校验类型 <typeparamref name="T"/>，
    /// 底层仅序列化 GUID 与 AssetPath 字符串（零硬引用依赖膨胀），运行时无缝对接 <see cref="IResourceManager"/>。
    /// </summary>
    [Serializable]
    public struct AssetRef<T> : IAssetRef, IEquatable<AssetRef<T>> where T : UnityEngine.Object
    {
        [SerializeField]
        private string m_AssetGuid;

        [SerializeField]
        private string m_AssetPath;

        public AssetRef(string assetPath, string assetGuid = null)
        {
            m_AssetPath = assetPath ?? string.Empty;
            m_AssetGuid = assetGuid ?? string.Empty;
        }

        /// <summary>编辑器资产 GUID（用于资产移动/重命名后自动修复路径）。</summary>
        public string AssetGuid
        {
            get { return m_AssetGuid ?? string.Empty; }
        }

        /// <summary>运行时加载路径（例如 "Assets/Game/UI/LoginForm.prefab"）。</summary>
        public string AssetPath
        {
            get { return m_AssetPath ?? string.Empty; }
        }

        /// <summary>是否配置了有效资产路径。</summary>
        public bool IsValid
        {
            get { return !string.IsNullOrEmpty(m_AssetPath); }
        }

        /// <summary>目标资产类型。</summary>
        public Type ValueType
        {
            get { return typeof(T); }
        }

        public static AssetRef<T> FromPath(string assetPath, string assetGuid = null)
        {
            return new AssetRef<T>(assetPath, assetGuid);
        }

        /// <summary>
        /// 发起异步加载并返回自动释放句柄 <see cref="AssetReference"/>。
        /// </summary>
        public AssetReference Acquire(IResourceManager resourceManager, int priority = 0, object userData = null)
        {
            if (!IsValid)
            {
                throw new FrameworkException("AssetRef<" + typeof(T).Name + "> is empty.");
            }
            return AssetReference.Acquire(resourceManager, m_AssetPath, typeof(T), priority, userData);
        }

        public bool Equals(AssetRef<T> other)
        {
            if (!string.IsNullOrEmpty(m_AssetGuid) && !string.IsNullOrEmpty(other.m_AssetGuid))
            {
                return string.Equals(m_AssetGuid, other.m_AssetGuid, StringComparison.OrdinalIgnoreCase);
            }
            return string.Equals(AssetPath, other.AssetPath, StringComparison.Ordinal);
        }

        public override bool Equals(object obj)
        {
            return obj is AssetRef<T> other && Equals(other);
        }

        public override int GetHashCode()
        {
            if (!string.IsNullOrEmpty(m_AssetGuid))
            {
                return StringComparer.OrdinalIgnoreCase.GetHashCode(m_AssetGuid);
            }
            return StringComparer.Ordinal.GetHashCode(AssetPath);
        }

        public static bool operator ==(AssetRef<T> left, AssetRef<T> right)
        {
            return left.Equals(right);
        }

        public static bool operator !=(AssetRef<T> left, AssetRef<T> right)
        {
            return !left.Equals(right);
        }

        public override string ToString()
        {
            return IsValid ? m_AssetPath : "<Empty AssetRef<" + typeof(T).Name + ">>";
        }
    }

    /// <summary>
    /// 强类型异步资源租约。
    /// 支持两种防泄漏生命周期模式：
    ///   1. 作用域模式：<c>using var lease = await res.LoadAssetLeaseAsync(assetRef, ct);</c> 离开作用域自动卸载。
    ///   2. 宿主绑定模式：<c>lease.BindTo(targetGameObject);</c> 将卸载所有权转移给 <see cref="AutoReleaseAsset"/>，
    ///      当 <c>targetGameObject</c> 销毁时自动卸载，且当前 <c>lease.Dispose()</c> 不会重复卸载。
    /// </summary>
    public sealed class AssetLease<T> : IDisposable where T : UnityEngine.Object
    {
        private AssetReference m_Reference;
        private T m_Asset;

        internal AssetLease(AssetReference reference, T asset)
        {
            m_Reference = reference ?? throw new ArgumentNullException(nameof(reference));
            m_Asset = asset ?? throw new ArgumentNullException(nameof(asset));
        }

        /// <summary>已加载的强类型资产实例。</summary>
        public T Asset
        {
            get { return m_Asset; }
        }

        /// <summary>当前租约是否仍持有底层引用（调用 Dispose 或 BindTo 转移后变为 false）。</summary>
        public bool OwnsReference
        {
            get { return m_Reference != null; }
        }

        /// <summary>
        /// 将资源释放生命周期转移并绑定到目标 <see cref="GameObject"/> 的 <see cref="AutoReleaseAsset"/> 组件上。
        /// 转移后当前租约不再持有引用，即使处于 <c>using</c> 块内也不会在退出块时提前卸载资源。
        /// </summary>
        public AutoReleaseAsset BindTo(GameObject target)
        {
            if (target == null) throw new ArgumentNullException(nameof(target));
            if (m_Reference == null)
            {
                throw new ObjectDisposedException(nameof(AssetLease<T>), "AssetLease reference was already disposed or transferred.");
            }

            AutoReleaseAsset releaser = target.GetComponent<AutoReleaseAsset>();
            if (releaser == null)
            {
                releaser = target.AddComponent<AutoReleaseAsset>();
            }

            AssetReference transferred = m_Reference;
            m_Reference = null;
            releaser.Bind(transferred);
            return releaser;
        }

        public void Dispose()
        {
            if (m_Reference != null)
            {
                m_Reference.Dispose();
                m_Reference = null;
            }
            m_Asset = null;
        }
    }

    /// <summary>
    /// 面向业务研发的 <c>async/await</c> 资源加载与实例化闭环扩展。
    /// 自动桥接 <see cref="AssetReference"/> 引用计数与 <see cref="AutoReleaseAsset"/> 销毁自动归还。
    /// </summary>
    public static class ResourceAsyncExtensions
    {
        /// <summary>
        /// 异步加载 <see cref="AssetRef{T}"/> 并返回自动管理引用计数的 <see cref="AssetLease{T}"/>。
        /// </summary>
        public static GameOperation<AssetLease<T>> LoadAssetLeaseAsync<T>(
            this IResourceManager resourceManager,
            AssetRef<T> assetRef,
            int priority = 0,
            CancellationToken cancellationToken = default)
            where T : UnityEngine.Object
        {
            if (resourceManager == null) throw new ArgumentNullException(nameof(resourceManager));
            if (!assetRef.IsValid)
            {
                return GameOperation.FromException<AssetLease<T>>(
                    new FrameworkException("AssetRef<" + typeof(T).Name + "> is empty."));
            }

            return LoadAssetLeaseAsync<T>(resourceManager, assetRef.AssetPath, priority, cancellationToken);
        }

        /// <summary>
        /// 按资产路径异步加载强类型资产并返回自动管理引用计数的 <see cref="AssetLease{T}"/>。
        /// </summary>
        public static GameOperation<AssetLease<T>> LoadAssetLeaseAsync<T>(
            this IResourceManager resourceManager,
            string assetPath,
            int priority = 0,
            CancellationToken cancellationToken = default)
            where T : UnityEngine.Object
        {
            if (resourceManager == null) throw new ArgumentNullException(nameof(resourceManager));
            if (string.IsNullOrEmpty(assetPath))
            {
                return GameOperation.FromException<AssetLease<T>>(new FrameworkException("Asset path is invalid."));
            }

            if (cancellationToken.IsCancellationRequested)
            {
                return GameOperation.FromCanceled<AssetLease<T>>(cancellationToken);
            }

            AssetReference aref = AssetReference.Acquire(resourceManager, assetPath, typeof(T), priority);
            var completion = new OperationSource<AssetLease<T>>();
            CancellationTokenRegistration ctr = default;

            if (cancellationToken.CanBeCanceled && !aref.IsDone)
            {
                ctr = cancellationToken.RegisterMainThreadCancellation(() =>
                {
                    if (completion.Operation.IsCompleted) return;
                    aref.Dispose();
                    completion.TrySetCanceled(cancellationToken);
                });
            }

            aref.Handle.Completed += handle =>
            {
                ctr.Dispose();

                if (cancellationToken.IsCancellationRequested || handle.Status == LoadAssetStatus.Cancelled)
                {
                    aref.Dispose();
                    completion.TrySetCanceled(cancellationToken.IsCancellationRequested
                        ? cancellationToken
                        : new CancellationToken(true));
                    return;
                }

                if (handle.Status != LoadAssetStatus.Done || handle.Asset == null)
                {
                    string err = string.IsNullOrEmpty(handle.ErrorMessage)
                        ? ("Failed to load asset '" + assetPath + "' (" + handle.FailureStatus + ").")
                        : handle.ErrorMessage;
                    aref.Dispose();
                    completion.TrySetException(new FrameworkException(err));
                    return;
                }

                T typed = handle.Asset as T;
                if (typed == null)
                {
                    string actualType = handle.Asset.GetType().FullName;
                    aref.Dispose();
                    completion.TrySetException(new FrameworkException(
                        "Loaded asset '" + assetPath + "' is '" + actualType + "', expected '" + typeof(T).FullName + "'."));
                    return;
                }

                var lease = new AssetLease<T>(aref, typed);
                if (!completion.TrySetResult(lease))
                {
                    lease.Dispose();
                }
            };

            return completion.Operation;
        }

        /// <summary>
        /// 异步加载 Prefab 并实例化 <see cref="GameObject"/>，同时自动挂载 <see cref="AutoReleaseAsset"/>：
        /// 当实例被 <c>Object.Destroy</c> 销毁时自动调用 <c>UnloadAsset</c>，无需手动追踪资源卸载。
        /// </summary>
        public static async GameOperation<GameObject> InstantiateAsync(
            this IResourceManager resourceManager,
            AssetRef<GameObject> prefabRef,
            Transform parent = null,
            bool worldPositionStays = false,
            int priority = 0,
            CancellationToken cancellationToken = default)
        {
            if (resourceManager == null) throw new ArgumentNullException(nameof(resourceManager));
            if (!prefabRef.IsValid)
            {
                throw new FrameworkException("Prefab AssetRef<GameObject> is empty.");
            }

            return await InstantiateAsync(
                resourceManager,
                prefabRef.AssetPath,
                parent,
                worldPositionStays,
                priority,
                cancellationToken);
        }

        /// <summary>
        /// 按路径异步加载 Prefab 并实例化 <see cref="GameObject"/>，销毁时由 <see cref="AutoReleaseAsset"/> 自动归还引用计数。
        /// </summary>
        public static async GameOperation<GameObject> InstantiateAsync(
            this IResourceManager resourceManager,
            string prefabPath,
            Transform parent = null,
            bool worldPositionStays = false,
            int priority = 0,
            CancellationToken cancellationToken = default)
        {
            using (AssetLease<GameObject> lease = await LoadAssetLeaseAsync<GameObject>(
                resourceManager, prefabPath, priority, cancellationToken))
            {
                cancellationToken.ThrowIfCancellationRequested();

                GameObject instance = parent != null
                    ? UnityEngine.Object.Instantiate(lease.Asset, parent, worldPositionStays)
                    : UnityEngine.Object.Instantiate(lease.Asset);

                lease.BindTo(instance);
                return instance;
            }
        }

        /// <summary>
        /// 异步加载并实例化带指定组件 <typeparamref name="TComponent"/> 的 Prefab（实例销毁时自动归还资产引用计数）。
        /// </summary>
        public static async GameOperation<TComponent> InstantiateAsync<TComponent>(
            this IResourceManager resourceManager,
            AssetRef<GameObject> prefabRef,
            Transform parent = null,
            bool worldPositionStays = false,
            int priority = 0,
            CancellationToken cancellationToken = default)
            where TComponent : Component
        {
            GameObject instance = await InstantiateAsync(
                resourceManager, prefabRef, parent, worldPositionStays, priority, cancellationToken);

            TComponent component = instance.GetComponent<TComponent>();
            if (component == null)
            {
                if (Application.isPlaying) UnityEngine.Object.Destroy(instance);
                else UnityEngine.Object.DestroyImmediate(instance);
                throw new FrameworkException(
                    "Instantiated prefab '" + prefabRef.AssetPath + "' is missing required component '" + typeof(TComponent).FullName + "'.");
            }
            return component;
        }

        // ===== ResourceComponent 便捷转发重载 =====

        public static GameOperation<AssetLease<T>> LoadAssetLeaseAsync<T>(
            this ResourceComponent resourceComponent,
            AssetRef<T> assetRef,
            int priority = 0,
            CancellationToken cancellationToken = default)
            where T : UnityEngine.Object
        {
            if (resourceComponent == null) throw new ArgumentNullException(nameof(resourceComponent));
            return LoadAssetLeaseAsync(Framework.GetModule<IResourceManager>(), assetRef, priority, cancellationToken);
        }

        public static GameOperation<AssetLease<T>> LoadAssetLeaseAsync<T>(
            this ResourceComponent resourceComponent,
            string assetPath,
            int priority = 0,
            CancellationToken cancellationToken = default)
            where T : UnityEngine.Object
        {
            if (resourceComponent == null) throw new ArgumentNullException(nameof(resourceComponent));
            return LoadAssetLeaseAsync<T>(Framework.GetModule<IResourceManager>(), assetPath, priority, cancellationToken);
        }

        public static GameOperation<GameObject> InstantiateAsync(
            this ResourceComponent resourceComponent,
            AssetRef<GameObject> prefabRef,
            Transform parent = null,
            bool worldPositionStays = false,
            int priority = 0,
            CancellationToken cancellationToken = default)
        {
            if (resourceComponent == null) throw new ArgumentNullException(nameof(resourceComponent));
            return InstantiateAsync(
                Framework.GetModule<IResourceManager>(), prefabRef, parent, worldPositionStays, priority, cancellationToken);
        }

        public static GameOperation<TComponent> InstantiateAsync<TComponent>(
            this ResourceComponent resourceComponent,
            AssetRef<GameObject> prefabRef,
            Transform parent = null,
            bool worldPositionStays = false,
            int priority = 0,
            CancellationToken cancellationToken = default)
            where TComponent : Component
        {
            if (resourceComponent == null) throw new ArgumentNullException(nameof(resourceComponent));
            return InstantiateAsync<TComponent>(
                Framework.GetModule<IResourceManager>(), prefabRef, parent, worldPositionStays, priority, cancellationToken);
        }
    }
}
