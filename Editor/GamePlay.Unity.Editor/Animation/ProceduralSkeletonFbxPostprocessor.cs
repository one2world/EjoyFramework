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
    /// FBX 自定义骨骼变形属性导入器（<see cref="AssetPostprocessor"/>）：
    /// 自动识别 DCC 导出的用户属性（<c>ejoy_skeletonDeformer</c>、<c>skeletonDeformer</c> 或 <c>sampleGame_compData</c>），
    /// 在模型导入完成时仅对包含有效变形描述的角色自动挂载并绑定 <see cref="ProceduralSkeletonDeformer"/> 与 Bind Pose。
    /// 对不含上述属性的普通 FBX 零侵入。
    /// </summary>
    public sealed class ProceduralSkeletonFbxPostprocessor : AssetPostprocessor
    {
        public static readonly string[] SupportedPropertyNames =
        {
            "ejoy_skeletonDeformer",
            "skeletonDeformer",
            "sampleGame_compData",
        };

        private readonly List<ProceduralSkeletonJsonBinder.FbxComponentPayload> m_CollectedPayloads =
            new List<ProceduralSkeletonJsonBinder.FbxComponentPayload>();

        public override uint GetVersion() => 1u;

        private void OnPostprocessGameObjectWithUserProperties(GameObject go, string[] propNames, object[] values)
        {
            if (propNames == null || values == null) return;

            int count = Mathf.Min(propNames.Length, values.Length);
            for (int i = 0; i < count; i++)
            {
                if (!IsSupportedPropertyName(propNames[i])) continue;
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
            finally
            {
                m_CollectedPayloads.Clear();
            }
        }

        public static bool IsSupportedPropertyName(string propName)
        {
            if (string.IsNullOrEmpty(propName)) return false;
            for (int i = 0; i < SupportedPropertyNames.Length; i++)
            {
                if (string.Equals(propName, SupportedPropertyNames[i], StringComparison.OrdinalIgnoreCase))
                {
                    return true;
                }
            }
            return false;
        }
    }
}
