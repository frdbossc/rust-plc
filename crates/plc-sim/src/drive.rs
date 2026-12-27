//! Physics and CiA 402 state-machine simulator for a single servo axis.
//!
//! Enforces realistic Cyclic Synchronous Position (`CSP / 0x08`) behavior:
//! un-interpolated step jumps exceeding `max_following_error` immediately trip
//! CiA 402 fault `0x8611` (Following Error), requiring smooth cyclic S-curve
//! interpolation from the PLC motion kernel just like physical EtherCAT drives.

use plc_core::{AxisCommand, AxisFeedback, DriveMode, DriveState};

#[derive(Copy, Clone, Debug)]
pub struct SimDriveConfig {
    /// Maximum simulated physical velocity in counts/s.
    pub max_velocity: f64,
    /// Maximum simulated physical acceleration in counts/s^2.
    pub max_accel: f64,
    /// Position tracking loop gain (`1/s`).
    pub pos_kp: f64,
    /// Maximum allowed following error in `CSP (0x08)` mode before tripping `0x8611`.
    pub max_following_error: f64,
}

impl Default for SimDriveConfig {
    fn default() -> Self {
        Self {
            max_velocity: 260_000.0,
            max_accel: 1_500_000.0,
            pos_kp: 60.0,
            max_following_error: 5_000.0,
        }
    }
}

#[derive(Clone, Debug)]
pub struct SimulatedDrive {
    cfg: SimDriveConfig,
    state: DriveState,
    mode: DriveMode,
    position: f64,
    velocity: f64,
    torque_permille: i16,
    error_code: u16,
    prev_control_word: u16,
}

impl SimulatedDrive {
    pub fn new(cfg: SimDriveConfig) -> Self {
        Self {
            cfg,
            state: DriveState::SwitchOnDisabled,
            mode: DriveMode::CyclicSyncPosition,
            position: 0.0,
            velocity: 0.0,
            torque_permille: 0,
            error_code: 0,
            prev_control_word: 0,
        }
    }

    /// Injects a drive fault (e.g., `0x2310` overcurrent or `0x8611` following error).
    pub fn inject_fault(&mut self, error_code: u16) {
        self.error_code = error_code;
        self.state = DriveState::Fault;
        self.velocity = 0.0;
        self.torque_permille = 0;
    }

    pub fn safe_disable(&mut self) {
        if self.state != DriveState::Fault {
            self.state = DriveState::SwitchOnDisabled;
        }
        self.velocity = 0.0;
        self.torque_permille = 0;
    }

    pub fn state(&self) -> DriveState {
        self.state
    }

    pub fn position(&self) -> i32 {
        self.position.round() as i32
    }

    pub fn feedback(&self) -> AxisFeedback {
        AxisFeedback {
            status_word: encode_status_word(self.state),
            mode_display: self.mode as i8,
            actual_position: self.position.round() as i32,
            actual_velocity: self.velocity.round() as i32,
            actual_torque: self.torque_permille,
            error_code: self.error_code,
        }
    }

