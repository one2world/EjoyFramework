//------------------------------------------------------------
// EjoyGame Framework Tests
// Copyright (c) 2024-2026 EjoyGame. All rights reserved.
//------------------------------------------------------------

using EjoyFramework.Core.Unity;
using NUnit.Framework;
using UnityEngine;

namespace EjoyFramework.Tests
{
    [TestFixture]
    public sealed class WorldToScreenIndicatorProjectorTests
    {
        private static Matrix4x4 MakeStandardWorldToClip()
        {
            // Camera at origin looking down +Z (OpenGL/Clip convention via Matrix4x4.Perspective; Unity camera view flips Z, so construct standard view looking +Z)
            Matrix4x4 view = Matrix4x4.Scale(new Vector3(1f, 1f, -1f));
            Matrix4x4 proj = Matrix4x4.Perspective(90f, 16f / 9f, 0.1f, 1000f);
            return proj * view;
        }

        [Test]
        public void Project_HandlesOnScreen_OffScreenSafeMargin_AndBehindCameraFlip()
        {
            Matrix4x4 vp = MakeStandardWorldToClip();
            Vector2 canvasSize = new Vector2(1920f, 1080f);
            Vector2 margin = new Vector2(60f, 50f);
            float boundX = 960f - 60f; // 900
            float boundY = 540f - 50f; // 490

            // 1) Dead-center target in front of camera
            var center = WorldToScreenIndicatorProjector.Project(new Vector3(0f, 0f, 20f), in vp, canvasSize, margin);
            Assert.IsTrue(center.IsInFront);
            Assert.IsTrue(center.IsOnScreen);
            Assert.AreEqual(0f, center.CanvasPosition.x, 1e-2f);
            Assert.AreEqual(0f, center.CanvasPosition.y, 1e-2f);

            // 2) Far-right target in front of camera -> clamped to +boundX
            var farRight = WorldToScreenIndicatorProjector.Project(new Vector3(200f, 0f, 10f), in vp, canvasSize, margin);
            Assert.IsTrue(farRight.IsInFront);
            Assert.IsFalse(farRight.IsOnScreen);
            Assert.AreEqual(boundX, farRight.ClampedCanvasPosition.x, 1e-2f);
            Assert.AreEqual(0f, farRight.EdgeAngleDegrees, 1e-2f);

            // 3) Target behind camera (z = -15, slightly right x = +5) -> must NOT appear on screen and must clamp to right edge (+boundX), NOT inverted left!
            var behindRight = WorldToScreenIndicatorProjector.Project(new Vector3(5f, 0f, -15f), in vp, canvasSize, margin);
            Assert.IsFalse(behindRight.IsInFront);
            Assert.IsFalse(behindRight.IsOnScreen);
            Assert.AreEqual(boundX, behindRight.ClampedCanvasPosition.x, 1e-2f);
            Assert.AreEqual(0f, behindRight.EdgeAngleDegrees, 1e-2f);

            // 4) Target behind camera and above (z = -15, y = +8) -> clamps to top safe edge (+boundY)
            var behindTop = WorldToScreenIndicatorProjector.Project(new Vector3(0f, 8f, -15f), in vp, canvasSize, margin);
            Assert.IsFalse(behindTop.IsInFront);
            Assert.IsFalse(behindTop.IsOnScreen);
            Assert.AreEqual(boundY, behindTop.ClampedCanvasPosition.y, 1e-2f);
            Assert.AreEqual(90f, behindTop.EdgeAngleDegrees, 1e-2f);
        }
    }
}
