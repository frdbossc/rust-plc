//! Example industrial PLC application: a two-axis packaging & sealing cell
//! driven by PLCopen jerk-limited S-curve motion blocks (`McPower`, `McHome`,
//! `McMoveAbsolute`, `McStop`) with live "Glasses-On" SFC introspection.

use plc_core::{
    scale_eng_to_raw, scale_raw_to_eng, AxisMotionKernel, DriveState, LogicMonitorSnapshot, McHome,
    McMoveAbsolute, McPower, McStop, Pid, PidConfig, PlcProgram, ProcessImage, RTrig, ScanContext,
    Ton, TransitionCond,
};
use plc_rt::spsc::Consumer as SpscConsumer;
use plc_rt::{JitterSnapshot, TraceSample, TripleBufferReader};

use crate::program_spec::CompiledProgram;
use crate::retentive::RetainData;
use crate::sequence_spec::{
    IN_POSITION_WINDOW_COUNTS, STANDSTILL_WINDOW_CTS_PER_S, STEP_FAULT, STEP_HOMING, STEP_IDLE,
    STEP_INDEX_CONVEYOR, STEP_PAUSED, STEP_PRESS_DOWN, STEP_PRESS_DWELL, STEP_PRESS_UP,
};

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MachineState {
    Idle,
    Homing,
    AutoRunning,
    Paused,
    Fault,
}

impl MachineState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Idle => "IDLE",
            Self::Homing => "HOMING",
            Self::AutoRunning => "AUTO_RUNNING",
            Self::Paused => "PAUSED",
            Self::Fault => "FAULT",
        }
    }
}

#[derive(Copy, Clone, Debug)]
pub enum OperatorCmd {
    Start,
    Stop,
    Reset,
    SetHeaterSetpoint(f64),
}

#[derive(Copy, Clone, Debug)]
pub struct TelemetryFrame {
    pub cycle: u64,
    pub machine_state: MachineState,
    pub fault_code: u16,
    pub estop_ok: bool,
    pub power_good: bool,
    pub active_forces: usize,
    pub di0: u8,
    pub dq0: u8,
    pub ax0_state: DriveState,
    pub ax0_target: i32,
    pub ax0_pos: i32,
    pub ax0_vel: i32,
    pub ax0_following_err: i32,
    pub ax1_state: DriveState,
    pub ax1_target: i32,
    pub ax1_pos: i32,
    pub ax1_vel: i32,
    pub heater_pv_c: f64,
    pub heater_sp_c: f64,
    pub heater_cv_pct: f64,
    pub total_parts: u64,
    pub total_runtime_cycles: u64,
    pub program_rev: u32,
    pub program_crc: u32,
    pub jitter: JitterSnapshot,
    pub logic: LogicMonitorSnapshot,
}

