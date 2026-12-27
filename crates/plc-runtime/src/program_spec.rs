//! Hot-reloadable PLC program specification (`project/program.toml`) and
//! fixed-size, zero-allocation `CompiledProgram` transferred to the RT scan
//! thread via a wait-free `TripleBuffer`.

use plc_core::MotionLimits;

use crate::sequence_spec::{CONVEYOR_PITCH_COUNTS, PRESS_STROKE_COUNTS, SEAL_DWELL_MS};

/// Fixed-size, `Copy`, zero-allocation compiled program image consumed by the
/// 1 kHz real-time scan thread for bumpless Online Change (Hot-Reload).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct CompiledProgram {
    /// Monotonically increasing online-change revision number (starts at 1).
    pub revision: u32,
    /// IEEE 802.3 CRC32 checksum of the canonical `program.toml` source text.
    pub crc32: u32,
    pub conveyor_pitch_counts: i32,
    pub press_stroke_counts: i32,
    pub press_dwell_ms: u64,
    pub ax0_limits: MotionLimits,
    pub ax1_limits: MotionLimits,
    pub heater_kp: f64,
    pub heater_ki: f64,
    pub heater_kd: f64,
    pub heater_default_setpoint_c: f64,
}

impl Default for CompiledProgram {
    fn default() -> Self {
        Self {
            revision: 1,
            crc32: crc32_bytes(DEFAULT_PROGRAM_TOML.as_bytes()),
            conveyor_pitch_counts: CONVEYOR_PITCH_COUNTS as i32,
            press_stroke_counts: PRESS_STROKE_COUNTS as i32,
            press_dwell_ms: u64::from(SEAL_DWELL_MS),
            ax0_limits: MotionLimits {
                max_velocity: 200_000.0,
                max_accel: 850_000.0,
                max_decel: 850_000.0,
                max_jerk: 18_000_000.0,
            },
            ax1_limits: MotionLimits {
                max_velocity: 160_000.0,
                max_accel: 950_000.0,
                max_decel: 950_000.0,
                max_jerk: 20_000_000.0,
            },
            heater_kp: 4.0,
            heater_ki: 0.45,
            heater_kd: 0.0,
            heater_default_setpoint_c: 85.0,
        }
    }
}

pub const DEFAULT_PROGRAM_TOML: &str = concat!(
    "# rust-plc Hot-Reloadable Machine Program Specification (100% Plain Text / Git-Native)\n\n",
    "[program]\n",
    "name = \"Packaging_Cell\"\n",
    "version = \"1.0.0\"\n\n",
    "[motion.conveyor]\n",
    "pitch_counts = 40000\n",
    "max_velocity = 200000.0\n",
    "max_accel = 850000.0\n",
    "max_jerk = 18000000.0\n\n",
    "[motion.press]\n",
    "stroke_counts = 20000\n",
    "dwell_ms = 200\n",
    "max_velocity = 160000.0\n",
    "max_accel = 950000.0\n",
    "max_jerk = 20000000.0\n\n",
    "[heater_pid]\n",
    "kp = 4.0\n",
    "ki = 0.45\n",
    "kd = 0.0\n",
    "default_setpoint_c = 85.0\n",
);

