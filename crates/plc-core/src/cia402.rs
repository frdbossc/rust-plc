//! CiA 402 (IEC 61800-7) drive power state machine for EtherCAT/CANopen drives.

use crate::types::AxisFeedback;

/// Standard CiA 402 Controlword (`0x6040`) commands.
pub mod control_word {
    pub const DISABLE_VOLTAGE: u16 = 0x0000;
    pub const QUICK_STOP: u16 = 0x0002;
    pub const SHUTDOWN: u16 = 0x0006;
    pub const SWITCH_ON: u16 = 0x0007;
    pub const ENABLE_OPERATION: u16 = 0x000F;
    pub const FAULT_RESET: u16 = 0x0080;
    /// Bit 4: New set-point (Profile Position mode) / enable ramp.
    pub const NEW_SETPOINT: u16 = 0x0010;
    /// Bit 5: Change set immediately (Profile Position mode).
    pub const CHANGE_IMMEDIATELY: u16 = 0x0020;
}

/// Decoded CiA 402 Statusword (`0x6041`) states.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum DriveState {
    NotReadyToSwitchOn,
    SwitchOnDisabled,
    ReadyToSwitchOn,
    SwitchedOn,
    OperationEnabled,
    QuickStopActive,
    FaultReactionActive,
    Fault,
    Unknown,
}

impl DriveState {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotReadyToSwitchOn => "NOT_READY",
            Self::SwitchOnDisabled => "SWITCH_ON_DISABLED",
            Self::ReadyToSwitchOn => "READY_TO_SWITCH_ON",
            Self::SwitchedOn => "SWITCHED_ON",
            Self::OperationEnabled => "OPERATION_ENABLED",
            Self::QuickStopActive => "QUICK_STOP_ACTIVE",
            Self::FaultReactionActive => "FAULT_REACTION",
            Self::Fault => "FAULT",
            Self::Unknown => "UNKNOWN",
        }
    }
}

/// Decodes a CiA 402 statusword per Table 5 / IEC 61800-7-201.
#[inline]
pub fn decode_status_word(sw: u16) -> DriveState {
    match sw & 0x004F {
        0x0000 => DriveState::NotReadyToSwitchOn,
        0x0040 => DriveState::SwitchOnDisabled,
        0x000F => DriveState::FaultReactionActive,
        0x0008 => DriveState::Fault,
        _ => match sw & 0x006F {
            0x0021 => DriveState::ReadyToSwitchOn,
            0x0023 => DriveState::SwitchedOn,
            0x0027 => DriveState::OperationEnabled,
            0x0007 => DriveState::QuickStopActive,
            _ => DriveState::Unknown,
        },
    }
}

/// Stateful helper that drives a CiA 402 axis cleanly through power-on,
/// quick-stop, disable, and edge-triggered fault reset transitions.
#[derive(Copy, Clone, Debug, Default)]
pub struct AxisController {
    reset_pulse_toggle: bool,
    last_state: Option<DriveState>,
}

impl AxisController {
    pub const fn new() -> Self {
        Self {
            reset_pulse_toggle: false,
            last_state: None,
        }
    }

    pub fn last_state(&self) -> DriveState {
        self.last_state.unwrap_or(DriveState::Unknown)
    }

    /// Computes the next CiA 402 controlword for the current feedback frame.
    #[inline]
    pub fn next_control_word(
        &mut self,
        enable: bool,
        quick_stop: bool,
        reset_fault: bool,
        fb: &AxisFeedback,
    ) -> u16 {
        let state = decode_status_word(fb.status_word);
        self.last_state = Some(state);

        if state == DriveState::Fault {
            if reset_fault {
                // CiA 402 requires a rising edge on bit 7 to clear a fault.
                self.reset_pulse_toggle = !self.reset_pulse_toggle;
                return if self.reset_pulse_toggle {
                    control_word::FAULT_RESET
                } else {
                    0
                };
            }
            self.reset_pulse_toggle = false;
            return control_word::DISABLE_VOLTAGE;
        }
        self.reset_pulse_toggle = false;

        if quick_stop {
            return control_word::QUICK_STOP;
        }

        if !enable {
            return match state {
                DriveState::OperationEnabled | DriveState::SwitchedOn => control_word::SHUTDOWN,
                DriveState::QuickStopActive => control_word::DISABLE_VOLTAGE,
                _ => control_word::DISABLE_VOLTAGE,
            };
        }

        match state {
            DriveState::SwitchOnDisabled => control_word::SHUTDOWN,
            DriveState::ReadyToSwitchOn => control_word::SWITCH_ON,
            DriveState::SwitchedOn => control_word::ENABLE_OPERATION,
            DriveState::OperationEnabled => control_word::ENABLE_OPERATION,
            DriveState::QuickStopActive => control_word::ENABLE_OPERATION,
            DriveState::NotReadyToSwitchOn
            | DriveState::FaultReactionActive
            | DriveState::Fault
            | DriveState::Unknown => control_word::DISABLE_VOLTAGE,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_standard_cia402_states() {
        assert_eq!(decode_status_word(0x0040), DriveState::SwitchOnDisabled);
        assert_eq!(decode_status_word(0x0021), DriveState::ReadyToSwitchOn);
        assert_eq!(decode_status_word(0x0023), DriveState::SwitchedOn);
        assert_eq!(decode_status_word(0x0027), DriveState::OperationEnabled);
        assert_eq!(decode_status_word(0x0007), DriveState::QuickStopActive);
        assert_eq!(decode_status_word(0x0008), DriveState::Fault);
    }

    #[test]
    fn enable_sequence_steps_correctly() {
        let mut ctrl = AxisController::new();
        let mut fb = AxisFeedback {
            status_word: 0x0040,
            ..AxisFeedback::default()
        };
        assert_eq!(
            ctrl.next_control_word(true, false, false, &fb),
            control_word::SHUTDOWN
        );

        fb.status_word = 0x0021;
        assert_eq!(
            ctrl.next_control_word(true, false, false, &fb),
            control_word::SWITCH_ON
        );

        fb.status_word = 0x0023;
        assert_eq!(
            ctrl.next_control_word(true, false, false, &fb),
            control_word::ENABLE_OPERATION
        );

        fb.status_word = 0x0008;
        let first = ctrl.next_control_word(true, false, true, &fb);
        let second = ctrl.next_control_word(true, false, true, &fb);
        assert_eq!(first, control_word::FAULT_RESET);
        assert_eq!(second, 0);
    }
}
