//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using System;
using EjoyFramework.Core.Quality;
using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 把内置旋钮落到 Unity：阴影距离、LOD 偏置、全局贴图 mip 下限、目标帧率、VSync、MSAA 抗锯齿与各向异性过滤（档位变化时），
    /// 渲染缩放经 <see cref="ScalableBufferManager"/>（仅对开启 allowDynamicResolution 的相机、且平台支持时生效）。
    /// HDRP / URP 的动态分辨率走各自管线：HDRP 用 <c>DynamicResolutionHandler.SetDynamicResScaler(() =&gt; quality.RenderScale * 100f, ReturnsPercentage)</c>，
    /// URP 写 <c>UniversalRenderPipelineAsset.renderScale</c>，由业务注册自己的 <see cref="IQualityApplier"/>，并关掉 <see cref="ApplyRenderScale"/>。
    /// </summary>
    public sealed class UnityQualityApplier : IQualityApplier
    {
        public bool ApplyShadowDistance = true;
        public bool ApplyLodBias = true;
        public bool ApplyTextureMipLimit = true;
        public bool ApplyTargetFrameRate = true;

        // Display knobs are opt-in: enabling them by default would silently override a project's existing
        // QualitySettings (VSync, MSAA, anisotropic filtering) after a package upgrade.
        public bool ApplyVSyncCount = false;
        public bool ApplyAntiAliasing = false;
        public bool ApplyAnisotropicMode = false;
        public bool ApplyRenderScale = true;

        public void OnQualityChanged(IQualityManager quality, QualityChange change)
        {
            if (quality == null) return;

            if ((change & QualityChange.Level) != 0)
            {
                if (ApplyShadowDistance && quality.HasKnob(QualityKnobs.ShadowDistance))
                    QualitySettings.shadowDistance = quality.GetKnob(QualityKnobs.ShadowDistance);
                if (ApplyLodBias && quality.HasKnob(QualityKnobs.LodBias))
                    QualitySettings.lodBias = quality.GetKnob(QualityKnobs.LodBias);
                if (ApplyTextureMipLimit && quality.HasKnob(QualityKnobs.TextureMipLimit))
                    QualitySettings.globalTextureMipmapLimit = Mathf.RoundToInt(quality.GetKnob(QualityKnobs.TextureMipLimit));
                if (ApplyTargetFrameRate && quality.HasKnob(QualityKnobs.TargetFrameRate))
                    Application.targetFrameRate = Mathf.RoundToInt(quality.GetKnob(QualityKnobs.TargetFrameRate));
                if (ApplyVSyncCount && quality.HasKnob(QualityKnobs.VSyncCount))
                    QualitySettings.vSyncCount = QualityKnobs.ClampVSyncCount(Mathf.RoundToInt(quality.GetKnob(QualityKnobs.VSyncCount)));
                if (ApplyAntiAliasing && quality.HasKnob(QualityKnobs.AntiAliasing))
                    QualitySettings.antiAliasing = QualityKnobs.NormalizeAntiAliasingSamples(Mathf.RoundToInt(quality.GetKnob(QualityKnobs.AntiAliasing)));
                if (ApplyAnisotropicMode && quality.HasKnob(QualityKnobs.AnisotropicMode))
                    QualitySettings.anisotropicFiltering = (AnisotropicFiltering)QualityKnobs.ClampAnisotropicMode(Mathf.RoundToInt(quality.GetKnob(QualityKnobs.AnisotropicMode)));
            }

            if (ApplyRenderScale && (change & (QualityChange.Level | QualityChange.RenderScale)) != 0)
            {
                float scale = quality.RenderScale;
                ScalableBufferManager.ResizeBuffers(scale, scale);
            }
        }

        /// <summary>
        /// 安全应用桌面/主机端显示分辨率、全屏模式与可选垂直同步开关。
        /// </summary>
        /// <param name="width">水平像素分辨率（必须 &gt; 0）。</param>
        /// <param name="height">垂直像素分辨率（必须 &gt; 0）。</param>
        /// <param name="mode">Unity 全屏/无边框窗口/窗口化模式。</param>
        /// <param name="vSyncCount">垂直同步间隔（&gt;= 0 时写入 <see cref="QualitySettings.vSyncCount"/>；传负数保持不变）。</param>
        public static void SetDisplayMode(int width, int height, FullScreenMode mode, int vSyncCount = -1)
        {
            if (width <= 0) throw new ArgumentOutOfRangeException(nameof(width), "Display width must be > 0.");
            if (height <= 0) throw new ArgumentOutOfRangeException(nameof(height), "Display height must be > 0.");

            if (vSyncCount >= 0)
            {
                QualitySettings.vSyncCount = QualityKnobs.ClampVSyncCount(vSyncCount);
            }

            Screen.SetResolution(width, height, mode);
        }
    }
}