    /// Advances the CiA 402 state machine and motion dynamics by `dt_secs`.
    pub fn step(&mut self, cmd: &AxisCommand, dt_secs: f64) {
        let cw = cmd.control_word;
        let reset_rising = (cw & 0x0080) != 0 && (self.prev_control_word & 0x0080) == 0;
        self.prev_control_word = cw;

        self.mode = DriveMode::from_i8(cmd.mode_of_op);

        // State transitions per CiA 402 controlword bit decoding.
        match self.state {
            DriveState::Fault => {
                if reset_rising {
                    self.error_code = 0;
                    self.state = DriveState::SwitchOnDisabled;
                }
            }
            DriveState::SwitchOnDisabled => {
                if (cw & 0x0007) == 0x0006 {
                    self.state = DriveState::ReadyToSwitchOn;
                }
            }
            DriveState::ReadyToSwitchOn => {
                if (cw & 0x000F) == 0x0007 || (cw & 0x000F) == 0x000F {
                    self.state = DriveState::SwitchedOn;
                } else if (cw & 0x0002) == 0 {
                    self.state = DriveState::SwitchOnDisabled;
                }
            }
            DriveState::SwitchedOn => {
                if (cw & 0x000F) == 0x000F {
                    self.state = DriveState::OperationEnabled;
                } else if (cw & 0x0007) == 0x0006 {
                    self.state = DriveState::ReadyToSwitchOn;
                } else if (cw & 0x0002) == 0 {
                    self.state = DriveState::SwitchOnDisabled;
                }
            }
            DriveState::OperationEnabled => {
                if (cw & 0x0006) == 0x0002 {
                    self.state = DriveState::QuickStopActive;
                } else if (cw & 0x000F) == 0x0007 {
                    self.state = DriveState::SwitchedOn;
                } else if (cw & 0x0007) == 0x0006 {
                    self.state = DriveState::ReadyToSwitchOn;
                } else if (cw & 0x0002) == 0 {
                    self.state = DriveState::SwitchOnDisabled;
                }
            }
            DriveState::QuickStopActive => {
                if (cw & 0x000F) == 0x000F {
                    self.state = DriveState::OperationEnabled;
                } else if self.velocity.abs() < 10.0 || (cw & 0x0002) == 0 {
                    self.state = DriveState::SwitchOnDisabled;
                }
            }
            _ => {
                self.state = DriveState::SwitchOnDisabled;
            }
        }

        if dt_secs <= 0.0 {
            return;
        }

        // Motion physics update.
        let prev_vel = self.velocity;
        match self.state {
            DriveState::OperationEnabled => {
                let desired_vel = match self.mode {
                    DriveMode::CyclicSyncPosition => {
                        let err = cmd.target_position as f64 - self.position;
                        if err.abs() > self.cfg.max_following_error {
                            // Real CSP servo amplifier behavior: un-interpolated step jump
                            // trips CiA 402 Following Error (0x8611)!
                            self.inject_fault(0x8611);
                            return;
                        }
                        // Velocity feedforward (0x60FF) + proportional position loop
                        let v_ff = cmd.target_velocity as f64;
                        (v_ff + err * self.cfg.pos_kp)
                            .clamp(-self.cfg.max_velocity, self.cfg.max_velocity)
                    }
                    DriveMode::ProfilePosition => {
                        let err = cmd.target_position as f64 - self.position;
                        let prop_vel = err * 18.0;
                        let brake_limit = (2.0 * 0.75 * self.cfg.max_accel * err.abs()).sqrt();
                        let max_v = self.cfg.max_velocity.min(brake_limit);
                        prop_vel.clamp(-max_v, max_v)
                    }
                    DriveMode::CyclicSyncVelocity | DriveMode::ProfileVelocity => {
                        (cmd.target_velocity as f64)
                            .clamp(-self.cfg.max_velocity, self.cfg.max_velocity)
                    }
                    DriveMode::CyclicSyncTorque => {
                        let accel = (cmd.target_torque as f64 / 1000.0) * self.cfg.max_accel;
                        (self.velocity + accel * dt_secs)
                            .clamp(-self.cfg.max_velocity, self.cfg.max_velocity)
                    }
                    _ => 0.0,
                };
                let max_dv = self.cfg.max_accel * dt_secs;
                let dv = (desired_vel - self.velocity).clamp(-max_dv, max_dv);
                self.velocity += dv;
                self.position += self.velocity * dt_secs;
            }
            DriveState::QuickStopActive => {
                let max_dv = self.cfg.max_accel * 2.0 * dt_secs;
                let dv = (-self.velocity).clamp(-max_dv, max_dv);
                self.velocity += dv;
                self.position += self.velocity * dt_secs;
            }
            _ => {
                self.velocity *= 0.85;
                if self.velocity.abs() < 1.0 {
                    self.velocity = 0.0;
                }
                self.position += self.velocity * dt_secs;
            }
        }

        let accel = (self.velocity - prev_vel) / dt_secs;
        let torque = (accel / self.cfg.max_accel) * 1000.0;
        self.torque_permille = torque.clamp(-3000.0, 3000.0) as i16;
    }
}

