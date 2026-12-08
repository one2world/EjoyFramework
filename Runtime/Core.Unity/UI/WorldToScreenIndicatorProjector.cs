//------------------------------------------------------------
// EjoyGame Framework
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using UnityEngine;

namespace EjoyFramework.Core.Unity
{
    /// <summary>
    /// 3D 世界目标向 UI Canvas 投影结果（供据点标记、队友/敌人姓名牌与屏外方向箭头统一复用 — 对齐 UI03）。
    /// </summary>
    public readonly struct WorldIndicatorProjection
    {
        /// <summary>以 Canvas 中心为原点的原始投影坐标（屏内直接使用）。</summary>
        public Vector2 CanvasPosition { get; }

        /// <summary>按安全边距钳制在视口矩形内/边缘上的坐标（屏内等于 <see cref="CanvasPosition"/>，屏外或背后吸附在安全框边缘）。</summary>
        public Vector2 ClampedCanvasPosition { get; }

        /// <summary>目标是否位于相机前方（clip.w &gt; 0）。</summary>
        public bool IsInFront { get; }

        /// <summary>目标是否位于相机前方且落在安全边距矩形内部。</summary>
        public bool IsOnScreen { get; }

        /// <summary>从屏幕中心指向目标方向的平面角度（度，+X 为 0°，逆时针为正，可直接赋给箭头 UI Z 轴欧拉角）。</summary>
        public float EdgeAngleDegrees { get; }

        /// <summary>相机裁剪空间深度 w。</summary>
        public float ClipDepth { get; }

        public WorldIndicatorProjection(
            Vector2 canvasPosition,
            Vector2 clampedCanvasPosition,
            bool isInFront,
            bool isOnScreen,
            float edgeAngleDegrees,
            float clipDepth)
        {
            CanvasPosition = canvasPosition;
            ClampedCanvasPosition = clampedCanvasPosition;
            IsInFront = isInFront;
            IsOnScreen = isOnScreen;
            EdgeAngleDegrees = edgeAngleDegrees;
            ClipDepth = clipDepth;
        }
    }

    /// <summary>
    /// 通用 3D 世界目标屏幕/屏外边缘指示投影器（对齐 UI03）。
    /// 正确处理相机背后目标（<c>w &lt;= 0</c> 翻转方向并吸附屏幕边缘），零 GC 分配。
    /// </summary>
    public static class WorldToScreenIndicatorProjector
    {
        public static WorldIndicatorProjection Project(
            Vector3 worldPosition,
            Camera camera,
            Vector2 canvasSize,
            Vector2 safeMargin = default)
        {
            if (camera == null)
            {
                return default;
            }
            Matrix4x4 worldToClip = camera.projectionMatrix * camera.worldToCameraMatrix;
            return Project(worldPosition, in worldToClip, canvasSize, safeMargin);
        }

        public static WorldIndicatorProjection Project(
            Vector3 worldPosition,
            in Matrix4x4 worldToClipMatrix,
            Vector2 canvasSize,
            Vector2 safeMargin = default)
        {
            float halfW = Mathf.Max(1f, canvasSize.x * 0.5f);
            float halfH = Mathf.Max(1f, canvasSize.y * 0.5f);
            float boundX = Mathf.Max(1f, halfW - Mathf.Max(0f, safeMargin.x));
            float boundY = Mathf.Max(1f, halfH - Mathf.Max(0f, safeMargin.y));

            Vector4 clip = worldToClipMatrix * new Vector4(worldPosition.x, worldPosition.y, worldPosition.z, 1f);
            bool inFront = clip.w > 1e-4f;

            if (inFront)
            {
                float invW = 1f / clip.w;
                float ndcX = clip.x * invW;
                float ndcY = clip.y * invW;
                Vector2 canvasPos = new Vector2(ndcX * halfW, ndcY * halfH);

                bool insideSafeBox = Mathf.Abs(canvasPos.x) <= boundX && Mathf.Abs(canvasPos.y) <= boundY;
                float angle = canvasPos.sqrMagnitude > 1e-6f
                    ? Mathf.Atan2(canvasPos.y, canvasPos.x) * Mathf.Rad2Deg
                    : 90f;

                if (insideSafeBox)
                {
                    return new WorldIndicatorProjection(canvasPos, canvasPos, true, true, angle, clip.w);
                }

                Vector2 clamped = ClampRayToBox(canvasPos, boundX, boundY);
                return new WorldIndicatorProjection(canvasPos, clamped, true, false, angle, clip.w);
            }
            else
            {
                // 目标在相机背后（clip.w <= 0）：透视除法前的 clip.x / clip.y 已携带正确的相机右/上方向符号，
                // 直接跳过除以负 w 的反转步骤并沿该方向射线吸附到安全框边缘。
                Vector2 behindDir = new Vector2(clip.x, clip.y);
                if (behindDir.sqrMagnitude < 1e-6f)
                {
                    behindDir = new Vector2(0f, -1f);
                }
                float angle = Mathf.Atan2(behindDir.y, behindDir.x) * Mathf.Rad2Deg;
                Vector2 clamped = ClampRayToBox(behindDir, boundX, boundY);
                return new WorldIndicatorProjection(clamped, clamped, false, false, angle, clip.w);
            }
        }

        private static Vector2 ClampRayToBox(Vector2 directionFromCenter, float boundX, float boundY)
        {
            float absX = Mathf.Abs(directionFromCenter.x);
            float absY = Mathf.Abs(directionFromCenter.y);
            if (absX < 1e-6f && absY < 1e-6f)
            {
                return new Vector2(0f, -boundY);
            }

            float scaleX = absX > 1e-6f ? boundX / absX : float.PositiveInfinity;
            float scaleY = absY > 1e-6f ? boundY / absY : float.PositiveInfinity;
            float scale = Mathf.Min(scaleX, scaleY);
            return new Vector2(directionFromCenter.x * scale, directionFromCenter.y * scale);
        }
    }
}
