//! The map of R-10.4.2 between the process image and the bytes of `%I` and `%Q`. Provisional
//! until phase 4.

use plc_project::Address;
use plc_vm::memory::{
    Area, ANALOG_INPUTS, ANALOG_OUTPUTS, DIGITAL_INPUTS, DIGITAL_OUTPUTS, ENCODERS,
};
use plc_vm::{IoBytes, Value};

use crate::Image;

/// An analog value of more than 16 bits, which only a force or the simulator can give, becomes
/// the nearest INT (R-10.4.3).
fn as_int(value: i32) -> [u8; 2] {
    let value = value.clamp(i16::MIN.into(), i16::MAX.into());
    (value as i16).to_le_bytes()
}

/// Copies values into the bytes, one channel after the other from byte `start` on.
fn put<const N: usize>(bytes: &mut [u8], start: u32, values: impl Iterator<Item = [u8; N]>) {
    let (channels, _) = bytes[start as usize..].as_chunks_mut();
    for (channel, value) in channels.iter_mut().zip(values) {
        *channel = value;
    }
}

/// The value at an address, in the memory of a program from address 0. A number has a sign here.
pub fn read(address: Address, data: &[u8]) -> Option<Value> {
    let area = match address.is_input() {
        true => Area::Input,
        false => Area::Output,
    };
    let bytes = data.get(area.address(address.byte().into()) as usize..)?;
    Some(match address.bit() {
        Some(bit) => Value::Bool(bytes.first()? >> bit & 1 != 0),
        None if address.size() == 2 => Value::Int(i16::from_le_bytes(*bytes.first_chunk()?).into()),
        None => Value::Int(i32::from_le_bytes(*bytes.first_chunk()?).into()),
    })
}

/// What the program sees: the inputs, and the outputs of its last scan.
pub fn from_image(image: &Image) -> IoBytes {
    let mut io = IoBytes::default();
    let inputs = &mut io.inputs;
    let digital = image.di.as_bytes().iter().map(|byte| [*byte]);
    put(inputs, DIGITAL_INPUTS.start, digital);
    put(
        inputs,
        ANALOG_INPUTS.start,
        image.ai.iter().map(|v| as_int(*v)),
    );
    let positions = image.encoders_in.iter().map(|e| e.position.to_le_bytes());
    put(inputs, ENCODERS.start, positions);

    let outputs = &mut io.outputs;
    let digital = image.dq.as_bytes().iter().map(|byte| [*byte]);
    put(outputs, DIGITAL_OUTPUTS.start, digital);
    put(
        outputs,
        ANALOG_OUTPUTS.start,
        image.aq.iter().map(|v| as_int(*v)),
    );
    io
}

/// The outputs that the program wrote. An analog output is an INT.
pub fn outputs_to_image(io: &IoBytes, image: &mut Image) {
    let digital = &io.outputs[DIGITAL_OUTPUTS.start as usize..];
    for (value, byte) in image.dq.as_bytes_mut().iter_mut().zip(digital) {
        *value = *byte;
    }
    let (analog, _) = io.outputs[ANALOG_OUTPUTS.start as usize..].as_chunks();
    for (value, channel) in image.aq.iter_mut().zip(analog) {
        *value = i16::from_le_bytes(*channel).into();
    }
}

#[cfg(test)]
mod tests {
    use plc_vm::memory::{Area, IO_MAP};

    use super::*;

    /// `plc-project` and `plc-vm` each have the map, because neither may use the other.
    #[test]
    fn both_maps_have_the_same_points() {
        let mut points: Vec<_> = Address::all()
            .map(|a| (a.is_input(), u32::from(a.byte()), u32::from(a.size())))
            .collect();
        points.sort();
        points.dedup();
        let mut channels: Vec<_> = IO_MAP
            .iter()
            .flat_map(|c| (0..c.count).map(move |n| (c, c.byte(n).unwrap())))
            .map(|(c, byte)| (c.area == Area::Input, byte, c.size))
            .collect();
        channels.sort();
        assert_eq!(points, channels);
    }

    // R-10.4.2
    #[test]
    fn every_channel_is_at_its_byte() {
        let mut image = Image::new();
        for n in 0..8 {
            image.di.set_byte(n, 0x10 + n as u8);
            image.dq.set_byte(n, 0x20 + n as u8);
            image.ai[n] = 0x0100 * n as i32 + 1;
            image.aq[n] = 0x0100 * n as i32 + 2;
        }
        for (n, encoder) in image.encoders_in.iter_mut().enumerate() {
            encoder.position = 0x0100_0000 * n as i32 + 3;
        }
        let io = from_image(&image);
        let mut expected = IoBytes::default();
        for n in 0..8 {
            expected.inputs[n] = 0x10 + n as u8;
            expected.outputs[n] = 0x20 + n as u8;
            // Input n at 64 + 2 * n, and output n too.
            (expected.inputs[64 + 2 * n], expected.inputs[65 + 2 * n]) = (1, n as u8);
            (expected.outputs[64 + 2 * n], expected.outputs[65 + 2 * n]) = (2, n as u8);
        }
        for n in 0..4 {
            (expected.inputs[80 + 4 * n], expected.inputs[83 + 4 * n]) = (3, n as u8);
        }
        assert_eq!(io, expected);

        let mut back = Image::new();
        outputs_to_image(&io, &mut back);
        assert_eq!(
            (back.dq.as_bytes(), back.aq),
            (image.dq.as_bytes(), image.aq)
        );
        assert_eq!(back.di.as_bytes(), &[0; 8]);
    }

    // R-10.4.3
    #[test]
    fn analog_values_are_int() {
        let mut image = Image::new();
        image.ai = [40_000, -40_000, 32_767, -32_768, i32::MAX, i32::MIN, 0, -1];
        let io = from_image(&image);
        let (channels, _) = io.inputs[64..80].as_chunks();
        let values: Vec<_> = channels.iter().map(|c| i16::from_le_bytes(*c)).collect();
        assert_eq!(
            values,
            [32_767, -32_768, 32_767, -32_768, 32_767, -32_768, 0, -1]
        );

        // `%QW64 := 16#FFFF;`
        let mut io = IoBytes::default();
        io.outputs[64..66].copy_from_slice(&[0xFF, 0xFF]);
        outputs_to_image(&io, &mut image);
        assert_eq!(image.aq[0], -1);
    }
}
