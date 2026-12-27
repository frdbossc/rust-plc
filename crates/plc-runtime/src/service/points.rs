//! Points of the process image: I/O, tags, forces and simulated inputs.

use plc_project::Address;
use plc_sim::InputImage;
use plc_vm::{Value, VarType, AI_CHANNELS, AQ_CHANNELS, DI_BYTES, DQ_BYTES, ENCODERS};
use serde_json::{Map, Value as Json};

use crate::events::Severity;
use crate::host::Frame;
use crate::value::{from_json, to_json};
use crate::{lock, Forces, Image};

use super::{ForceView, IoView, Result, Service, ServiceError, TagView};

impl Service {
    pub fn io(&self) -> IoView {
        IoView::from(&self.frame().image)
    }

    pub fn tags(&self) -> Vec<TagView> {
        let values = self.tag_values();
        self.tags
            .iter()
            .zip(values)
            .map(|(tag, (_, value))| TagView {
                name: tag.name.clone(),
                address: tag.address.clone(),
                ty: tag.data_type.clone(),
                safety: tag.safety,
                comment: tag.comment.clone(),
                value: value.map_or(Json::Null, to_json),
            })
            .collect()
    }

    /// Each tag with the value at its address, or of the variable with its name.
    pub fn tag_values(&self) -> Vec<(&str, Option<Value>)> {
        let program = lock(&self.program);
        let frame = self.frame();
        self.tags
            .iter()
            .map(|tag| {
                let value = match tag.address.parse() {
                    Ok(address) => Some(read(&frame, address)),
                    Err(_) => program
                        .artifact
                        .find(&tag.name)
                        .and_then(|s| frame.vars.read(s.ty, s.index)),
                };
                (tag.name.as_str(), value)
            })
            .collect()
    }

    pub fn forces(&self) -> Vec<ForceView> {
        let forces = lock(&self.forces).0;
        addresses()
            .filter_map(|address| {
                let value = forced(&forces, address)?;
                Some(ForceView {
                    address: address.to_string().trim_start_matches('%').to_string(),
                    value: to_json(value),
                })
            })
            .collect()
    }

    pub fn force(&self, address: &str, value: &Json) -> Result<()> {
        let address = parse(address)?;
        let value = typed(address, value)?;
        self.check_scan()?;
        let result = self.change_forces(|forces| set_force(forces, address, value));
        // Also when the scan did not answer: it finds the force when it goes on.
        let text = format!("{address} is forced to {}", to_json(value));
        self.log(Severity::Warn, "Force", text);
        result
    }

    /// Without an address: removes all forces.
    pub fn unforce(&self, address: Option<&str>) -> Result<()> {
        let (result, text) = match address {
            None => (
                self.change_forces(Forces::clear_all),
                "All forces are removed".to_string(),
            ),
            Some(address) => {
                let address = parse(address)?;
                (
                    self.change_forces(|forces| clear_force(forces, address)),
                    format!("{address} is no longer forced"),
                )
            }
        };
        self.log(Severity::Info, "Force", text);
        // After the end of the scan all outputs are off, so the force is gone for sure.
        if self.has_ended() {
            return Ok(());
        }
        result
    }

    fn change_forces(&self, change: impl FnOnce(&mut Forces)) -> Result<()> {
        let mut guard = lock(&self.forces);
        let (forces, writer) = &mut *guard;
        change(forces);
        writer.publish(*forces);
        drop(guard);
        self.settle()
    }

    /// Sets simulated inputs: all of them, or none when one is wrong.
    pub fn set_inputs(&self, inputs: &Map<String, Json>) -> Result<()> {
        let sim = self.sim.as_ref().ok_or_else(|| {
            ServiceError::Conflict("inputs can only be set with the simulator".to_string())
        })?;
        let mut changes = Vec::new();
        for (address, value) in inputs {
            let address = parse(address)?;
            if matches!(address, Address::Dq { .. } | Address::Aq(_)) {
                return Err(ServiceError::Invalid(format!("{address} is not an input")));
            }
            changes.push((address, typed(address, value)?));
        }
        self.check_scan()?;
        sim.update(|image| {
            for (address, value) in changes {
                set_input(image, address, value);
            }
        });
        self.settle()
    }
}

fn parse(text: &str) -> Result<Address> {
    text.parse()
        .map_err(|e: plc_project::AddressError| ServiceError::NotFound(e.to_string()))
}

