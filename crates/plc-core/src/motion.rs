//! `#![no_std]` Jerk-limited S-curve trajectory generator and PLCopen Motion
//! Control function blocks (`McPower`, `McHome`, `McMoveAbsolute`,
//! `McMoveVelocity`, `McStop`) for Cyclic Synchronous Position (`CSP / 0x08`)
//! and Cyclic Synchronous Velocity (`CSV / 0x09`) CiA 402 servo drives.

use crate::cia402::{decode_status_word, AxisController, DriveState};
use crate::types::{AxisCommand, AxisFeedback, DriveMode};

/// IEEE-754 hardware-free square root accurate to 53-bit `f64` machine precision
/// (works in pure `#![no_std]` without `libm` or `std`).
#[inline]
pub fn sqrt_f64(x: f64) -> f64 {
    if x.is_nan() || x < 0.0 {
        return f64::NAN;
    }
    if x == 0.0 || !x.is_finite() {
        return x;
    }
    // Initial seed via IEEE-754 exponent halving.
    let seed_bits = (x.to_bits() >> 1) + (0x3ff0_0000_0000_0000_u64 >> 1);
    let mut y = f64::from_bits(seed_bits);
    // 6 Newton-Raphson steps achieve < 1 ULP across full f64 range.
    for _ in 0..6 {
        y = 0.5 * (y + x / y);
    }
    y
}

/// IEEE-754 hardware-free cube root accurate to 53-bit `f64` machine precision
/// (works in pure `#![no_std]` without `libm` or `std`).
#[inline]
pub fn cbrt_f64(x: f64) -> f64 {
    if x.is_nan() || x == 0.0 || !x.is_finite() {
        return x;
    }
    let sign = if x < 0.0 { -1.0 } else { 1.0 };
    let ax = x.abs();
    // IEEE-754 biased exponent division by 3 seed: (bits / 3) + (2/3)*bias
    let seed_bits = (ax.to_bits() / 3) + 0x2a9f_7893_0000_0000_u64;
    let mut y = f64::from_bits(seed_bits);
    for _ in 0..7 {
        y = (2.0 * y + ax / (y * y)) / 3.0;
    }
    sign * y
}

/// Kinematic constraints for an interpolated servo axis (in drive counts & seconds).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct MotionLimits {
    pub max_velocity: f64,
    pub max_accel: f64,
    pub max_decel: f64,
    pub max_jerk: f64,
}

impl Default for MotionLimits {
    fn default() -> Self {
        Self {
            max_velocity: 150_000.0,
            max_accel: 500_000.0,
            max_decel: 500_000.0,
            max_jerk: 4_000_000.0,
        }
    }
}

