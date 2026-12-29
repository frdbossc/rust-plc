//! The simulated bus: 8 bytes of digital inputs and outputs, 8 analog inputs and outputs,
//! 4 encoders and 2 drives.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use plc_core::{ChannelStatus, Fieldbus, PlcError, ProcessImage};
use plc_rt::{triple_buffer, TripleBufferReader, TripleBufferWriter};

use crate::drive::{SimDriveConfig, SimulatedDrive};

type Image = ProcessImage<8, 8, 8, 8, 2>;

/// What the simulated sensors give.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct InputImage {
    /// Bit `n` of byte `b` is `%IXb.n`.
    pub digital: [u8; 8],
    pub analog: [i32; 8],
    pub ai_status: [ChannelStatus; 8],
    pub encoders: [i32; 4],
    pub encoder_errors: [bool; 4],
}

/// Sets inputs from any thread. All clones set the same inputs.
#[derive(Clone)]
pub struct SimInputs(Arc<Mutex<(InputImage, TripleBufferWriter<InputImage>)>>);

impl SimInputs {
    /// Changes inputs. The scan sees all changes of one call at the same time.
    pub fn update(&self, change: impl FnOnce(&mut InputImage)) {
        let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (image, writer) = &mut *guard;
        change(image);
        writer.publish(*image);
    }

    /// Does nothing when the address doesn't exist, like the setters below.
    pub fn set_digital(&self, byte: usize, bit: u8, value: bool) {
        self.update(|image| {
            if let (Some(byte), 0..=7) = (image.digital.get_mut(byte), bit) {
                *byte = *byte & !(1 << bit) | u8::from(value) << bit;
            }
        });
    }

    pub fn set_analog(&self, channel: usize, value: i32) {
        self.update(|image| {
            if let Some(slot) = image.analog.get_mut(channel) {
                *slot = value;
            }
        });
    }

    pub fn set_ai_status(&self, channel: usize, status: ChannelStatus) {
        self.update(|image| {
            if let Some(slot) = image.ai_status.get_mut(channel) {
                *slot = status;
            }
        });
    }

    pub fn set_encoder(&self, channel: usize, position: i32) {
        self.update(|image| {
            if let Some(slot) = image.encoders.get_mut(channel) {
                *slot = position;
            }
        });
    }

    pub fn set_encoder_error(&self, channel: usize, error: bool) {
        self.update(|image| {
            if let Some(slot) = image.encoder_errors.get_mut(channel) {
                *slot = error;
            }
        });
    }
}

pub struct SimulatedFieldbus {
    inputs: SimInputs,
    reader: TripleBufferReader<InputImage>,
    outputs: Image,
    drives: [SimulatedDrive; 2],
    period_s: f64,
    operational: bool,
}

impl SimulatedFieldbus {
    /// `period` is the scan time; the drives move by it in each scan.
    pub fn new(period: Duration) -> Self {
        let (writer, reader) = triple_buffer(InputImage::default());
        let drive = SimulatedDrive::new(SimDriveConfig::default());
        Self {
            inputs: SimInputs(Arc::new(Mutex::new((InputImage::default(), writer)))),
            reader,
            outputs: Image::new(),
            drives: [drive.clone(), drive],
            period_s: period.as_secs_f64(),
            operational: false,
        }
    }

    pub fn inputs(&self) -> SimInputs {
        self.inputs.clone()
    }

    /// The process image of the last write. Only its outputs have a meaning.
    pub fn outputs(&self) -> &Image {
        &self.outputs
    }
}

impl Fieldbus<8, 8, 8, 8, 2> for SimulatedFieldbus {
    fn init(&mut self) -> Result<(), PlcError> {
        self.operational = true;
        Ok(())
    }

    fn read_inputs(&mut self, image: &mut Image) -> Result<(), PlcError> {
        if !self.operational {
            return Err(PlcError::FieldbusNotInitialized);
        }
        let inputs = self.reader.read();
        *image.di.as_bytes_mut() = inputs.digital;
        image.ai = inputs.analog;
        image.ai_status = inputs.ai_status;
        for ((encoder, position), error) in image
            .encoders_in
            .iter_mut()
            .zip(inputs.encoders)
            .zip(inputs.encoder_errors)
        {
            encoder.position = position;
            encoder.error = error;
        }
        for (feedback, drive) in image.axes_in.iter_mut().zip(&self.drives) {
            *feedback = drive.feedback();
        }
        Ok(())
    }