fn encode_status_word(state: DriveState) -> u16 {
    let base = 0x0200;
    match state {
        DriveState::NotReadyToSwitchOn => base,
        DriveState::SwitchOnDisabled => base | 0x0040,
        DriveState::ReadyToSwitchOn => base | 0x0021,
        DriveState::SwitchedOn => base | 0x0023,
        DriveState::OperationEnabled => base | 0x0027,
        DriveState::QuickStopActive => base | 0x0007,
        DriveState::FaultReactionActive => base | 0x000F,
        DriveState::Fault => base | 0x0008,
        DriveState::Unknown => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use plc_core::{
        AxisController, AxisMotionKernel, DriveState, McMoveAbsolute, McPower, MotionLimits,
    };

    #[test]
    fn raw_step_jump_in_csp_trips_0x8611_following_error() {
        let mut drive = SimulatedDrive::new(SimDriveConfig::default());
        let mut ctrl = AxisController::new();

        // Enable drive at 0 first
        for _ in 0..10 {
            let fb = drive.feedback();
            let cw = ctrl.next_control_word(true, false, false, &fb);
            drive.step(
                &AxisCommand {
                    control_word: cw,
                    mode_of_op: DriveMode::CyclicSyncPosition as i8,
                    target_position: 0,
                    ..AxisCommand::default()
                },
                0.001,
            );
        }
        assert_eq!(drive.state(), DriveState::OperationEnabled);

        // Now send an un-interpolated 40,000-count step jump -> MUST fault with 0x8611!
        let fb = drive.feedback();
        let cw = ctrl.next_control_word(true, false, false, &fb);
        drive.step(
            &AxisCommand {
                control_word: cw,
                mode_of_op: DriveMode::CyclicSyncPosition as i8,
                target_position: 40_000,
                ..AxisCommand::default()
            },
            0.001,
        );
        assert_eq!(drive.state(), DriveState::Fault);
        assert_eq!(drive.feedback().error_code, 0x8611);
    }

    #[test]
    fn scurve_interpolated_move_tracks_cleanly_in_csp_without_fault() {
        let mut drive = SimulatedDrive::new(SimDriveConfig::default());
        let limits = MotionLimits {
            max_velocity: 140_000.0,
            max_accel: 500_000.0,
            max_decel: 500_000.0,
            max_jerk: 4_000_000.0,
        };
        let mut axis = AxisMotionKernel::new(limits);
        let mut power = McPower::new();
        let mut move_abs = McMoveAbsolute::new();

        let mut started_move = false;
        for _ in 0..1600 {
            let fb = drive.feedback();
            let cmd = power.call(&mut axis, true, false, false, &fb, 0.001);
            if power.status {
                move_abs.call(&mut axis, true, 40_000.0, limits);
                started_move = true;
            }
            drive.step(&cmd, 0.001);
            assert_ne!(
                drive.state(),
                DriveState::Fault,
                "unexpected fault 0x{:04X}",
                drive.feedback().error_code
            );
        }

        assert!(started_move);
        assert!(move_abs.done);
        assert!((drive.position() - 40_000).abs() <= 5);
    }

    #[test]
    fn simulated_drive_fault_and_reset() {
        let mut drive = SimulatedDrive::new(SimDriveConfig::default());
        let mut ctrl = AxisController::new();
        drive.inject_fault(0x2310);
        assert_eq!(drive.state(), DriveState::Fault);

        let mut cmd = AxisCommand::default();
        for _ in 0..5 {
            let fb = drive.feedback();
            cmd.control_word = ctrl.next_control_word(false, false, true, &fb);
            drive.step(&cmd, 0.001);
        }
        assert_eq!(drive.state(), DriveState::SwitchOnDisabled);
        assert_eq!(drive.feedback().error_code, 0);
    }
}
