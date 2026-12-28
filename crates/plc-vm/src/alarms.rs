//! The alarms of a program: every variable of type `ALARM`, with its text and class (section 9.10
//! of `docs/language.md`).
//!
//! These belong to the declaration and not to the memory of the program, so they stand in a list
//! of their own. [`Symbols`] say where each alarm is.

use alloc::format;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

use super::memory::{MAX_ALARMS, MAX_TEXT};
use super::op::operand_enum;
use super::paths::{count, index_text};
use super::{Block, Kind, Place, Symbol, Symbols, TypeDef, TypeId};

operand_enum! {
    /// The values of `AlarmClass`, in the order of their numbers.
    AlarmClass { Error, Warning, Info, }
}

impl AlarmClass {
    /// As in a program.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::Warning => "Warning",
            Self::Info => "Info",
        }
    }
}

/// Whether a character can stand in the text of an alarm (R-9.10.3). The text goes to logs and
/// screens, so it can't have a line end or another control character.
pub fn is_text_char(c: char) -> bool {
    u32::from(c) <= 0xFF && !c.is_control()
}

/// Whether a text says nothing: it has no characters, or only ones that nobody can see.
pub fn is_blank(text: &str) -> bool {
    text.chars().all(|c| c.is_whitespace() || c == '\u{AD}')
}

/// The declaration of an `ALARM`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AlarmText {
    /// The block or PROGRAM with the variable, or `None` for a global variable.
    pub owner: Option<TypeId>,
    /// Position in the members of the owner, or in [`Symbols::roots`].
    pub member: u32,
    pub class: AlarmClass,
    /// 1 to 254 characters, each one that [`is_text_char`] accepts, and not only blanks.
    pub text: Arc<str>,
}

/// One for each declaration that the program uses, by owner and position.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Alarms(pub Vec<AlarmText>);

/// One alarm of the running program. An `ALARM` in a block with ten instances gives ten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alarm {
    /// The path of the variable, such as `Main.Valves[3].Timeout`.
    pub path: String,
    /// Where `Active` is in the memory. One byte, 0 or 1.
    pub active: u32,
    /// Where `Waiting` is.
    pub waiting: u32,
    pub class: AlarmClass,
    /// Shared by all alarms of the same declaration.
    pub text: Arc<str>,
}

/// Whether this is the type of an alarm.
fn is_alarm(ty: Option<&TypeDef>) -> bool {
    let Some(TypeDef::Structure { name, kind, .. }) = ty else {
        return false;
    };
    // Nothing in a project can have this name.
    *kind == Kind::Block && name == Block::Alarm.name()
}

impl Symbols {
    /// How many alarms a program has, with all elements of arrays. More than
    /// [`MAX_ALARMS`] are refused (R-12.1.11). `u32::MAX` stands for that and everything above.
    pub fn count_alarms(&self) -> u32 {
        let counts = self.alarm_counts();
        let roots = self.roots.iter().map(|root| root.ty);
        roots.fold(0, |sum, ty| {
            sum.saturating_add(counts.get(ty.0 as usize).copied().unwrap_or(0))
        })
    }

    /// For each type, how many alarms a variable of it has.
    fn alarm_counts(&self) -> Vec<u32> {
        let mut counts: Vec<u32> = Vec::with_capacity(self.types.len());
        for ty in &self.types {
            let of = |ty: TypeId| counts.get(ty.0 as usize).copied().unwrap_or(0);
            let count = match ty {
                ty if is_alarm(Some(ty)) => 1,
                TypeDef::Structure { members, .. } => members
                    .iter()
                    .fold(0u32, |sum, m| sum.saturating_add(of(m.ty))),
                TypeDef::Array {
                    bounds, element, ..
                } => of(*element).saturating_mul(count(bounds)),
                _ => 0,
            };
            counts.push(count);
        }
        counts
    }
}

