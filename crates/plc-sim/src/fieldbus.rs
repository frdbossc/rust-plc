//! Simulated fieldbus rack (8 DI bytes, 8 DO bytes, 8 AI, 8 AO, 2 servo drives)
//! with thermal process physics and lock-free operator controls.

use core::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::Arc;

use plc_core::{scale_eng_to_raw, scale_raw_to_eng, Fieldbus, PlcError, ProcessImage};

use crate::drive::{SimDriveConfig, SimulatedDrive};

/// Lock-free handle shared between the supervisory CLI/UI thread and the
/// simulated fieldbus running inside the RT scan thread.
#[derive(Clone)]
pub struct SimControls {
    estop_healthy: Arc<AtomicBool>,
    power_good: Arc<AtomicBool>,
    start_btn: Arc<AtomicBool>,
    stop_btn: Arc<AtomicBool>,
    reset_btn: Arc<AtomicBool>,
    pending_drive0_fault: Arc<AtomicU16>,
    ambient_temp_x10: Arc<AtomicU16>,
}

impl Default for SimControls {
    fn default() -> Self {
        Self::new()
    }
}

impl SimControls {
    pub fn new() -> Self {
        Self {
            estop_healthy: Arc::new(AtomicBool::new(true)),
            power_good: Arc::new(AtomicBool::new(true)),
            start_btn: Arc::new(AtomicBool::new(false)),
            stop_btn: Arc::new(AtomicBool::new(false)),
            reset_btn: Arc::new(AtomicBool::new(false)),
            pending_drive0_fault: Arc::new(AtomicU16::new(0)),
            ambient_temp_x10: Arc::new(AtomicU16::new(220)), // 22.0 C
        }
    }

    pub fn set_estop_healthy(&self, healthy: bool) {
        self.estop_healthy.store(healthy, Ordering::Relaxed);
    }

    pub fn set_power_good(&self, ok: bool) {
        self.power_good.store(ok, Ordering::Relaxed);
    }

    pub fn set_start_button(&self, pressed: bool) {
        self.start_btn.store(pressed, Ordering::Relaxed);
    }

    pub fn set_stop_button(&self, pressed: bool) {
        self.stop_btn.store(pressed, Ordering::Relaxed);
    }

    pub fn set_reset_button(&self, pressed: bool) {
        self.reset_btn.store(pressed, Ordering::Relaxed);
    }

    pub fn inject_drive0_fault(&self, code: u16) {
        self.pending_drive0_fault.store(code, Ordering::Release);
    }

    pub fn set_ambient_temp_c(&self, temp_c: f64) {
        let clamped = (temp_c * 10.0).clamp(0.0, 1000.0) as u16;
        self.ambient_temp_x10.store(clamped, Ordering::Relaxed);
    }
}

/// Physical IO map (mirrors an industrial machine cell):
/// - `DI 0.0`: E-stop circuit healthy (`1` = safe, `0` = tripped)
/// - `DI 0.1`: Start pushbutton (momentary)
/// - `DI 0.2`: Stop pushbutton (momentary)
/// - `DI 0.3`: Fault reset pushbutton (momentary)
/// - `DI 0.4`: Axis 0 home sensor (active when |pos| < 500)
/// - `DI 0.5`: Axis 1 upper limit sensor (active when pos <= 200)
/// - `DI 0.6`: Part-present photoeye (virtual pulse while conveyor moves)
/// - `DI 0.7`: 24 V UPS Power-Good status (`1` = mains OK, `0` = power loss hold-up)
/// - `AI 0`:   Heater zone temperature (`0..27648` -> `0..200 °C`)
/// - `AQ 0`:   Heater SSR analog command (`0..27648` -> `0..100 %`)
pub struct SimulatedFieldbus {
    controls: SimControls,
    dt_secs: f64,
    operational: bool,
    drives: [SimulatedDrive; 2],
    heater_temp_c: f64,
    heater_cmd_pct: f64,
    last_outputs_byte0: u8,
}

