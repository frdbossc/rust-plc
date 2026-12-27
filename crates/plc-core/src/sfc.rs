//! `#![no_std]` Sequential Function Chart (SFC) & live interlock introspection.
//!
//! Enables "Glasses-On" online monitoring (like Siemens TIA Portal / CODESYS
//! SFC online view) with **zero drift between logic and visualization**: the
//! exact same boolean `TransitionCond` checks evaluated inside `PlcProgram::step`
//! are exported wait-free to the Web HMI, REST API, and MCP agents.

/// Maximum number of live transition conditions displayed for the active step.
pub const MAX_TRANSITION_CONDS: usize = 6;

/// Static metadata describing one step in a machine's Sequential Function Chart.
#[derive(Copy, Clone, Debug)]
pub struct SfcStepDef {
    pub id: u8,
    pub name: &'static str,
    pub group: &'static str,
    pub action: &'static str,
    pub next_step: &'static str,
}

/// Live evaluation of a single transition interlock / guard condition.
#[derive(Copy, Clone, Debug, Default)]
pub struct TransitionCond {
    pub label: &'static str,
    pub tag: &'static str,
    pub satisfied: bool,
    pub current_val: i32,
    pub target_val: i32,
    pub unit: &'static str,
}

impl TransitionCond {
    #[inline]
    pub const fn bool_cond(label: &'static str, tag: &'static str, satisfied: bool) -> Self {
        Self {
            label,
            tag,
            satisfied,
            current_val: if satisfied { 1 } else { 0 },
            target_val: 1,
            unit: "bool",
        }
    }

    #[inline]
    pub const fn numeric_cond(
        label: &'static str,
        tag: &'static str,
        satisfied: bool,
        current_val: i32,
        target_val: i32,
        unit: &'static str,
    ) -> Self {
        Self {
            label,
            tag,
            satisfied,
            current_val,
            target_val,
            unit,
        }
    }
}

/// Fixed-size, zero-allocation live snapshot of the PLC's Sequential Function Chart.
#[derive(Copy, Clone, Debug)]
pub struct LogicMonitorSnapshot {
    pub active_step_id: u8,
    pub active_step_name: &'static str,
    pub active_action: &'static str,
    pub waiting_on: &'static str,
    pub step_elapsed_ms: u32,
    pub timer_elapsed_ms: u32,
    pub timer_preset_ms: u32,
    pub cond_count: usize,
    pub conds: [TransitionCond; MAX_TRANSITION_CONDS],
}

impl Default for LogicMonitorSnapshot {
    fn default() -> Self {
        Self {
            active_step_id: 0,
            active_step_name: "IDLE",
            active_action: "Outputs de-energized; waiting for START",
            waiting_on: "Waiting for START command (%IX0.1 or HMI)",
            step_elapsed_ms: 0,
            timer_elapsed_ms: 0,
            timer_preset_ms: 0,
            cond_count: 0,
            conds: [TransitionCond::default(); MAX_TRANSITION_CONDS],
        }
    }
}

impl LogicMonitorSnapshot {
    #[inline]
    pub fn push_cond(&mut self, cond: TransitionCond) {
        if self.cond_count < MAX_TRANSITION_CONDS {
            self.conds[self.cond_count] = cond;
            self.cond_count += 1;
        }
    }

    /// Returns `true` if all recorded transition conditions for the active step are met.
    #[inline]
    pub fn all_conditions_met(&self) -> bool {
        self.cond_count > 0 && self.conds[..self.cond_count].iter().all(|c| c.satisfied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_boolean_and_numeric_transition_conditions() {
        let mut snap = LogicMonitorSnapshot::default();
        snap.push_cond(TransitionCond::bool_cond("E-Stop Healthy", "%IX0.0", true));
        snap.push_cond(TransitionCond::numeric_cond(
            "Axis 0 Error",
            "Axis0.PosErr",
            false,
            1200,
            250,
            "cts",
        ));
        assert_eq!(snap.cond_count, 2);
        assert!(!snap.all_conditions_met());

        snap.conds[1].satisfied = true;
        assert!(snap.all_conditions_met());
    }
}
