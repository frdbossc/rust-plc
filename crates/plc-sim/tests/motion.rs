//! The motion blocks move both simulated drives over the process image, as a program would.

use std::time::Duration;

use plc_core::{
    AxisMotionKernel, Fieldbus, McMoveAbsolute, McPower, MotionLimits, PlcProgram, ProcessImage,
    ScanContext,
};
use plc_sim::SimulatedFieldbus;

type Image = ProcessImage<8, 8, 8, 8, 2>;

const LIMITS: MotionLimits = MotionLimits {
    max_velocity: 140_000.0,
    max_accel: 500_000.0,
    max_decel: 500_000.0,
    max_jerk: 4_000_000.0,
};

struct Axis {
    kernel: AxisMotionKernel,
    power: McPower,
    move_abs: McMoveAbsolute,
    target: f64,
}

struct TwoMoves([Axis; 2]);

impl PlcProgram<8, 8, 8, 8, 2> for TwoMoves {
    fn step(&mut self, ctx: &ScanContext, io: &mut Image) {
        for (i, axis) in self.0.iter_mut().enumerate() {
            io.axes_out[i] = axis.power.call(
                &mut axis.kernel,
                true,
                false,
                false,
                &io.axes_in[i],
                ctx.dt_secs,
            );
            if axis.power.status {
                axis.move_abs
                    .call(&mut axis.kernel, true, axis.target, LIMITS);
            }
        }
    }
}

#[test]
fn mc_move_absolute_brings_both_drives_to_their_target() {
    let mut program = TwoMoves([40_000.0, -25_000.0].map(|target| Axis {
        kernel: AxisMotionKernel::new(LIMITS),
        power: McPower::new(),
        move_abs: McMoveAbsolute::new(),
        target,
    }));
    let mut bus = SimulatedFieldbus::new(Duration::from_millis(1));
    bus.init().unwrap();
    let ctx = ScanContext {
        period_ns: 1_000_000,
        dt_secs: 0.001,
        ..ScanContext::default()
    };
    let mut image = Image::new();

    for scan in 0..2_000 {
        bus.read_inputs(&mut image).unwrap();
        for (feedback, command) in image.axes_in.iter().zip(&image.axes_out) {
            assert_eq!(feedback.error_code, 0, "drive fault in scan {scan}");
            let behind = (command.target_position - feedback.actual_position).abs();
            assert!(behind < 1_500, "{behind} counts behind in scan {scan}");
        }
        program.step(&ctx, &mut image);
        bus.write_outputs(&image).unwrap();
    }

    for (axis, feedback) in program.0.iter().zip(&image.axes_in) {
        assert!(axis.move_abs.done);
        let error = (f64::from(feedback.actual_position) - axis.target).abs();
        assert!(error <= 5.0, "{error} counts from the target");
    }
}
