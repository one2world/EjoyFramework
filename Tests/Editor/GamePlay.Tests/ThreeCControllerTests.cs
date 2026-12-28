using EjoyFramework.GamePlay.ThreeC;
using NUnit.Framework;

namespace EjoyFramework.GamePlay.Tests
{
    public sealed class ThreeCControllerTests
    {
        [TestCase(float.NaN)]
        [TestCase(float.PositiveInfinity)]
        public void NonFiniteFrame_DoesNotPoisonMotorOrCamera(float invalid)
        {
            Assert.Throws<System.ArgumentException>(() => new OrbitCameraController(initialDistance: invalid));
            var motor = new ThirdPersonMotor();
            var camera = new OrbitCameraController();
            var start = camera.State;
            Assert.AreEqual(start, camera.Step(default, invalid));
            Assert.AreEqual(default(ThreeCVector3), motor.Step(default, default, 0, invalid).Displacement);
            var control = new PlayerControlFrame(1, invalid, 0, invalid, invalid, invalid, false, false);
            Assert.AreEqual(start, camera.Step(control, .1f));
            Assert.AreEqual(default(ThreeCVector3), motor.Step(control, default, invalid, .1f).Displacement);
        }

        [Test]
        public void PausedMotor_PreservesVelocityWithoutDisplacement()
        {
            var motor = new ThirdPersonMotor();
            var moving = motor.Step(default, default, 0, 0.1f);
            var paused = motor.Step(default, default, 0, 0);
            Assert.AreEqual(moving.Velocity, paused.Velocity);
            Assert.AreEqual(0f, paused.Displacement.Y);
        }

        [Test]
        public void Motor_UsesCameraRelativeForward()
        {
            var motor = new ThirdPersonMotor(walkSpeed: 4f, acceleration: 100f);
            var control = new PlayerControlFrame(1, 0f, 1f, 0f, 0f, 0f, false, false);
            var feedback = new CharacterMotorFeedback(true);

            CharacterMotorStep step = motor.Step(in control, in feedback, 90f, 0.1f);

            Assert.That(step.Velocity.X, Is.EqualTo(4f).Within(0.001f));
            Assert.That(step.Velocity.Z, Is.EqualTo(0f).Within(0.001f));
        }

        [Test]
        public void Motor_JumpAndGravityAreBounded()
        {
            var motor = new ThirdPersonMotor(jumpHeight: 2f, gravity: 20f, terminalVelocity: 30f);
            var jump = new PlayerControlFrame(1, 0f, 0f, 0f, 0f, 0f, true, false);
            var grounded = new CharacterMotorFeedback(true);
            CharacterMotorStep first = motor.Step(in jump, in grounded, 0f, 0.02f);
            Assert.That(first.Velocity.Y, Is.GreaterThan(0f));

            var idle = new PlayerControlFrame(2, 0f, 0f, 0f, 0f, 0f, false, false);
            var airborne = new CharacterMotorFeedback(false);
            CharacterMotorStep current = first;
            for (int i = 0; i < 200; i++)
                current = motor.Step(in idle, in airborne, 0f, 0.02f);

            Assert.That(current.Velocity.Y, Is.EqualTo(-30f).Within(0.001f));
        }

        [Test]
        public void Camera_ClampsPitchAndDistance()
        {
            var camera = new OrbitCameraController(initialDistance: 5f);
            var control = new PlayerControlFrame(1, 0f, 0f, 0f, -1f, 1f, false, false);
            OrbitCameraState state = default;
            for (int i = 0; i < 100; i++)
                state = camera.Step(in control, 0.1f);

            Assert.That(state.Pitch, Is.EqualTo(75f));
            Assert.That(state.Distance, Is.EqualTo(1.5f));
        }

        [Test]
        public void FirstPersonCamera_DampsSprintAndAdsFov_AndSettlesRecoilSpring()
        {
            var fp = new FirstPersonCameraController(baseFov: 90f, sprintFovMultiplier: 1.1f, defaultAdsFov: 60f, fovSmoothTime: 0.05f);
            fp.ApplyRecoilImpulse(pitchUpDegrees: 30f, yawSideDegrees: 8f, rollDegrees: 4f, kickbackZ: -0.2f);

            var kicked = fp.Step(0f, 0f, isSprinting: false, isAiming: true, deltaSeconds: 0.016f);
            Assert.That(kicked.EffectivePitch, Is.LessThan(0f), "Upward recoil kick produces negative Unity X pitch.");
            Assert.That(kicked.LocalPositionOffset.Z, Is.LessThan(0f));
            Assert.That(kicked.FieldOfView, Is.LessThan(90f));

            FirstPersonCameraState settled = default;
            for (int i = 0; i < 120; i++)
            {
                settled = fp.Step(0f, 0f, isSprinting: false, isAiming: true, deltaSeconds: 0.016f);
            }
            Assert.That(settled.EffectivePitch, Is.EqualTo(0f).Within(0.05f));
            Assert.That(settled.FieldOfView, Is.EqualTo(60f).Within(0.1f));

            for (int i = 0; i < 120; i++)
            {
                settled = fp.Step(0f, 0f, isSprinting: true, isAiming: false, deltaSeconds: 0.016f);
            }
            Assert.That(settled.FieldOfView, Is.EqualTo(99f).Within(0.1f));
        }

        [Test]
        public void SpectatorFreeFlyAndCarousel_AdvanceAndWrapCleanly()
        {
            var fly = new SpectatorFreeFlyMotor(baseSpeed: 10f, boostMultiplier: 2f, acceleration: 200f);
            var p = fly.Step(moveRight: 0f, moveForward: 1f, moveUp: 0f, lookYawDeltaDegrees: 0f, lookPitchDeltaDegrees: 0f, boostHeld: true, deltaSeconds: 0.1f);
            Assert.That(p.Position.Z, Is.GreaterThan(1f));

            var carousel = new SpectatorFixedPointCarousel { AutoCycleIntervalSeconds = 1f };
            carousel.AddPoint(new SpectatorCameraPose(new ThreeCVector3(1f, 2f, 3f), 0f, 0f, 90f));
            carousel.AddPoint(new SpectatorCameraPose(new ThreeCVector3(4f, 5f, 6f), 90f, 10f, 80f));
            Assert.That(carousel.CurrentIndex, Is.EqualTo(0));
            Assert.That(carousel.Next().Yaw, Is.EqualTo(90f));
            Assert.That(carousel.Next().Yaw, Is.EqualTo(0f));
            Assert.That(carousel.Step(1.1f).Yaw, Is.EqualTo(90f));
        }
    }
}
