//! Zero-allocation IO Force Table (`%IX`, `%QX`, `%IW`, `%QW`, `%ENC`) for commissioning.
//!
//! Allows commissioning engineers to override individual input or output points
//! safely while surfacing an explicit `FORCE ACTIVE` diagnostic status.

use crate::types::{DigitalIo, ProcessImage};

const ENCODERS: usize = 4;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct ForceTable<const DI: usize, const DO: usize, const AI: usize, const AO: usize> {
    pub di_mask: DigitalIo<DI>,
    pub di_values: DigitalIo<DI>,
    pub dq_mask: DigitalIo<DO>,
    pub dq_values: DigitalIo<DO>,
    pub ai_mask: [bool; AI],
    pub ai_values: [i32; AI],
    pub aq_mask: [bool; AO],
    pub aq_values: [i32; AO],
    pub enc_mask: [bool; ENCODERS],
    pub enc_values: [i32; ENCODERS],
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize> Default
    for ForceTable<DI, DO, AI, AO>
{
    fn default() -> Self {
        Self::new()
    }
}

impl<const DI: usize, const DO: usize, const AI: usize, const AO: usize>
    ForceTable<DI, DO, AI, AO>
{
    pub const fn new() -> Self {
        Self {
            di_mask: DigitalIo::new(),
            di_values: DigitalIo::new(),
            dq_mask: DigitalIo::new(),
            dq_values: DigitalIo::new(),
            ai_mask: [false; AI],
            ai_values: [0; AI],
            aq_mask: [false; AO],
            aq_values: [0; AO],
            enc_mask: [false; ENCODERS],
            enc_values: [0; ENCODERS],
        }
    }

    #[inline]
    pub fn force_di(&mut self, byte: usize, bit: u8, value: bool) {
        self.di_mask.set(byte, bit, true);
        self.di_values.set(byte, bit, value);
    }

    #[inline]
    pub fn unforce_di(&mut self, byte: usize, bit: u8) {
        self.di_mask.set(byte, bit, false);
    }

    #[inline]
    pub fn force_dq(&mut self, byte: usize, bit: u8, value: bool) {
        self.dq_mask.set(byte, bit, true);
        self.dq_values.set(byte, bit, value);
    }

    #[inline]
    pub fn unforce_dq(&mut self, byte: usize, bit: u8) {
        self.dq_mask.set(byte, bit, false);
    }

    #[inline]
    pub fn force_ai(&mut self, channel: usize, raw_value: i32) {
        if channel < AI {
            self.ai_mask[channel] = true;
            self.ai_values[channel] = raw_value;
        }
    }

    #[inline]
    pub fn unforce_ai(&mut self, channel: usize) {
        if channel < AI {
            self.ai_mask[channel] = false;
        }
    }

    #[inline]
    pub fn force_aq(&mut self, channel: usize, raw_value: i32) {
        if channel < AO {
            self.aq_mask[channel] = true;
            self.aq_values[channel] = raw_value;
        }
    }

    #[inline]
    pub fn unforce_aq(&mut self, channel: usize) {
        if channel < AO {
            self.aq_mask[channel] = false;
        }
    }

    /// Forces the position of an encoder.
    #[inline]
    pub fn force_encoder(&mut self, channel: usize, position: i32) {
        if channel < ENCODERS {
            self.enc_mask[channel] = true;
            self.enc_values[channel] = position;
        }
    }

    #[inline]
    pub fn unforce_encoder(&mut self, channel: usize) {
        if channel < ENCODERS {
            self.enc_mask[channel] = false;
        }
    }

    pub fn clear_all(&mut self) {
        *self = Self::new();
    }

    #[inline]
    pub fn active_count(&self) -> usize {
        let mut count = 0usize;
        for &b in self.di_mask.as_bytes() {
            count += b.count_ones() as usize;
        }
        for &b in self.dq_mask.as_bytes() {
            count += b.count_ones() as usize;
        }
        for &m in &self.ai_mask {
            if m {
                count += 1;
            }
        }
        for &m in &self.aq_mask {
            if m {
                count += 1;
            }
        }
        for &m in &self.enc_mask {
            if m {
                count += 1;
            }
        }
        count
    }

    #[inline]
    pub fn is_active(&self) -> bool {
        self.active_count() > 0
    }

    /// Applies forced input overrides after `fieldbus.read_inputs()` and before `program.step()`.
    #[inline]
    pub fn apply_inputs<const AXES: usize>(&self, image: &mut ProcessImage<DI, DO, AI, AO, AXES>) {
        let mask_bytes = self.di_mask.as_bytes();
        let val_bytes = self.di_values.as_bytes();
        let dst = image.di.as_bytes_mut();
        for i in 0..DI {
            let m = mask_bytes[i];
            if m != 0 {
                dst[i] = (dst[i] & !m) | (val_bytes[i] & m);
            }
        }
        for ch in 0..AI {
            if self.ai_mask[ch] {
                image.ai[ch] = self.ai_values[ch];
            }
        }
        for ch in 0..ENCODERS {
            if self.enc_mask[ch] {
                image.encoders_in[ch].position = self.enc_values[ch];
            }
        }
    }

    /// Applies forced output overrides after `program.step()` and before `fieldbus.write_outputs()`.
    #[inline]
    pub fn apply_outputs<const AXES: usize>(&self, image: &mut ProcessImage<DI, DO, AI, AO, AXES>) {
        let mask_bytes = self.dq_mask.as_bytes();
        let val_bytes = self.dq_values.as_bytes();
        let dst = image.dq.as_bytes_mut();
        for i in 0..DO {
            let m = mask_bytes[i];
            if m != 0 {
                dst[i] = (dst[i] & !m) | (val_bytes[i] & m);
            }
        }
        for ch in 0..AO {
            if self.aq_mask[ch] {
                image.aq[ch] = self.aq_values[ch];
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forces_and_unforces_digital_and_analog_points() {
        let mut img = ProcessImage::<2, 2, 2, 2, 1>::new();
        img.di.set(0, 0, true);
        img.dq.set(0, 2, false);
        img.ai[0] = 1000;

        let mut ft = ForceTable::<2, 2, 2, 2>::new();
        assert!(!ft.is_active());

        ft.force_di(0, 0, false);
        ft.force_dq(0, 2, true);
        ft.force_ai(0, 27_648);
        ft.force_encoder(3, -7);
        assert_eq!(ft.active_count(), 4);

        ft.apply_inputs(&mut img);
        ft.apply_outputs(&mut img);
        assert!(!img.di.get(0, 0));
        assert!(img.dq.get(0, 2));
        assert_eq!(img.ai[0], 27_648);
        assert_eq!(img.encoders_in[3].position, -7);

        ft.unforce_encoder(3);
        assert_eq!(ft.active_count(), 3);
        ft.clear_all();
        assert_eq!(ft.active_count(), 0);
    }
}