    fn write_outputs(&mut self, image: &Image) -> Result<(), PlcError> {
        if !self.operational {
            return Err(PlcError::FieldbusNotInitialized);
        }
        self.outputs = *image;
        for (drive, command) in self.drives.iter_mut().zip(&image.axes_out) {
            drive.step(command, self.period_s);
        }
        Ok(())
    }

    fn safe_stop(&mut self) {
        self.operational = false;
        self.outputs.clear_outputs();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn bus() -> SimulatedFieldbus {
        let mut bus = SimulatedFieldbus::new(Duration::from_millis(1));
        bus.init().unwrap();
        bus
    }

    #[test]
    fn inputs_stay_until_they_are_set_again() {
        let mut bus = bus();
        let inputs = bus.inputs();
        let from_thread = inputs.clone();
        std::thread::spawn(move || {
            from_thread.set_digital(1, 7, true);
            from_thread.set_analog(3, -5);
            from_thread.set_encoder(2, 1_000);
        })
        .join()
        .unwrap();

        for _ in 0..3 {
            let mut image = Image::new();
            bus.read_inputs(&mut image).unwrap();
            assert_eq!(image.di.as_bytes(), &[0, 128, 0, 0, 0, 0, 0, 0]);
            assert_eq!(image.ai, [0, 0, 0, -5, 0, 0, 0, 0]);
            assert_eq!(image.encoders_in[2].position, 1_000);
            image.dq.set(1, 7, false);
            bus.write_outputs(&image).unwrap();
        }

        inputs.set_digital(1, 7, false);
        inputs.set_digital(1, 0, true);
        let mut image = Image::new();
        bus.read_inputs(&mut image).unwrap();
        assert_eq!(image.di.byte(1), 1);
        assert_eq!(image.ai[3], -5);
    }

    #[test]
    fn addresses_that_do_not_exist_are_ignored() {
        let mut bus = bus();
        let inputs = bus.inputs();
        inputs.set_digital(8, 0, true);
        inputs.set_digital(0, 8, true);
        inputs.set_analog(8, 1);
        inputs.set_encoder(4, 1);
        let mut image = Image::new();
        bus.read_inputs(&mut image).unwrap();
        assert_eq!(image.di.as_bytes(), &[0; 8]);
        assert_eq!(image.ai, [0; 8]);
    }

    #[test]
    fn channel_status_and_encoder_errors_flow_into_process_image() {
        let mut bus = bus();
        let inputs = bus.inputs();
        let fault = ChannelStatus {
            raw: 0x0040,
            underrange: false,
            overrange: false,
            error: true,
        };
        let overrange = ChannelStatus {
            raw: 0x0002,
            underrange: false,
            overrange: true,
            error: false,
        };
        inputs.set_ai_status(0, fault);
        inputs.set_ai_status(1, overrange);
        inputs.set_encoder_error(2, true);

        let mut image = Image::new();
        bus.read_inputs(&mut image).unwrap();
        assert_eq!(image.ai_status[0], fault);
        assert_eq!(image.ai_status[1], overrange);
        assert_eq!(image.ai_status[2], ChannelStatus::default());
        assert!(!image.encoders_in[0].error);
        assert!(image.encoders_in[2].error);
    }

    #[test]
    fn outputs_can_be_read_and_go_off_when_stopped() {
        let mut bus = bus();
        let mut image = Image::new();
        image.dq.set(2, 1, true);
        image.aq[4] = 12;
        bus.write_outputs(&image).unwrap();
        assert!(bus.outputs().dq.get(2, 1));
        assert_eq!(bus.outputs().aq[4], 12);

        bus.safe_stop();
        assert!(!bus.outputs().dq.get(2, 1));
        assert_eq!(bus.outputs().aq[4], 0);
        assert_eq!(
            bus.write_outputs(&image),
            Err(PlcError::FieldbusNotInitialized)
        );
    }
}