impl Default for TelemetryFrame {
    fn default() -> Self {
        let def_prog = CompiledProgram::default();
        Self {
            cycle: 0,
            machine_state: MachineState::Idle,
            fault_code: 0,
            estop_ok: true,
            power_good: true,
            active_forces: 0,
            di0: 0,
            dq0: 0,
            ax0_state: DriveState::Unknown,
            ax0_target: 0,
            ax0_pos: 0,
            ax0_vel: 0,
            ax0_following_err: 0,
            ax1_state: DriveState::Unknown,
            ax1_target: 0,
            ax1_pos: 0,
            ax1_vel: 0,
            heater_pv_c: 0.0,
            heater_sp_c: 0.0,
            heater_cv_pct: 0.0,
            total_parts: 0,
            total_runtime_cycles: 0,
            program_rev: def_prog.revision,
            program_crc: def_prog.crc32,
            jitter: JitterSnapshot::default(),
            logic: LogicMonitorSnapshot::default(),
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
enum CellStep {
    IndexConveyor,
    PressDown,
    PressDwell,
    PressUp,
}

pub struct PackagingCellProgram {
    cmd_rx: SpscConsumer<OperatorCmd, 64>,
    state: MachineState,
    step: CellStep,
    prev_step_id: u8,
    step_elapsed_ns: u64,
    logic_snapshot: LogicMonitorSnapshot,
    fault_code: u16,
    estop_ok: bool,
    power_good: bool,
    reset_pending: bool,
    start_trig: RTrig,
    stop_trig: RTrig,
    reset_trig: RTrig,
    dwell_timer: Ton,

    // PLCopen Motion Kernels & Function Blocks
    ax0_axis: AxisMotionKernel,
    ax0_power: McPower,
    ax0_home: McHome,
    ax0_move: McMoveAbsolute,
    ax0_stop: McStop,
    ax0_goal: f64,
    ax0_move_exec: bool,

    ax1_axis: AxisMotionKernel,
    ax1_power: McPower,
    ax1_home: McHome,
    ax1_move: McMoveAbsolute,
    ax1_stop: McStop,
    ax1_goal: f64,
    ax1_move_exec: bool,

    heater_pid: Pid,
    heater_sp_c: f64,
    heater_pv_c: f64,
    heater_cv_pct: f64,
    total_parts: u64,
    total_runtime_cycles: u64,

    // Wait-free bumpless hot-reload channel (Online Change)
    active_program: CompiledProgram,
    program_rx: Option<TripleBufferReader<CompiledProgram>>,
}

impl PackagingCellProgram {
    pub fn new(cmd_rx: SpscConsumer<OperatorCmd, 64>, retain: RetainData) -> Self {
        Self::with_hot_reload(cmd_rx, retain, CompiledProgram::default(), None)
    }

    pub fn with_hot_reload(
        cmd_rx: SpscConsumer<OperatorCmd, 64>,
        retain: RetainData,
        initial_program: CompiledProgram,
        program_rx: Option<TripleBufferReader<CompiledProgram>>,
    ) -> Self {
        Self {
            cmd_rx,
            state: MachineState::Idle,
            step: CellStep::IndexConveyor,
            prev_step_id: STEP_IDLE,
            step_elapsed_ns: 0,
            logic_snapshot: LogicMonitorSnapshot::default(),
            fault_code: 0,
            estop_ok: true,
            power_good: true,
            reset_pending: false,
            start_trig: RTrig::new(),
            stop_trig: RTrig::new(),
            reset_trig: RTrig::new(),
            dwell_timer: Ton::new(initial_program.press_dwell_ms * 1_000_000),

            ax0_axis: AxisMotionKernel::new(initial_program.ax0_limits),
            ax0_power: McPower::new(),
            ax0_home: McHome::new(),
            ax0_move: McMoveAbsolute::new(),
            ax0_stop: McStop::new(),
            ax0_goal: 0.0,
            ax0_move_exec: false,

            ax1_axis: AxisMotionKernel::new(initial_program.ax1_limits),
            ax1_power: McPower::new(),
            ax1_home: McHome::new(),
            ax1_move: McMoveAbsolute::new(),
            ax1_stop: McStop::new(),
            ax1_goal: 0.0,
            ax1_move_exec: false,

            heater_pid: Pid::new(PidConfig {
                kp: initial_program.heater_kp,
                ki: initial_program.heater_ki,
                kd: initial_program.heater_kd,
                out_min: 0.0,
                out_max: 100.0,
            }),
            heater_sp_c: retain.heater_setpoint_c,
            heater_pv_c: 22.0,
            heater_cv_pct: 0.0,
            total_parts: retain.total_parts_produced,
            total_runtime_cycles: retain.total_runtime_cycles,
            active_program: initial_program,
            program_rx,
        }
    }

    /// Wait-free O(1) bumpless check for a newly downloaded `CompiledProgram`.
    /// Preserves live retentive counters, active state, and PID integral state.
    #[inline]
    fn poll_hot_reload(&mut self) {
        if let Some(ref mut rx) = self.program_rx {
            let incoming = *rx.read();
            if incoming.revision != self.active_program.revision {
                self.active_program = incoming;
                self.dwell_timer.pt_ns = incoming.press_dwell_ms.saturating_mul(1_000_000);
                self.heater_pid.cfg.kp = incoming.heater_kp;
                self.heater_pid.cfg.ki = incoming.heater_ki;
                self.heater_pid.cfg.kd = incoming.heater_kd;
            }
        }
    }

    pub fn active_program(&self) -> CompiledProgram {
        self.active_program
    }

    #[inline]
    fn current_step_id(&self) -> u8 {
        match self.state {
            MachineState::Idle => STEP_IDLE,
            MachineState::Homing => STEP_HOMING,
            MachineState::AutoRunning => match self.step {
                CellStep::IndexConveyor => STEP_INDEX_CONVEYOR,
                CellStep::PressDown => STEP_PRESS_DOWN,
                CellStep::PressDwell => STEP_PRESS_DWELL,
                CellStep::PressUp => STEP_PRESS_UP,
            },
            MachineState::Paused => STEP_PAUSED,
            MachineState::Fault => STEP_FAULT,
        }
    }

    pub fn build_telemetry(
        &self,
        cycle: u64,
        io: &ProcessImage<8, 8, 8, 8, 2>,
        jitter: &JitterSnapshot,
        active_forces: usize,
    ) -> TelemetryFrame {
        let ax0_t = io.axes_out[0].target_position;
        let ax1_t = io.axes_out[1].target_position;
        TelemetryFrame {
            cycle,
            machine_state: self.state,
            fault_code: self.fault_code,
            estop_ok: self.estop_ok,
            power_good: self.power_good,
            active_forces,
            di0: io.di.byte(0),
            dq0: io.dq.byte(0),
            ax0_state: self.ax0_axis.drive_state(),
            ax0_target: ax0_t,
            ax0_pos: io.axes_in[0].actual_position,
            ax0_vel: io.axes_in[0].actual_velocity,
            ax0_following_err: ax0_t - io.axes_in[0].actual_position,
            ax1_state: self.ax1_axis.drive_state(),
            ax1_target: ax1_t,
            ax1_pos: io.axes_in[1].actual_position,
            ax1_vel: io.axes_in[1].actual_velocity,
            heater_pv_c: self.heater_pv_c,
            heater_sp_c: self.heater_sp_c,
            heater_cv_pct: self.heater_cv_pct,
            total_parts: self.total_parts,
            total_runtime_cycles: self.total_runtime_cycles,
            program_rev: self.active_program.revision,
            program_crc: self.active_program.crc32,
            jitter: *jitter,
            logic: self.logic_snapshot,
        }
    }

    #[inline]
    pub fn extract_trace_sample(
        &self,
        cycle: u64,
        io: &ProcessImage<8, 8, 8, 8, 2>,
        wakeup_jitter_ns: i64,
        exec_ns: u64,
    ) -> TraceSample {
        TraceSample {
            cycle,
            di0: io.di.byte(0),
            dq0: io.dq.byte(0),
            fault_code: self.fault_code,
            ax0_target: io.axes_out[0].target_position,
            ax0_pos: io.axes_in[0].actual_position,
            ax0_vel: io.axes_in[0].actual_velocity,
            ax1_target: io.axes_out[1].target_position,
            ax1_pos: io.axes_in[1].actual_position,
            heater_pv_x10: (self.heater_pv_c * 10.0) as i16,
            heater_cv_x10: (self.heater_cv_pct * 10.0) as i16,
            wakeup_jitter_us: (wakeup_jitter_ns / 1_000) as i32,
            exec_us: (exec_ns / 1_000) as u32,
        }
    }

    pub fn retain_snapshot(&self, unix_s: u64) -> RetainData {
        RetainData {
            total_parts_produced: self.total_parts,
            total_runtime_cycles: self.total_runtime_cycles,
            heater_setpoint_c: self.heater_sp_c,
            last_saved_unix_s: unix_s,
        }
    }

    fn update_logic_monitor(&mut self, io: &ProcessImage<8, 8, 8, 8, 2>, period_ns: u64) {
        let step_id = self.current_step_id();
        if step_id != self.prev_step_id {
            self.prev_step_id = step_id;
            self.step_elapsed_ns = 0;
        } else {
            self.step_elapsed_ns = self.step_elapsed_ns.saturating_add(period_ns);
        }

        let elapsed_ms = (self.step_elapsed_ns / 1_000_000) as u32;
        let ax0_err = (io.axes_in[0].actual_position - self.ax0_goal as i32).abs();
        let ax1_err = (io.axes_in[1].actual_position - self.ax1_goal as i32).abs();
        let ax0_vel = io.axes_in[0].actual_velocity.abs();
        let ax1_vel = io.axes_in[1].actual_velocity.abs();

        let mut snap = LogicMonitorSnapshot {
            active_step_id: step_id,
            step_elapsed_ms: elapsed_ms,
            ..LogicMonitorSnapshot::default()
        };

        match step_id {
            STEP_IDLE => {
                snap.active_step_name = "IDLE";
                snap.active_action = "Drives disabled; heater PID regulating";
                snap.waiting_on = if !self.estop_ok {
                    "BLOCKED: E-Stop circuit (%IX0.0) is LOW"
                } else {
                    "Waiting for operator START (%IX0.1 or HMI)"
                };
                snap.push_cond(TransitionCond::bool_cond(
                    "E-Stop Healthy",
                    "%IX0.0",
                    self.estop_ok,
                ));
                snap.push_cond(TransitionCond::bool_cond(
                    "START Command",
                    "%IX0.1 / HMI",
                    false,
                ));
            }
            STEP_HOMING => {
                let both_powered = self.ax0_power.status && self.ax1_power.status;
                let both_homed = self.ax0_home.done && self.ax1_home.done;
                let standstill = ax0_vel < 500 && ax1_vel < 500;
                snap.active_step_name = "HOMING";
                snap.active_action = "MC_Power(ON) + MC_Home(Axis0 -> 0, Axis1 -> 0)";
                snap.waiting_on = if !both_powered {
                    "Waiting for CiA 402 drives to enter OPERATION_ENABLED"
                } else if !both_homed {
                    "Homing Axis 0 & Axis 1 smoothly to zero"
                } else {
                    "Confirming axis standstill before starting auto cycle"
                };
                snap.push_cond(TransitionCond::bool_cond(
                    "Both Drives Powered",
                    "MC_Power.Status",
                    both_powered,
                ));
                snap.push_cond(TransitionCond::bool_cond(
                    "Axis 0 Homed",
                    "MC_Home[0].Done",
                    self.ax0_home.done,
                ));
                snap.push_cond(TransitionCond::bool_cond(
                    "Axis 1 Homed",
                    "MC_Home[1].Done",
                    self.ax1_home.done,
                ));
                snap.push_cond(TransitionCond::bool_cond(
                    "Axes at Standstill",
                    "|Vel| < 500",
                    standstill,
                ));
            }
            STEP_INDEX_CONVEYOR => {
                let in_pos = ax0_err < IN_POSITION_WINDOW_COUNTS;
                let standstill = ax0_vel < STANDSTILL_WINDOW_CTS_PER_S;
                snap.active_step_name = "INDEX_CONVEYOR";
                snap.active_action = "MC_MoveAbsolute(Axis0, +40,000 cts) | Run Lamp ON";
                snap.waiting_on = if !self.ax0_move.done || !in_pos {
                    "Indexing conveyor Axis 0 via S-curve to next pocket"
                } else if !standstill {
                    "Interlock SR-02: waiting for conveyor standstill before lowering press"
                } else {
                    "Transitioning to PRESS_DOWN"
                };
                snap.push_cond(TransitionCond::bool_cond(
                    "E-Stop Healthy",
                    "%IX0.0",
                    self.estop_ok,
                ));
                snap.push_cond(TransitionCond::bool_cond(
                    "S-Curve Move Done",
                    "MC_MoveAbs[0].Done",
                    self.ax0_move.done,
                ));
                snap.push_cond(TransitionCond::numeric_cond(
                    "Axis 0 Pos Err",
                    "|Pos - Goal|",
                    in_pos,
                    ax0_err,
                    IN_POSITION_WINDOW_COUNTS,
                    "cts",
                ));
                snap.push_cond(TransitionCond::numeric_cond(
                    "SR-02 Standstill",
                    "|Axis0.Vel|",
                    standstill,
                    ax0_vel,
                    STANDSTILL_WINDOW_CTS_PER_S,
                    "cts/s",
                ));
            }
            STEP_PRESS_DOWN => {
                let in_pos = ax1_err < IN_POSITION_WINDOW_COUNTS;
                let standstill = ax1_vel < STANDSTILL_WINDOW_CTS_PER_S;
                snap.active_step_name = "PRESS_DOWN";
                snap.active_action = "MC_MoveAbsolute(Axis1, 20,000 cts) | Clamp (%QX0.2) ON";
                snap.waiting_on = "Lowering sealing press Axis 1 to 20,000 cts";
                snap.push_cond(TransitionCond::bool_cond(
                    "Clamp Solenoid ON",
                    "%QX0.2",
                    io.dq.get(0, 2),
                ));
                snap.push_cond(TransitionCond::bool_cond(
                    "Press Move Done",
                    "MC_MoveAbs[1].Done",
                    self.ax1_move.done,
                ));
                snap.push_cond(TransitionCond::numeric_cond(
                    "Axis 1 Pos Err",
                    "|Pos - 20000|",
                    in_pos,
                    ax1_err,
                    IN_POSITION_WINDOW_COUNTS,
                    "cts",
                ));
                snap.push_cond(TransitionCond::numeric_cond(
                    "Axis 1 Standstill",
                    "|Axis1.Vel|",
                    standstill,
                    ax1_vel,
                    STANDSTILL_WINDOW_CTS_PER_S,
                    "cts/s",
                ));
            }
            STEP_PRESS_DWELL => {
                let dwell_ms = (self.dwell_timer.et_ns / 1_000_000) as u32;
                snap.active_step_name = "PRESS_DWELL";
                snap.active_action = "Heat-sealing bar dwell at 20,000 cts | Clamp ON";
                snap.waiting_on = "Waiting for TON Seal Dwell timer (200 ms)";
                snap.timer_elapsed_ms = dwell_ms;
                snap.timer_preset_ms = self.active_program.press_dwell_ms as u32;
                snap.push_cond(TransitionCond::bool_cond(
                    "Clamp Solenoid ON",
                    "%QX0.2",
                    io.dq.get(0, 2),
                ));
                snap.push_cond(TransitionCond::numeric_cond(
                    "TON Seal Dwell",
                    "TON.ET / PT",
                    self.dwell_timer.q,
                    dwell_ms as i32,
                    self.active_program.press_dwell_ms as i32,
                    "ms",
                ));
            }
            STEP_PRESS_UP => {
                let in_pos = io.axes_in[1].actual_position.abs() < IN_POSITION_WINDOW_COUNTS;
                let standstill = ax1_vel < STANDSTILL_WINDOW_CTS_PER_S;
                snap.active_step_name = "PRESS_UP";
                snap.active_action = "Retracting press Axis 1 to 0 cts -> +1 Part";
                snap.waiting_on = "Retracting sealing press to upper home limit (%IX0.5)";
                snap.push_cond(TransitionCond::bool_cond(
                    "Upper Limit Sensor",
                    "%IX0.5",
                    io.di.get(0, 5),
                ));
                snap.push_cond(TransitionCond::bool_cond(
                    "Retract Move Done",
                    "MC_MoveAbs[1].Done",
                    self.ax1_move.done,
                ));
                snap.push_cond(TransitionCond::numeric_cond(
                    "Axis 1 Pos",
                    "Axis1.Pos",
                    in_pos,
                    io.axes_in[1].actual_position,
                    IN_POSITION_WINDOW_COUNTS,
                    "cts",
                ));
                snap.push_cond(TransitionCond::numeric_cond(
                    "Axis 1 Standstill",
                    "|Axis1.Vel|",
                    standstill,
                    ax1_vel,
                    STANDSTILL_WINDOW_CTS_PER_S,
                    "cts/s",
                ));
            }
            STEP_PAUSED => {
                snap.active_step_name = "PAUSED";
                snap.active_action = "MC_Stop active; axes held safely at zero speed";
                snap.waiting_on = "Paused by operator — press START to resume or RESET for IDLE";
                snap.push_cond(TransitionCond::bool_cond(
                    "E-Stop Healthy",
                    "%IX0.0",
                    self.estop_ok,
                ));
                snap.push_cond(TransitionCond::bool_cond(
                    "Axes Stopped",
                    "MC_Stop.Done",
                    self.ax0_stop.done && self.ax1_stop.done,
                ));
            }
            _ => {
                let drives_clear = io.axes_in[0].error_code == 0 && io.axes_in[1].error_code == 0;
                snap.active_step_name = "FAULT";
                snap.active_action = "Heater SSR -> 0%, Clamp OFF, Drives -> QUICK_STOP";
                snap.waiting_on = if !self.estop_ok {
                    "BLOCKED: Restore physical E-Stop (%IX0.0 HIGH) before resetting"
                } else if !drives_clear {
                    "Drive fault active — press RESET to pulse CiA 402 bit 7"
                } else {
                    "Conditions clear — press RESET to return to IDLE"
                };
                snap.push_cond(TransitionCond::bool_cond(
                    "E-Stop Healthy",
                    "%IX0.0",
                    self.estop_ok,
                ));
                snap.push_cond(TransitionCond::bool_cond(
                    "Drive Faults Clear",
                    "0x603F == 0",
                    drives_clear,
                ));
                snap.push_cond(TransitionCond::bool_cond(
                    "RESET Acknowledged",
                    "%IX0.3 / HMI",
                    self.reset_pending,
                ));
            }
        }

        self.logic_snapshot = snap;
    }
}

impl PlcProgram<8, 8, 8, 8, 2> for PackagingCellProgram {
    fn step(&mut self, ctx: &ScanContext, io: &mut ProcessImage<8, 8, 8, 8, 2>) {
        self.total_runtime_cycles = self.total_runtime_cycles.saturating_add(1);
        self.poll_hot_reload();

        let mut cmd_start = false;
        let mut cmd_stop = false;
        let mut cmd_reset = false;
        for _ in 0..8 {
            match self.cmd_rx.try_pop() {
                Some(OperatorCmd::Start) => cmd_start = true,
                Some(OperatorCmd::Stop) => cmd_stop = true,
                Some(OperatorCmd::Reset) => cmd_reset = true,
                Some(OperatorCmd::SetHeaterSetpoint(sp)) => {
                    if sp.is_finite() {
                        self.heater_sp_c = sp.clamp(0.0, 180.0);
                    }
                }
                None => break,
            }
        }

        self.estop_ok = io.di.get(0, 0);
        self.power_good = io.di.get(0, 7);
        let start_edge = self.start_trig.update(io.di.get(0, 1)) || cmd_start;
        let stop_edge = self.stop_trig.update(io.di.get(0, 2)) || cmd_stop;
        let reset_edge = self.reset_trig.update(io.di.get(0, 3)) || cmd_reset;
        if reset_edge && self.estop_ok {
            self.reset_pending = true;
        }

        self.heater_pv_c = scale_raw_to_eng(io.ai[0], 0, 27_648, 0.0, 200.0);

        let ax0_err = io.axes_in[0].error_code;
        let ax1_err = io.axes_in[1].error_code;
        if !self.estop_ok {
            self.state = MachineState::Fault;
            self.fault_code = 0xE500;
            self.reset_pending = false;
            self.ax0_move_exec = false;
            self.ax1_move_exec = false;
        } else if ax0_err != 0 {
            self.state = MachineState::Fault;
            self.fault_code = ax0_err;
            self.ax0_move_exec = false;
            self.ax1_move_exec = false;
        } else if ax1_err != 0 {
            self.state = MachineState::Fault;
            self.fault_code = ax1_err;
            self.ax0_move_exec = false;
            self.ax1_move_exec = false;
        }

        let mut home_exec = false;
        let mut stop_axes_exec = false;

        match self.state {
            MachineState::Idle => {
                self.ax0_move_exec = false;
                self.ax1_move_exec = false;
                if start_edge && self.estop_ok {
                    self.state = MachineState::Homing;
                    self.ax0_home = McHome::new();
                    self.ax1_home = McHome::new();
                }
            }
            MachineState::Homing => {
                if stop_edge {
                    self.state = MachineState::Paused;
                } else if self.ax0_power.status && self.ax1_power.status {
                    home_exec = true;
                    if self.ax0_home.done
                        && self.ax1_home.done
                        && io.axes_in[0].actual_velocity.abs() < 500
                        && io.axes_in[1].actual_velocity.abs() < 500
                    {
                        home_exec = false;
                        self.state = MachineState::AutoRunning;
                        self.step = CellStep::IndexConveyor;
                        self.ax0_goal = (io.axes_in[0].actual_position as f64)
                            + f64::from(self.active_program.conveyor_pitch_counts);
                        self.ax0_move = McMoveAbsolute::new();
                        self.ax0_move_exec = true;
                        self.ax1_move_exec = false;
                        self.dwell_timer.reset();
                    }
                }
            }
            MachineState::AutoRunning => {
                if stop_edge {
                    self.state = MachineState::Paused;
                    self.ax0_move_exec = false;
                    self.ax1_move_exec = false;
                } else {
                    match self.step {
                        CellStep::IndexConveyor => {
                            self.ax0_move_exec = true;
                            if self.ax0_move.done
                                && (io.axes_in[0].actual_position - self.ax0_goal as i32).abs()
                                    < IN_POSITION_WINDOW_COUNTS
                                && io.axes_in[0].actual_velocity.abs() < STANDSTILL_WINDOW_CTS_PER_S
                            {
                                self.ax0_move_exec = false;
                                self.ax1_goal = f64::from(self.active_program.press_stroke_counts);
                                self.ax1_move = McMoveAbsolute::new();
                                self.ax1_move_exec = true;
                                self.step = CellStep::PressDown;
                            }
                        }
                        CellStep::PressDown => {
                            self.ax1_move_exec = true;
                            if self.ax1_move.done
                                && (io.axes_in[1].actual_position
                                    - self.active_program.press_stroke_counts)
                                    .abs()
                                    < IN_POSITION_WINDOW_COUNTS
                                && io.axes_in[1].actual_velocity.abs() < STANDSTILL_WINDOW_CTS_PER_S
                            {
                                self.ax1_move_exec = false;
                                self.dwell_timer.reset();
                                self.step = CellStep::PressDwell;
                            }
                        }
                        CellStep::PressDwell => {
                            if self.dwell_timer.update(true, ctx.period_ns) {
                                self.ax1_goal = 0.0;
                                self.ax1_move = McMoveAbsolute::new();
                                self.ax1_move_exec = true;
                                self.step = CellStep::PressUp;
                            }
                        }
                        CellStep::PressUp => {
                            self.ax1_move_exec = true;
                            if self.ax1_move.done
                                && io.axes_in[1].actual_position.abs() < IN_POSITION_WINDOW_COUNTS
                                && io.axes_in[1].actual_velocity.abs() < STANDSTILL_WINDOW_CTS_PER_S
                            {
                                self.ax1_move_exec = false;
                                self.total_parts = self.total_parts.saturating_add(1);
                                self.ax0_goal +=
                                    f64::from(self.active_program.conveyor_pitch_counts);
                                self.ax0_move = McMoveAbsolute::new();
                                self.ax0_move_exec = true;
                                self.step = CellStep::IndexConveyor;
                            }
                        }
                    }
                }
            }
            MachineState::Paused => {
                stop_axes_exec = true;
                if start_edge {
                    stop_axes_exec = false;
                    self.ax0_move = McMoveAbsolute::new();
                    self.ax1_move = McMoveAbsolute::new();
                    self.state = MachineState::AutoRunning;
                } else if reset_edge {
                    self.state = MachineState::Idle;
                }
            }
            MachineState::Fault => {
                if self.reset_pending && self.estop_ok && ax0_err == 0 && ax1_err == 0 {
                    self.fault_code = 0;
                    self.reset_pending = false;
                    self.state = MachineState::Idle;
                }
            }
        }

        let enable_drives = matches!(
            self.state,
            MachineState::Homing | MachineState::AutoRunning | MachineState::Paused
        );
        let quick_stop = !self.estop_ok;
        let reset_fault = self.reset_pending;

        self.ax0_stop
            .call(&mut self.ax0_axis, stop_axes_exec, 800_000.0, 6_000_000.0);
        self.ax1_stop
            .call(&mut self.ax1_axis, stop_axes_exec, 800_000.0, 6_000_000.0);

        self.ax0_home.call(
            &mut self.ax0_axis,
            home_exec,
            0.0,
            self.active_program.ax0_limits,
        );
        self.ax1_home.call(
            &mut self.ax1_axis,
            home_exec,
            0.0,
            self.active_program.ax1_limits,
        );

        self.ax0_move.call(
            &mut self.ax0_axis,
            self.ax0_move_exec,
            self.ax0_goal,
            self.active_program.ax0_limits,
        );
        self.ax1_move.call(
            &mut self.ax1_axis,
            self.ax1_move_exec,
            self.ax1_goal,
            self.active_program.ax1_limits,
        );

        io.axes_out[0] = self.ax0_power.call(
            &mut self.ax0_axis,
            enable_drives,
            quick_stop,
            reset_fault,
            &io.axes_in[0],
            ctx.dt_secs,
        );
        io.axes_out[1] = self.ax1_power.call(
            &mut self.ax1_axis,
            enable_drives,
            quick_stop,
            reset_fault,
            &io.axes_in[1],
            ctx.dt_secs,
        );

        if self.estop_ok && self.state != MachineState::Fault {
            self.heater_cv_pct =
                self.heater_pid
                    .update(self.heater_sp_c, self.heater_pv_c, ctx.dt_secs);
        } else {
            self.heater_pid.reset();
            self.heater_cv_pct = 0.0;
        }
        io.aq[0] = scale_eng_to_raw(self.heater_cv_pct, 0.0, 100.0, 0, 27_648);

        io.dq.clear();
        io.dq.set(0, 0, self.state == MachineState::AutoRunning);
        io.dq.set(0, 1, self.state == MachineState::Fault);
        io.dq.set(
            0,
            2,
            matches!(self.step, CellStep::PressDown | CellStep::PressDwell)
                && self.state == MachineState::AutoRunning,
        );

        self.update_logic_monitor(io, ctx.period_ns);
    }

    fn on_fault(&mut self, io: &mut ProcessImage<8, 8, 8, 8, 2>) {
        self.state = MachineState::Fault;
        self.heater_pid.reset();
        self.heater_cv_pct = 0.0;
        io.clear_outputs();
    }
}
