//------------------------------------------------------------
// EjoyGame Framework — GamePlay.Unity.Editor
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using System.Collections.Generic;
using EjoyFramework.GamePlay.Unity.Animation;
using UnityEditor;
using UnityEngine;

namespace EjoyFramework.GamePlay.Unity.Editor.Animation
{
    /// <summary>
    /// FBX 骨骼变形自定义属性名约定。
    /// <list type="bullet">
    /// <item><c>ejoy_skeletonDeformer</c>：框架主属性名，导入器启用后始终识别；</item>
    /// <item><c>skeletonDeformer</c> / <c>sampleGame_compData</c>：兼容旧 DCC 导出 / FPSSample 资产的别名，
    /// 仅在定义 <c>EJOY_SKELETON_DEFORMER_IMPORT_LEGACY_PROPS</c> 时识别，避免与项目自带的 FPSSample
    /// <c>SkeletonImporter</c> 重复处理同一模型。</item>
    /// </list>
    /// </summary>
    public static class ProceduralSkeletonFbxProperties
    {
        public const string PrimaryPropertyName = "ejoy_skeletonDeformer";

        public static readonly string[] LegacyPropertyNames =
        {
            "skeletonDeformer",
            "sampleGame_compData",
        };

        /// <summary>导入器是否已通过 <c>EJOY_SKELETON_DEFORMER_IMPORTER</c> 启用。</summary>
        public static bool ImporterEnabled
        {
            get
            {
#if EJOY_SKELETON_DEFORMER_IMPORTER
                return true;
#else
                return false;
#endif
            }
        }

        /// <summary>是否通过 <c>EJOY_SKELETON_DEFORMER_IMPORT_LEGACY_PROPS</c> 启用旧属性名别名。</summary>
        public static bool LegacyPropertyNamesEnabled
        {
            get
            {
#if EJOY_SKELETON_DEFORMER_IMPORT_LEGACY_PROPS
                return true;
#else
                return false;
#endif
            }
        }

        /// <summary>按当前项目配置判断属性名是否会被导入器识别。</summary>
        public static bool IsSupportedPropertyName(string propName)
            => IsSupportedPropertyName(propName, LegacyPropertyNamesEnabled);

        public static bool IsSupportedPropertyName(string propName, bool includeLegacyNames)
        {
            if (string.IsNullOrEmpty(propName)) return false;
            if (string.Equals(propName, PrimaryPropertyName, StringComparison.OrdinalIgnoreCase)) return true;
            if (!includeLegacyNames) return false;
            for (int i = 0; i < LegacyPropertyNames.Length; i++)
            {
                if (string.Equals(propName, LegacyPropertyNames[i], StringComparison.OrdinalIgnoreCase))
                {
                    return true;
                }
            }
            return false;
        }
    }

#if EJOY_SKELETON_DEFORMER_IMPORTER
    /// <summary>
    /// FBX 自定义骨骼变形属性导入器（<see cref="AssetPostprocessor"/>），需显式定义脚本宏
    /// <c>EJOY_SKELETON_DEFORMER_IMPORTER</c> 启用。
    /// <para>
    /// 之所以默认关闭：包内常驻的模型后处理器会改变全部模型的导入依赖，安装或升级包时触发整个项目的模型重导入。
    /// 启用后仅对含有效变形描述（见 <see cref="ProceduralSkeletonFbxProperties"/>）的模型挂载
    /// <see cref="ProceduralSkeletonDeformer"/> 并捕获 Bind Pose，对其它 FBX 无副作用。
    /// </para>
    /// </summary>
    public sealed class ProceduralSkeletonFbxPostprocessor : AssetPostprocessor
    {
        private readonly List<ProceduralSkeletonJsonBinder.FbxComponentPayload> m_CollectedPayloads =
            new List<ProceduralSkeletonJsonBinder.FbxComponentPayload>();

        public override uint GetVersion() => 1u;

        private void OnPostprocessGameObjectWithUserProperties(GameObject go, string[] propNames, object[] values)
        {
            if (propNames == null || values == null) return;

            int count = Mathf.Min(propNames.Length, values.Length);
            for (int i = 0; i < count; i++)
            {
                if (!ProceduralSkeletonFbxProperties.IsSupportedPropertyName(propNames[i])) continue;
                if (values[i] is string json &&
                    ProceduralSkeletonJsonBinder.TryParsePayload(json, out var payload))
                {
                    m_CollectedPayloads.Add(payload);
                }
            }
        }

        private void OnPostprocessModel(GameObject root)
        {
            if (root == null || m_CollectedPayloads.Count == 0) return;

            try
            {
                ProceduralSkeletonJsonBinder.TryBindPayloads(root, m_CollectedPayloads, out _);
            }
            catch (Exception ex)
            {
                Debug.LogError($"[ProceduralSkeletonFbxPostprocessor] Failed to bind skeleton deformer for '{assetPath}': {ex}");
            }
            finally
            {
                m_CollectedPayloads.Clear();
            }
        }
    }
#endif
}