impl Alarms {
    /// Whether these are the alarms of `symbols`, which are checked already: one entry for each
    /// variable of type `ALARM`, with a right text, and not too many alarms.
    pub fn check(&self, symbols: &Symbols) -> bool {
        let is_sorted = self
            .0
            .is_sorted_by(|a, b| (a.owner, a.member) < (b.owner, b.member));
        let is_right = |alarm: &AlarmText| {
            let is_text = (1..=usize::from(MAX_TEXT)).contains(&alarm.text.chars().count())
                && alarm.text.chars().all(is_text_char)
                && !is_blank(&alarm.text);
            let members = match alarm.owner {
                None => Some(&symbols.roots),
                Some(owner) => symbols.get(owner).and_then(members),
            };
            let symbol = members.and_then(|members| members.get(alarm.member as usize));
            let is_shown = |symbol: &Symbol| !symbol.flags.hidden;
            is_text
                && symbol.is_some_and(|symbol| is_shown(symbol) && is_alarm(symbols.get(symbol.ty)))
        };
        // The places of `Active` and `Waiting` come from the block.
        let has_layout = |ty: &TypeDef| !is_alarm(Some(ty)) || is_layout(symbols, ty);
        let is_array_of_alarms = |ty: &TypeDef| matches!(ty, TypeDef::Array { element, .. } if is_alarm(symbols.get(*element)));
        let declared = |members: &[Symbol]| {
            let types = members.iter().map(|member| symbols.get(member.ty));
            types.filter(|ty| is_alarm(*ty)).count()
        };
        let inside = symbols.types.iter().filter_map(members);
        let all = declared(&symbols.roots) + inside.map(|m| declared(m)).sum::<usize>();

        is_sorted
            && self.0.iter().all(is_right)
            && self.0.len() == all
            && symbols.types.iter().all(has_layout)
            && !symbols.types.iter().any(is_array_of_alarms)
            && symbols.count_alarms() <= MAX_ALARMS
    }

    /// All alarms in the order of the variables. Not for the scan: it makes a list with all the
    /// paths. The symbols are those that [`Alarms::check`] accepted, as in each artifact.
    pub fn list(&self, symbols: &Symbols) -> Vec<Alarm> {
        let mut lister = Lister {
            texts: &self.0,
            symbols,
            counts: symbols.alarm_counts(),
            found: Vec::new(),
        };
        for (position, root) in symbols.roots.iter().enumerate() {
            lister.variable(None, position, root, "", 0);
        }
        lister.found
    }
}

fn members(ty: &TypeDef) -> Option<&Vec<Symbol>> {
    match ty {
        TypeDef::Structure { members, .. } => Some(members),
        _ => None,
    }
}

/// Whether the members are those of [`Block::Alarm`], at the same places.
fn is_layout(symbols: &Symbols, ty: &TypeDef) -> bool {
    let TypeDef::Structure { size, members, .. } = ty else {
        return false;
    };
    let block = Block::Alarm;
    let same = members.iter().zip(block.members()).all(|(symbol, member)| {
        symbol.name == member.name
            && symbol.place == Place::Byte(member.offset)
            && symbols.get(symbol.ty) == Some(&TypeDef::Elementary(member.ty))
    });
    same && members.len() == block.members().len() && *size == block.size()
}

struct Lister<'a> {
    texts: &'a [AlarmText],
    symbols: &'a Symbols,
    counts: Vec<u32>,
    found: Vec<Alarm>,
}

impl Lister<'_> {
    /// `path` is the one around it, and `start` where that is in the memory. Types are at most
    /// 32 deep.
    fn variable(
        &mut self,
        owner: Option<TypeId>,
        position: usize,
        symbol: &Symbol,
        path: &str,
        start: u32,
    ) {
        // Without this it would walk through every element of every array.
        let count_of = |ty: TypeId| self.counts.get(ty.0 as usize).copied().unwrap_or(0);
        let Place::Byte(offset) = symbol.place else {
            return;
        };
        if count_of(symbol.ty) == 0 {
            return;
        }
        let path = match path {
            "" => symbol.name.clone(),
            _ => format!("{path}.{}", symbol.name),
        };
        let at = start.wrapping_add(offset);
        let symbols = self.symbols;
        if !is_alarm(symbols.get(symbol.ty)) {
            return self.inside(symbol.ty, path, at);
        }
        let key = (owner, position as u32);
        let found = self
            .texts
            .binary_search_by_key(&key, |text| (text.owner, text.member));
        let text = found.ok().and_then(|found| self.texts.get(found));
        let offset = |name| Block::Alarm.offset(name).unwrap_or(0);
        self.found.extend(text.map(|text| Alarm {
            path,
            active: at.wrapping_add(offset("Active")),
            waiting: at.wrapping_add(offset("Waiting")),
            class: text.class,
            text: text.text.clone(),
        }));
    }

    fn inside(&mut self, ty: TypeId, path: String, at: u32) {
        match self.symbols.get(ty) {
            Some(TypeDef::Structure { members, .. }) => {
                for (position, member) in members.iter().enumerate() {
                    self.variable(Some(ty), position, member, &path, at);
                }
            }
            Some(TypeDef::Array {
                bounds,
                element,
                stride,
            }) => {
                for number in 0..count(bounds) {
                    let path = format!("{path}{}", index_text(bounds, number));
                    let at = at.wrapping_add(number.wrapping_mul(*stride));
                    self.inside(*element, path, at);
                }
            }
            _ => {}
        }
    }
}
