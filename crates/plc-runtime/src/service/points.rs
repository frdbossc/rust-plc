//! Points of the process image: I/O, tags, forces and simulated inputs.

use plc_core::IoQuality;
use plc_project::{Address, Tag};
use plc_sim::InputImage;
use plc_vm::{Artifact, Elementary, TypeDef, Value};
use serde_json::{Map, Value as Json};

use crate::events::Severity;
use crate::json::{from_json, to_json};
use crate::state::State;
use crate::{io, lock, Forces, Image};

use super::{ForceView, IoView, Result, Service, ServiceError, TagView};

impl Service {
    /// Of the newest scan. An error when that is too long ago.
    pub fn io(&self) -> Result<IoView> {
        let frame = self.frame();
        self.check_frame()?;
        Ok(IoView::from(&frame.image))
    }

    pub fn tags(&self) -> Result<Vec<TagView>> {
        let forces = self.current_forces();
        let values = self.desk.look(self, |seen| {
            let forces = seen.copy.runs.then_some(&forces);
            self.tag_values(seen.artifact, &seen.copy.data, forces)
        })?;
        let frame = self.frame();
        let bus_fault = frame.state == State::Fault
            && frame.fault.is_some_and(|fault| fault.cause.is_bus_fault());
        let tags = self.tags.iter().zip(values);
        let view = |(tag, value): (&Tag, Option<(TypeDef, Value)>)| {
            let quality = tag_quality(tag, value.is_some(), &frame.image, bus_fault);
            TagView {
                name: tag.name.clone(),
                address: tag.address.clone(),
                ty: tag.data_type.clone(),
                safety: tag.safety,
                comment: tag.comment.clone(),
                value: value.map_or(Json::Null, |(ty, value)| to_json(value.to_plain(&ty))),
                quality: quality.as_str(),
            }
        };
        Ok(tags.map(view).collect())
    }

    pub(crate) fn current_forces(&self) -> Forces {
        lock(&self.forces).0
    }

    pub(crate) fn tag_list(&self) -> &[Tag] {
        &self.tags
    }

    /// For each tag the value at its address in `data`, or of the variable with its name. `forces`
    /// are for the outputs, when these are on. Forced inputs are in `data`, because the program
    /// sees them.
    pub(crate) fn tag_values(
        &self,
        artifact: &Artifact,
        data: &[u8],
        forces: Option<&Forces>,
    ) -> Vec<Option<(TypeDef, Value)>> {
        let read = |tag: &Tag| match tag.address.parse::<Address>() {
            Ok(address) => {
                let forces = forces.filter(|_| !address.is_input());
                let forced = forces.and_then(|forces| forced(forces, address));
                let value = forced.or_else(|| io::read(address, data))?;
                Some((address_type(address), value))
            }
            Err(_) => {
                let leaf = artifact.symbols.find(&tag.name)?;
                let value = artifact.symbols.read(&leaf, data)?;
                Some((artifact.symbols.get(leaf.ty)?.clone(), value))
            }
        };
        self.tags.iter().map(read).collect()
    }

    pub fn forces(&self) -> Vec<ForceView> {
        let forces = lock(&self.forces).0;
        Address::all()
            .filter_map(|address| {
                let value = forced(&forces, address)?;
                Some(ForceView {
                    address: address.to_string().trim_start_matches('%').to_string(),
                    value: to_json(value.to_plain(&address_type(address))),
                })
            })
            .collect()
    }

    pub fn force(&self, address: &str, value: &Json) -> Result<()> {
        let address = parse(address)?;
        let value = typed(address, value)?;
        self.check_scan()?;
        if !address.is_input() && self.frame().state == State::Fault {
            return Err(ServiceError::Conflict(format!(
                "{address} can't be forced while the PLC is in FAULT. A stop turns all outputs off"
            )));
        }
        let result = self.change_forces(|forces| set_force(forces, address, &value));
        // Also when the scan did not answer: it finds the force when it goes on.
        let value = value.to_plain(&address_type(address));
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
        // Without a scan all outputs are off, so the force is gone for sure.
        if self.died.get().is_some() {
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
            if !address.is_input() {
                return Err(ServiceError::Invalid(format!("{address} is not an input")));
            }
            changes.push((address, typed(address, value)?));
        }
        self.check_scan()?;
        sim.update(|image| {
            for (address, value) in changes {
                set_input(image, address, &value);
            }
        });
        self.settle()
    }
}

fn tag_quality(tag: &Tag, has_value: bool, image: &Image, bus_fault: bool) -> IoQuality {
    match tag.address.parse::<Address>() {
        Ok(_) if bus_fault => IoQuality::Bad,
        Ok(Address::Ai(ch)) => image
            .ai_status
            .get(usize::from(ch))
            .map_or(IoQuality::Bad, |status| status.quality()),
        Ok(Address::Enc(ch)) => match image.encoders_in.get(usize::from(ch)) {
            Some(enc) if !enc.error => IoQuality::Good,
            _ => IoQuality::Bad,
        },
        Ok(_) => IoQuality::Good,
        Err(_) if !has_value => IoQuality::Bad,
        Err(_) => IoQuality::Good,
    }
}

fn parse(text: &str) -> Result<Address> {
    text.parse()
        .map_err(|e: plc_project::AddressError| ServiceError::NotFound(e.to_string()))
}

/// A number has a sign here, although `%IW64` in a program is a WORD.
fn address_type(address: Address) -> TypeDef {
    TypeDef::Elementary(match address.size() {
        1 => Elementary::Bool,
        2 => Elementary::Int,
        _ => Elementary::Dint,
    })
}

/// `json` as a value for this address.
fn typed(address: Address, json: &Json) -> Result<Value> {
    let ty = address_type(address);
    let value = from_json(json).and_then(|plain| Value::from_plain(&ty, &plain));
    value.ok_or_else(|| {
        ServiceError::Invalid(format!("{address} takes {}, not {json}", ty.wanted()))
    })
}

// An `Address` is always inside the process image: `plc-project` checks the range.

fn forced(forces: &Forces, address: Address) -> Option<Value> {
    let int = |mask: &[bool], values: &[i32], ch: u8| {
        let ch = usize::from(ch);
        mask[ch].then(|| Value::Int(values[ch].into()))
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

/// `typed` made the value, so its type fits and a number has at most 32 bits.
fn set_force(forces: &mut Forces, address: Address, value: &Value) {
    match (address, value) {
        (Address::Di { byte, bit }, Value::Bool(v)) => forces.force_di(byte.into(), bit, *v),
        (Address::Dq { byte, bit }, Value::Bool(v)) => forces.force_dq(byte.into(), bit, *v),
        (Address::Ai(ch), Value::Int(v)) => forces.force_ai(ch.into(), *v as i32),
        (Address::Aq(ch), Value::Int(v)) => forces.force_aq(ch.into(), *v as i32),
        (Address::Enc(ch), Value::Int(v)) => forces.force_encoder(ch.into(), *v as i32),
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
fn set_input(image: &mut InputImage, address: Address, value: &Value) {
    match (address, value) {
        (Address::Di { byte, bit }, Value::Bool(v)) => {
            let byte = &mut image.digital[usize::from(byte)];
            *byte = *byte & !(1 << bit) | u8::from(*v) << bit;
        }
        (Address::Ai(ch), Value::Int(v)) => image.analog[usize::from(ch)] = *v as i32,
        (Address::Enc(ch), Value::Int(v)) => image.encoders[usize::from(ch)] = *v as i32,
        _ => {}
    }
}