/// Standard IEEE 802.3 CRC32 (matches TIA-style program checksums).
pub fn crc32_bytes(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Parses and strictly validates `project/program.toml` into a zero-allocation
/// `CompiledProgram` safe to hand directly to the 1 kHz RT scan thread.
pub fn parse_program_toml(raw: &str, revision: u32) -> Result<CompiledProgram, String> {
    let mut prog = CompiledProgram {
        revision: revision.max(1),
        crc32: crc32_bytes(raw.as_bytes()),
        ..CompiledProgram::default()
    };

    #[derive(PartialEq, Eq)]
    enum Sec {
        None,
        Program,
        Conveyor,
        Press,
        HeaterPid,
    }
    let mut sec = Sec::None;

    for (line_no, line) in raw.lines().enumerate() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            sec = match trimmed {
                "[program]" => Sec::Program,
                "[motion.conveyor]" => Sec::Conveyor,
                "[motion.press]" => Sec::Press,
                "[heater_pid]" => Sec::HeaterPid,
                other => return Err(format!("line {}: unknown section {other}", line_no + 1)),
            };
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            return Err(format!("line {}: expected key = value", line_no + 1));
        };
        let key = k.trim();
        let val = v.trim();
        let parse_f64 = |field: &str| -> Result<f64, String> {
            let n = val
                .parse::<f64>()
                .map_err(|_| format!("line {}: invalid float for {field}", line_no + 1))?;
            if !n.is_finite() {
                return Err(format!(
                    "line {}: non-finite value for {field}",
                    line_no + 1
                ));
            }
            Ok(n)
        };

        match sec {
            Sec::Conveyor => match key {
                "pitch_counts" => {
                    prog.conveyor_pitch_counts = val
                        .parse::<i32>()
                        .map_err(|_| format!("line {}: invalid i32 pitch_counts", line_no + 1))?;
                }
                "max_velocity" => prog.ax0_limits.max_velocity = parse_f64("max_velocity")?,
                "max_accel" => {
                    let a = parse_f64("max_accel")?;
                    prog.ax0_limits.max_accel = a;
                    prog.ax0_limits.max_decel = a;
                }
                "max_jerk" => prog.ax0_limits.max_jerk = parse_f64("max_jerk")?,
                _ => {}
            },
            Sec::Press => match key {
                "stroke_counts" => {
                    prog.press_stroke_counts = val
                        .parse::<i32>()
                        .map_err(|_| format!("line {}: invalid i32 stroke_counts", line_no + 1))?;
                }
                "dwell_ms" => {
                    prog.press_dwell_ms = val
                        .parse::<u64>()
                        .map_err(|_| format!("line {}: invalid u64 dwell_ms", line_no + 1))?;
                }
                "max_velocity" => prog.ax1_limits.max_velocity = parse_f64("max_velocity")?,
                "max_accel" => {
                    let a = parse_f64("max_accel")?;
                    prog.ax1_limits.max_accel = a;
                    prog.ax1_limits.max_decel = a;
                }
                "max_jerk" => prog.ax1_limits.max_jerk = parse_f64("max_jerk")?,
                _ => {}
            },
            Sec::HeaterPid => match key {
                "kp" => prog.heater_kp = parse_f64("kp")?,
                "ki" => prog.heater_ki = parse_f64("ki")?,
                "kd" => prog.heater_kd = parse_f64("kd")?,
                "default_setpoint_c" => {
                    prog.heater_default_setpoint_c = parse_f64("default_setpoint_c")?;
                }
                _ => {}
            },
            Sec::Program | Sec::None => {}
        }
    }

    // Safety & physical engineering bounds checks (prevents nonsensical hot-reloads).
    if !(1_000..=500_000).contains(&prog.conveyor_pitch_counts) {
        return Err("motion.conveyor.pitch_counts must be in 1,000..=500,000".into());
    }
    if !(1_000..=200_000).contains(&prog.press_stroke_counts) {
        return Err("motion.press.stroke_counts must be in 1,000..=200,000".into());
    }
    if !(10..=30_000).contains(&prog.press_dwell_ms) {
        return Err("motion.press.dwell_ms must be in 10..=30,000 ms".into());
    }
    if prog.ax0_limits.max_velocity <= 0.0
        || prog.ax0_limits.max_accel <= 0.0
        || prog.ax0_limits.max_jerk <= 0.0
        || prog.ax1_limits.max_velocity <= 0.0
        || prog.ax1_limits.max_accel <= 0.0
        || prog.ax1_limits.max_jerk <= 0.0
    {
        return Err("all motion velocity, accel, and jerk limits must be > 0".into());
    }
    if prog.heater_kp < 0.0 || prog.heater_ki < 0.0 || prog.heater_kd < 0.0 {
        return Err("heater_pid gains (kp, ki, kd) must be >= 0".into());
    }
    if !(0.0..=180.0).contains(&prog.heater_default_setpoint_c) {
        return Err("heater_pid.default_setpoint_c must be in 0.0..=180.0 C".into());
    }

    Ok(prog)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_program_toml_and_rejects_unsafe_bounds() {
        let parsed = parse_program_toml(DEFAULT_PROGRAM_TOML, 2).expect("default must parse");
        assert_eq!(parsed.revision, 2);
        assert_eq!(parsed.conveyor_pitch_counts, 40_000);
        assert_eq!(parsed.press_dwell_ms, 200);
        assert_ne!(parsed.crc32, 0);

        let bad = "[motion.press]\ndwell_ms = 0\n";
        assert!(parse_program_toml(bad, 3).is_err());
    }
}