/// `json` as a value for this address.
fn typed(address: Address, json: &Json) -> Result<Value> {
    let ty = match address {
        Address::Di { .. } | Address::Dq { .. } => VarType::Bool,
        Address::Ai(_) | Address::Aq(_) | Address::Enc(_) => VarType::Int,
    };
    from_json(ty, json)
        .ok_or_else(|| ServiceError::Invalid(format!("{address} takes a {ty} value, not {json}")))
}

/// Every address of the process image.
fn addresses() -> impl Iterator<Item = Address> {
    let bits = |bytes: usize| (0..bytes as u8).flat_map(|byte| (0..8).map(move |bit| (byte, bit)));
    let di = bits(DI_BYTES).map(|(byte, bit)| Address::Di { byte, bit });
    let dq = bits(DQ_BYTES).map(|(byte, bit)| Address::Dq { byte, bit });
    di.chain(dq)
        .chain((0..AI_CHANNELS as u8).map(Address::Ai))
        .chain((0..AQ_CHANNELS as u8).map(Address::Aq))
        .chain((0..ENCODERS as u8).map(Address::Enc))
}

// An `Address` is always inside the process image: `plc-project` checks the range.

fn read(frame: &Frame, address: Address) -> Value {
    let image: &Image = &frame.image;
    match address {
        Address::Di { byte, bit } => Value::Bool(image.di.get(byte.into(), bit)),
        Address::Dq { byte, bit } => Value::Bool(image.dq.get(byte.into(), bit)),
        Address::Ai(ch) => Value::Int(image.ai[usize::from(ch)]),
        Address::Aq(ch) => Value::Int(image.aq[usize::from(ch)]),
        Address::Enc(ch) => Value::Int(image.encoders_in[usize::from(ch)].position),
    }
}

fn forced(forces: &Forces, address: Address) -> Option<Value> {
    let int = |mask: &[bool], values: &[i32], ch: u8| {
        let ch = usize::from(ch);
        mask[ch].then(|| Value::Int(values[ch]))
    };
    match address {
        Address::Di { byte, bit } => {
            let byte = usize::from(byte);
            let on = forces.di_values.get(byte, bit);
            forces.di_mask.get(byte, bit).then_some(Value::Bool(on))
        }
        Address::Dq { byte, bit } => {
            let byte = usize::from(byte);
            let on = forces.dq_values.get(byte, bit);
            forces.dq_mask.get(byte, bit).then_some(Value::Bool(on))
        }
        Address::Ai(ch) => int(&forces.ai_mask, &forces.ai_values, ch),
        Address::Aq(ch) => int(&forces.aq_mask, &forces.aq_values, ch),
        Address::Enc(ch) => int(&forces.enc_mask, &forces.enc_values, ch),
    }
}

/// `typed` made the value, so its type fits.
fn set_force(forces: &mut Forces, address: Address, value: Value) {
    match (address, value) {
        (Address::Di { byte, bit }, Value::Bool(v)) => forces.force_di(byte.into(), bit, v),
        (Address::Dq { byte, bit }, Value::Bool(v)) => forces.force_dq(byte.into(), bit, v),
        (Address::Ai(ch), Value::Int(v)) => forces.force_ai(ch.into(), v),
        (Address::Aq(ch), Value::Int(v)) => forces.force_aq(ch.into(), v),
        (Address::Enc(ch), Value::Int(v)) => forces.force_encoder(ch.into(), v),
        _ => {}
    }
}

fn clear_force(forces: &mut Forces, address: Address) {
    match address {
        Address::Di { byte, bit } => forces.unforce_di(byte.into(), bit),
        Address::Dq { byte, bit } => forces.unforce_dq(byte.into(), bit),
        Address::Ai(ch) => forces.unforce_ai(ch.into()),
        Address::Aq(ch) => forces.unforce_aq(ch.into()),
        Address::Enc(ch) => forces.unforce_encoder(ch.into()),
    }
}

/// `set_inputs` lets only inputs through, with a value that fits.
fn set_input(image: &mut InputImage, address: Address, value: Value) {
    match (address, value) {
        (Address::Di { byte, bit }, Value::Bool(v)) => {
            let byte = &mut image.digital[usize::from(byte)];
            *byte = *byte & !(1 << bit) | u8::from(v) << bit;
        }
        (Address::Ai(ch), Value::Int(v)) => image.analog[usize::from(ch)] = v,
        (Address::Enc(ch), Value::Int(v)) => image.encoders[usize::from(ch)] = v,
        _ => {}
    }
}