impl SimulatedFieldbus {
    pub fn new(dt_secs: f64, controls: SimControls) -> Self {
        Self {
            controls,
            dt_secs,
            operational: false,
            drives: [
                SimulatedDrive::new(SimDriveConfig {
                    max_velocity: 250_000.0,
                    max_accel: 1_400_000.0,
                    pos_kp: 60.0,
                    max_following_error: 5_000.0,
                }),
                SimulatedDrive::new(SimDriveConfig {
                    max_velocity: 200_000.0,
                    max_accel: 1_500_000.0,
                    pos_kp: 65.0,
                    max_following_error: 4_000.0,
                }),
            ],
            heater_temp_c: 22.0,
            heater_cmd_pct: 0.0,
            last_outputs_byte0: 0,
        }
    }

    pub fn controls(&self) -> SimControls {
        self.controls.clone()
    }
}

impl Fieldbus<8, 8, 8, 8, 2> for SimulatedFieldbus {
    fn init(&mut self) -> Result<(), PlcError> {
        self.operational = true;
        Ok(())
    }

    fn read_inputs(&mut self, image: &mut ProcessImage<8, 8, 8, 8, 2>) -> Result<(), PlcError> {
        if !self.operational {
            return Err(PlcError::FieldbusNotInitialized);
        }

        let injected = self.controls.pending_drive0_fault.swap(0, Ordering::AcqRel);
        if injected != 0 {
            self.drives[0].inject_fault(injected);
        }

        image.di.clear();
        image
            .di
            .set(0, 0, self.controls.estop_healthy.load(Ordering::Relaxed));
        image
            .di
            .set(0, 1, self.controls.start_btn.load(Ordering::Relaxed));
        image
            .di
            .set(0, 2, self.controls.stop_btn.load(Ordering::Relaxed));
        image
            .di
            .set(0, 3, self.controls.reset_btn.load(Ordering::Relaxed));

        let ax0_pos = self.drives[0].position();
        let ax1_pos = self.drives[1].position();
        image.di.set(0, 4, ax0_pos.abs() < 500);
        image.di.set(0, 5, ax1_pos <= 200);
        image.di.set(0, 6, (ax0_pos.rem_euclid(40_000)) < 12_000);
        image
            .di
            .set(0, 7, self.controls.power_good.load(Ordering::Relaxed));

        let ambient = self.controls.ambient_temp_x10.load(Ordering::Relaxed) as f64 / 10.0;
        let tau = 4.0;
        let heater_gain = 1.6;
        let dt_temp = ((heater_gain * self.heater_cmd_pct) - (self.heater_temp_c - ambient)) / tau;
        self.heater_temp_c = (self.heater_temp_c + dt_temp * self.dt_secs).clamp(0.0, 200.0);

        image.ai[0] = scale_eng_to_raw(self.heater_temp_c, 0.0, 200.0, 0, 27_648);
        image.ai[1] = if (self.last_outputs_byte0 & 0x01) != 0 {
            10_000
        } else {
            0
        };

        image.axes_in[0] = self.drives[0].feedback();
        image.axes_in[1] = self.drives[1].feedback();

        Ok(())
    }

    fn write_outputs(&mut self, image: &ProcessImage<8, 8, 8, 8, 2>) -> Result<(), PlcError> {
        if !self.operational {
            return Err(PlcError::FieldbusNotInitialized);
        }

        self.last_outputs_byte0 = image.dq.byte(0);
        self.heater_cmd_pct = scale_raw_to_eng(image.aq[0], 0, 27_648, 0.0, 100.0);

        for (i, drive) in self.drives.iter_mut().enumerate() {
            drive.step(&image.axes_out[i], self.dt_secs);
        }

        Ok(())
    }

    fn safe_stop(&mut self) {
        self.operational = false;
        self.heater_cmd_pct = 0.0;
        self.last_outputs_byte0 = 0;
        for drive in &mut self.drives {
            drive.safe_disable();
        }
    }

    fn is_operational(&self) -> bool {
        self.operational
    }

    fn name(&self) -> &str {
        "sim"
    }
}