impl MotionLimits {
    #[inline]
    pub fn sanitized(self) -> Self {
        Self {
            max_velocity: if self.max_velocity > 1.0 {
                self.max_velocity
            } else {
                1.0
            },
            max_accel: if self.max_accel > 1.0 {
                self.max_accel
            } else {
                1.0
            },
            max_decel: if self.max_decel > 1.0 {
                self.max_decel
            } else {
                1.0
            },
            max_jerk: if self.max_jerk > 1.0 {
                self.max_jerk
            } else {
                1.0
            },
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum PlannerMode {
    Idle,
    Position,
    Velocity,
    Stopping,
}

/// Online 3rd-order jerk-limited S-curve trajectory generator.
///
/// Generates cycle-by-cycle `(position, velocity, acceleration, jerk)` setpoints
/// suitable for real EtherCAT CiA 402 `CSP (0x08)` servo drives without step jumps.
#[derive(Copy, Clone, Debug)]
pub struct SCurvePlanner {
    pub pos: f64,
    pub vel: f64,
    pub acc: f64,
    pub jerk: f64,
    target_pos: f64,
    target_vel: f64,
    limits: MotionLimits,
    mode: PlannerMode,
}

impl Default for SCurvePlanner {
    fn default() -> Self {
        Self::new(0.0, MotionLimits::default())
    }
}

impl SCurvePlanner {
    pub const fn new(initial_pos: f64, limits: MotionLimits) -> Self {
        Self {
            pos: initial_pos,
            vel: 0.0,
            acc: 0.0,
            jerk: 0.0,
            target_pos: initial_pos,
            target_vel: 0.0,
            limits,
            mode: PlannerMode::Idle,
        }
    }

    /// Synchronizes internal planner state to the drive's actual encoder position
    /// while disabled or faulted (guarantees bumpless enable).
    #[inline]
    pub fn sync_to_actual(&mut self, actual_pos: f64) {
        self.pos = actual_pos;
        self.vel = 0.0;
        self.acc = 0.0;
        self.jerk = 0.0;
        self.target_pos = actual_pos;
        self.target_vel = 0.0;
        self.mode = PlannerMode::Idle;
    }

    #[inline]
    pub fn command_position(&mut self, target_pos: f64, limits: MotionLimits) {
        self.target_pos = target_pos;
        self.limits = limits.sanitized();
        self.mode = PlannerMode::Position;
    }

    #[inline]
    pub fn command_velocity(&mut self, target_vel: f64, limits: MotionLimits) {
        let lim = limits.sanitized();
        self.target_vel = target_vel.clamp(-lim.max_velocity, lim.max_velocity);
        self.limits = lim;
        self.mode = PlannerMode::Velocity;
    }

    #[inline]
    pub fn command_stop(&mut self, decel: f64, jerk: f64) {
        self.limits.max_decel = if decel > 1.0 { decel } else { 1.0 };
        self.limits.max_jerk = if jerk > 1.0 { jerk } else { 1.0 };
        self.target_vel = 0.0;
        self.mode = PlannerMode::Stopping;
    }

    #[inline]
    pub fn is_settled_at_target(&self) -> bool {
        self.mode == PlannerMode::Position
            && (self.target_pos - self.pos).abs() < 1.0
            && self.vel.abs() < 10.0
    }

    #[inline]
    pub fn is_stopped(&self) -> bool {
        self.vel.abs() < 5.0 && self.acc.abs() < 50.0
    }

    /// Advances the 3rd-order S-curve state by `dt` seconds.
    #[inline]
    pub fn step(&mut self, dt: f64) {
        if dt <= 0.0 {
            return;
        }
        let lim = self.limits.sanitized();

        match self.mode {
            PlannerMode::Idle => {
                self.vel = 0.0;
                self.acc = 0.0;
                self.jerk = 0.0;
            }
            PlannerMode::Position => {
                let err = self.target_pos - self.pos;
                // Snap cleanly when converged within 1 encoder count & low velocity.
                if err.abs() < 1.0 && self.vel.abs() < 10.0 {
                    self.pos = self.target_pos;
                    self.vel = 0.0;
                    self.acc = 0.0;
                    self.jerk = 0.0;
                    return;
                }

                let dist = err.abs();
                let d_eff = lim.max_decel * 0.92;
                let j_eff = lim.max_jerk;

                // Two-stage finite-time S-curve braking envelope:
                // 1) High-speed decel + entry/exit jerk cushion (zero overshoot from cruise):
                let c = (d_eff * d_eff) / j_eff;
                let v_decel = (-c + sqrt_f64(c * c + 2.0 * d_eff * dist)).max(0.0);
                // 2) Finite-time cubic-jerk arrival in the final low-speed tail (eliminates exponential crawl):
                let v_tail = cbrt_f64(0.22 * j_eff * dist * dist).min(0.25 * c);
                let v_brake = v_decel.max(v_tail);
                let v_cap = v_brake.min(lim.max_velocity);
                let v_des = if err >= 0.0 { v_cap } else { -v_cap };

                self.track_velocity(v_des, &lim, dt);

                // Prevent discrete-step overshoot across the target coordinate.
                let new_err = self.target_pos - self.pos;
                if (err > 0.0 && new_err < 0.0 || err < 0.0 && new_err > 0.0)
                    && self.vel.abs() < d_eff * dt * 4.0
                {
                    self.pos = self.target_pos;
                    self.vel = 0.0;
                    self.acc = 0.0;
                    self.jerk = 0.0;
                }
            }
            PlannerMode::Velocity => {
                self.track_velocity(self.target_vel, &lim, dt);
            }
            PlannerMode::Stopping => {
                self.track_velocity(0.0, &lim, dt);
                if self.vel.abs() < 0.5 && self.acc.abs() < 5.0 {
                    self.vel = 0.0;
                    self.acc = 0.0;
                    self.jerk = 0.0;
                }
            }
        }
    }

    #[inline]
    fn track_velocity(&mut self, v_des: f64, lim: &MotionLimits, dt: f64) {
        let ev = v_des - self.vel;
        // Parabolic jerk-limited phase-portrait target acceleration:
        // a^2 = 2 * j_max * |v_des - v| ensures acceleration reaches 0 smoothly as v -> v_des.
        let a_mag = sqrt_f64(2.0 * lim.max_jerk * ev.abs());
        let a_raw = if ev >= 0.0 { a_mag } else { -a_mag };

        // Prevent discrete-step deadband chatter when within one jerk quantum of target velocity.
        let max_da = lim.max_jerk * dt;
        let a_deadbeat = ev / dt;
        let a_damped = if a_raw.abs() > a_deadbeat.abs() {
            a_deadbeat
        } else {
            a_raw
        };

        // Respect asymmetric acceleration vs deceleration bounds relative to direction of motion.
        let (neg_lim, pos_lim) = if self.vel >= 0.0 {
            (-lim.max_decel, lim.max_accel)
        } else {
            (-lim.max_accel, lim.max_decel)
        };
        let a_cmd = a_damped.clamp(neg_lim, pos_lim);

        let da = (a_cmd - self.acc).clamp(-max_da, max_da);
        let j = da / dt;

        let next_pos =
            self.pos + self.vel * dt + 0.5 * self.acc * dt * dt + (1.0 / 6.0) * j * dt * dt * dt;
        let next_vel = (self.vel + self.acc * dt + 0.5 * j * dt * dt)
            .clamp(-lim.max_velocity, lim.max_velocity);
        let next_acc = self.acc + da;

        self.pos = next_pos;
        self.vel = next_vel;
        self.acc = next_acc;
        self.jerk = j;
    }
}

/// Shared axis state manipulated by PLCopen Motion Control blocks (`MC_*`).
#[derive(Copy, Clone, Debug)]
pub struct AxisMotionKernel {
    pub planner: SCurvePlanner,
    cia402: AxisController,
    home_offset: i32,
    pub homed: bool,
    stop_locked: bool,
    active_move_id: u32,
    next_move_token: u32,
}

impl Default for AxisMotionKernel {
    fn default() -> Self {
        Self::new(MotionLimits::default())
    }
}

impl AxisMotionKernel {
    pub const fn new(default_limits: MotionLimits) -> Self {
        Self {
            planner: SCurvePlanner::new(0.0, default_limits),
            cia402: AxisController::new(),
            home_offset: 0,
            homed: false,
            stop_locked: false,
            active_move_id: 0,
            next_move_token: 1,
        }
    }

    pub fn drive_state(&self) -> DriveState {
        self.cia402.last_state()
    }

    pub fn is_powered(&self) -> bool {
        self.cia402.last_state() == DriveState::OperationEnabled
    }

    fn alloc_token(&mut self) -> u32 {
        let t = self.next_move_token;
        self.next_move_token = self.next_move_token.wrapping_add(1).max(1);
        self.active_move_id = t;
        t
    }

    /// Steps the trajectory generator and produces the cyclic CiA 402 `AxisCommand` PDO.
    #[inline]
    pub fn update_cyclic(
        &mut self,
        enable: bool,
        quick_stop: bool,
        reset_fault: bool,
        fb: &AxisFeedback,
        dt_secs: f64,
    ) -> AxisCommand {
        let cw = self
            .cia402
            .next_control_word(enable, quick_stop, reset_fault, fb);
        let state = decode_status_word(fb.status_word);

        if state != DriveState::OperationEnabled || quick_stop || !enable {
            // Keep setpoint synchronized to physical encoder while not actively powered.
            let logical_actual = (fb.actual_position - self.home_offset) as f64;
            self.planner.sync_to_actual(logical_actual);
            self.active_move_id = 0;
        } else {
            self.planner.step(dt_secs);
        }

        let raw_target_pos = (self.planner.pos + self.home_offset as f64) as i32;
        let raw_target_vel = self.planner.vel as i32;

        AxisCommand {
            control_word: cw,
            mode_of_op: DriveMode::CyclicSyncPosition as i8,
            target_position: raw_target_pos,
            target_velocity: raw_target_vel,
            target_torque: 0,
        }
    }
}

/// PLCopen `MC_Power` — controls CiA 402 power stage & reports readiness/faults.
#[derive(Copy, Clone, Debug, Default)]
pub struct McPower {
    pub status: bool,
    pub busy: bool,
    pub error: bool,
    pub error_id: u16,
}

impl McPower {
    pub const fn new() -> Self {
        Self {
            status: false,
            busy: false,
            error: false,
            error_id: 0,
        }
    }

    #[inline]
    pub fn call(
        &mut self,
        axis: &mut AxisMotionKernel,
        enable: bool,
        quick_stop: bool,
        reset_fault: bool,
        fb: &AxisFeedback,
        dt_secs: f64,
    ) -> AxisCommand {
        let cmd = axis.update_cyclic(enable, quick_stop, reset_fault, fb, dt_secs);
        let st = axis.drive_state();
        self.status = st == DriveState::OperationEnabled;
        self.error = st == DriveState::Fault || fb.error_code != 0;
        self.error_id = fb.error_code;
        self.busy = enable && !self.status && !self.error;
        cmd
    }
}

/// PLCopen `MC_Stop` — decelerates axis to zero velocity using jerk-limited ramp
/// and locks out new motion commands while `execute` remains `true`.
#[derive(Copy, Clone, Debug, Default)]
pub struct McStop {
    prev_exec: bool,
    active: bool,
    pub done: bool,
    pub busy: bool,
    pub error: bool,
}

impl McStop {
    pub const fn new() -> Self {
        Self {
            prev_exec: false,
            active: false,
            done: false,
            busy: false,
            error: false,
        }
    }

    #[inline]
    pub fn call(&mut self, axis: &mut AxisMotionKernel, execute: bool, decel: f64, jerk: f64) {
        let rising = execute && !self.prev_exec;
        self.prev_exec = execute;

        if rising {
            if !axis.is_powered() {
                self.error = true;
                self.busy = false;
                self.done = false;
                return;
            }
            axis.stop_locked = true;
            axis.active_move_id = 0;
            axis.planner.command_stop(decel, jerk);
            self.active = true;
            self.error = false;
            self.done = false;
        }

        if execute && self.active {
            axis.stop_locked = true;
            if axis.planner.is_stopped() {
                self.done = true;
                self.busy = false;
            } else {
                self.busy = true;
                self.done = false;
            }
        } else {
            if self.active {
                axis.stop_locked = false;
                self.active = false;
            }
            self.busy = false;
            self.done = false;
            if !execute {
                self.error = false;
            }
        }
    }
}

/// PLCopen `MC_MoveAbsolute` — jerk-limited S-curve point-to-point positioning.
#[derive(Copy, Clone, Debug, Default)]
pub struct McMoveAbsolute {
    prev_exec: bool,
    token: u32,
    pub done: bool,
    pub busy: bool,
    pub command_aborted: bool,
    pub error: bool,
}

impl McMoveAbsolute {
    pub const fn new() -> Self {
        Self {
            prev_exec: false,
            token: 0,
            done: false,
            busy: false,
            command_aborted: false,
            error: false,
        }
    }

    #[inline]
    pub fn call(
        &mut self,
        axis: &mut AxisMotionKernel,
        execute: bool,
        position: f64,
        limits: MotionLimits,
    ) {
        let rising = execute && !self.prev_exec;
        self.prev_exec = execute;

        if rising {
            if !axis.is_powered() || axis.stop_locked {
                self.error = true;
                self.busy = false;
                self.done = false;
                self.command_aborted = axis.stop_locked;
                self.token = 0;
                return;
            }
            self.token = axis.alloc_token();
            axis.planner.command_position(position, limits);
            self.done = false;
            self.busy = true;
            self.command_aborted = false;
            self.error = false;
        }

        if self.token != 0 {
            if !axis.is_powered() {
                self.busy = false;
                self.error = true;
                self.token = 0;
            } else if axis.active_move_id != self.token || axis.stop_locked {
                self.busy = false;
                self.command_aborted = true;
                self.token = 0;
            } else if axis.planner.is_settled_at_target() {
                self.busy = false;
                self.done = true;
                self.token = 0;
            }
        } else if !execute {
            self.done = false;
            self.command_aborted = false;
            self.error = false;
        }
    }
}

/// PLCopen `MC_MoveVelocity` — jerk-limited continuous velocity profiling.
#[derive(Copy, Clone, Debug, Default)]
pub struct McMoveVelocity {
    prev_exec: bool,
    token: u32,
    target_vel: f64,
    pub in_velocity: bool,
    pub busy: bool,
    pub command_aborted: bool,
    pub error: bool,
}

impl McMoveVelocity {
    pub const fn new() -> Self {
        Self {
            prev_exec: false,
            token: 0,
            target_vel: 0.0,
            in_velocity: false,
            busy: false,
            command_aborted: false,
            error: false,
        }
    }

    #[inline]
    pub fn call(
        &mut self,
        axis: &mut AxisMotionKernel,
        execute: bool,
        velocity: f64,
        limits: MotionLimits,
    ) {
        let rising = execute && !self.prev_exec;
        self.prev_exec = execute;

        if rising {
            if !axis.is_powered() || axis.stop_locked {
                self.error = true;
                self.busy = false;
                self.in_velocity = false;
                self.command_aborted = axis.stop_locked;
                self.token = 0;
                return;
            }
            self.token = axis.alloc_token();
            self.target_vel = velocity.clamp(-limits.max_velocity, limits.max_velocity);
            axis.planner.command_velocity(self.target_vel, limits);
            self.busy = true;
            self.in_velocity = false;
            self.command_aborted = false;
            self.error = false;
        }

        if self.token != 0 {
            if !axis.is_powered() {
                self.busy = false;
                self.in_velocity = false;
                self.error = true;
                self.token = 0;
            } else if axis.active_move_id != self.token || axis.stop_locked {
                self.busy = false;
                self.in_velocity = false;
                self.command_aborted = true;
                self.token = 0;
            } else {
                self.in_velocity = (axis.planner.vel - self.target_vel).abs() < 5.0
                    && axis.planner.acc.abs() < 25.0;
            }
        } else if !execute {
            self.in_velocity = false;
            self.command_aborted = false;
            self.error = false;
        }
    }
}

/// PLCopen `MC_Home` — moves axis smoothly to `position` (or zeroes coordinate offset).
#[derive(Copy, Clone, Debug, Default)]
pub struct McHome {
    prev_exec: bool,
    token: u32,
    pub done: bool,
    pub busy: bool,
    pub command_aborted: bool,
    pub error: bool,
}

impl McHome {
    pub const fn new() -> Self {
        Self {
            prev_exec: false,
            token: 0,
            done: false,
            busy: false,
            command_aborted: false,
            error: false,
        }
    }

    #[inline]
    pub fn call(
        &mut self,
        axis: &mut AxisMotionKernel,
        execute: bool,
        target_home_pos: f64,
        limits: MotionLimits,
    ) {
        let rising = execute && !self.prev_exec;
        self.prev_exec = execute;

        if rising {
            if !axis.is_powered() || axis.stop_locked {
                self.error = true;
                self.busy = false;
                self.done = false;
                self.token = 0;
                return;
            }
            self.token = axis.alloc_token();
            axis.planner.command_position(target_home_pos, limits);
            self.busy = true;
            self.done = false;
            self.command_aborted = false;
            self.error = false;
        }

        if self.token != 0 {
            if !axis.is_powered() {
                self.busy = false;
                self.error = true;
                self.token = 0;
            } else if axis.active_move_id != self.token || axis.stop_locked {
                self.busy = false;
                self.command_aborted = true;
                self.token = 0;
            } else if axis.planner.is_settled_at_target() {
                axis.homed = true;
                self.busy = false;
                self.done = true;
                self.token = 0;
            }
        } else if !execute {
            self.done = false;
            self.command_aborted = false;
            self.error = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sqrt_f64_matches_ieee754_std() {
        for &v in &[0.0, 1e-12, 0.25, 2.0, 17.5, 40_000.0, 1.23456789e11] {
            let got = sqrt_f64(v);
            let exp = v.sqrt();
            assert!(
                (got - exp).abs() <= exp * 1e-14 + 1e-15,
                "v={v}: got={got} exp={exp}"
            );
        }
    }

    #[test]
    fn scurve_respects_vel_acc_jerk_bounds_without_overshoot() {
        let limits = MotionLimits {
            max_velocity: 100_000.0,
            max_accel: 400_000.0,
            max_decel: 400_000.0,
            max_jerk: 3_000_000.0,
        };
        let mut p = SCurvePlanner::new(0.0, limits);
        p.command_position(40_000.0, limits);

        let dt = 0.001;
        let mut max_pos = 0.0_f64;
        for _ in 0..1500 {
            p.step(dt);
            assert!(
                p.vel.abs() <= limits.max_velocity + 1.0,
                "vel exceeded: {}",
                p.vel
            );
            assert!(
                p.acc.abs() <= limits.max_accel + 1.0,
                "acc exceeded: {}",
                p.acc
            );
            assert!(
                p.jerk.abs() <= limits.max_jerk + 10.0,
                "jerk exceeded: {}",
                p.jerk
            );
            if p.pos > max_pos {
                max_pos = p.pos;
            }
        }

        assert!(p.is_settled_at_target(), "did not settle: pos={}", p.pos);
        // Overshoot must be strictly zero (or sub-count < 1.0 count).
        assert!(max_pos <= 40_000.5, "overshoot detected: max_pos={max_pos}");
    }

    #[test]
    fn plcopen_blocks_abort_on_mc_stop() {
        let limits = MotionLimits::default();
        let mut axis = AxisMotionKernel::new(limits);
        let mut power = McPower::new();
        let mut move_abs = McMoveAbsolute::new();
        let mut stop = McStop::new();

        let fb = AxisFeedback {
            status_word: 0x0227, // OperationEnabled
            mode_display: 8,
            actual_position: 0,
            ..AxisFeedback::default()
        };

        let _ = power.call(&mut axis, true, false, false, &fb, 0.001);
        assert!(power.status);

        move_abs.call(&mut axis, true, 50_000.0, limits);
        assert!(move_abs.busy);

        for _ in 0..80 {
            let _ = power.call(&mut axis, true, false, false, &fb, 0.001);
            move_abs.call(&mut axis, true, 50_000.0, limits);
        }
        assert!(axis.planner.pos > 100.0);

        // Trigger MC_Stop -> must abort MC_MoveAbsolute and bring velocity smoothly to 0.
        for _ in 0..400 {
            stop.call(&mut axis, true, 600_000.0, 5_000_000.0);
            move_abs.call(&mut axis, true, 50_000.0, limits);
            let _ = power.call(&mut axis, true, false, false, &fb, 0.001);
        }
        assert!(move_abs.command_aborted);
        assert!(stop.done);
        assert!(axis.planner.pos < 50_000.0);
    }
}
