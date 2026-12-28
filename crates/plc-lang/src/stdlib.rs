//! The standard functions of chapter 9 and the conversions of chapter 5, as tables.

use plc_vm::memory::MAX_INPUTS;
use plc_vm::{Block, Elementary};

use super::types::{is_bits, is_integer, is_real};

macro_rules! functions {
    ($($name:ident $text:literal ($($parameter:literal: $ty:ident),*) $repeats:literal $allowed:ident -> $result:ident;)*) => {
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
        pub enum Function { $($name,)* }

        /// Every standard function, except the conversions.
        pub const FUNCTIONS: &[Signature] = &[$(Signature {
            function: Function::$name,
            name: $text,
            parameters: &[$(Parameter { name: $parameter, ty: ParameterType::$ty },)*],
            repeats: $repeats,
            allowed: Allowed::$allowed,
            result: ResultType::$result,
        },)*];
    };
}

#[derive(Clone, Debug, PartialEq)]
pub struct Signature {
    pub function: Function,
    pub name: &'static str,
    pub parameters: &'static [Parameter],
    /// More inputs like the last one may follow, up to [`MAX_INPUTS`]: `IN3`, `IN4`.
    pub repeats: bool,
    /// What the common type can be.
    pub allowed: Allowed,
    pub result: ResultType,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Parameter {
    pub name: &'static str,
    pub ty: ParameterType,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ParameterType {
    /// The common type of all these arguments (R-9.5.8).
    Common,
    Bool,
    Dint,
    /// A STRING of any length.
    Text,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ResultType {
    Common,
    Dint,
    Int,
    Time,
    /// `STRING[254]`.
    Text,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Allowed {
    /// There is no common type.
    Nothing,
    Numbers,
    NumbersAndTime,
    /// Numbers, which are then calculated as REAL or LREAL (R-6.4.9).
    AsReal,
    OnlyReal,
    OnlyBits,
    /// Elementary types, STRING and enumerations.
    Single,
}

functions! {
    Abs "ABS" ("IN": Common) false Numbers -> Common;
    Sqrt "SQRT" ("IN": Common) false AsReal -> Common;
    Ln "LN" ("IN": Common) false AsReal -> Common;
    Log "LOG" ("IN": Common) false AsReal -> Common;
    Exp "EXP" ("IN": Common) false AsReal -> Common;
    Sin "SIN" ("IN": Common) false AsReal -> Common;
    Cos "COS" ("IN": Common) false AsReal -> Common;
    Tan "TAN" ("IN": Common) false AsReal -> Common;
    Asin "ASIN" ("IN": Common) false AsReal -> Common;
    Acos "ACOS" ("IN": Common) false AsReal -> Common;
    Atan "ATAN" ("IN": Common) false AsReal -> Common;
    Atan2 "ATAN2" ("Y": Common, "X": Common) false AsReal -> Common;
    Expt "EXPT" ("IN1": Common, "IN2": Common) false AsReal -> Common;
    Trunc "TRUNC" ("IN": Common) false OnlyReal -> Dint;
    Min "MIN" ("IN1": Common, "IN2": Common) true NumbersAndTime -> Common;
    Max "MAX" ("IN1": Common, "IN2": Common) true NumbersAndTime -> Common;
    Limit "LIMIT" ("MN": Common, "IN": Common, "MX": Common) false NumbersAndTime -> Common;
    Sel "SEL" ("G": Bool, "IN0": Common, "IN1": Common) false Single -> Common;
    Mux "MUX" ("K": Dint, "IN0": Common) true Single -> Common;
    Move "MOVE" ("IN": Common) false Single -> Common;
    Shl "SHL" ("IN": Common, "N": Dint) false OnlyBits -> Common;
    Shr "SHR" ("IN": Common, "N": Dint) false OnlyBits -> Common;
    Rol "ROL" ("IN": Common, "N": Dint) false OnlyBits -> Common;
    Ror "ROR" ("IN": Common, "N": Dint) false OnlyBits -> Common;
    Len "LEN" ("IN": Text) false Nothing -> Int;
    Left "LEFT" ("IN": Text, "L": Dint) false Nothing -> Text;
    Right "RIGHT" ("IN": Text, "L": Dint) false Nothing -> Text;
    Mid "MID" ("IN": Text, "L": Dint, "P": Dint) false Nothing -> Text;
    Concat "CONCAT" ("IN1": Text, "IN2": Text) true Nothing -> Text;
    Insert "INSERT" ("IN1": Text, "IN2": Text, "P": Dint) false Nothing -> Text;
    Delete "DELETE" ("IN": Text, "L": Dint, "P": Dint) false Nothing -> Text;
    Replace "REPLACE" ("IN1": Text, "IN2": Text, "L": Dint, "P": Dint) false Nothing -> Text;
    Find "FIND" ("IN1": Text, "IN2": Text) false Nothing -> Int;
    NormX "NORM_X" ("MIN": Common, "VALUE": Common, "MAX": Common) false AsReal -> Common;
    ScaleX "SCALE_X" ("MIN": Common, "VALUE": Common, "MAX": Common) false AsReal -> Common;
    Time "TIME" () false Nothing -> Time;
}

impl Signature {
    /// Ignores case.
    pub fn find(name: &str) -> Option<&'static Signature> {
        FUNCTIONS.iter().find(|f| f.name.eq_ignore_ascii_case(name))
    }

    /// The highest number of arguments.
    pub fn most(&self) -> usize {
        let repeats = |p: &&Parameter| p.name.starts_with("IN") && p.name.len() > 2;
        if self.repeats {
            let others = self.parameters.iter().filter(|p| !repeats(p)).count();
            others + usize::from(MAX_INPUTS)
        } else {
            self.parameters.len()
        }
    }

    pub fn parameter(&self, position: usize) -> Option<Parameter> {
        let last = self.parameters.last()?;
        match self.parameters.get(position) {
            Some(parameter) => Some(*parameter),
            None => (position < self.most()).then_some(*last),
        }
    }

    /// Name of the parameter at a position, such as `IN3`.
    pub fn parameter_name(&self, position: usize) -> String {
        match (self.parameters.get(position), self.parameters.last()) {
            (Some(parameter), _) => parameter.name.to_string(),
            (None, Some(last)) => {
                let first: usize = last.name[2..].parse().unwrap_or(0);
                format!("IN{}", first + position + 1 - self.parameters.len())
            }
            (None, None) => String::new(),
        }
    }

    /// Position of the parameter with this name. Ignores case.
    pub fn position(&self, name: &str) -> Option<usize> {
        (0..self.most()).find(|i| self.parameter_name(*i).eq_ignore_ascii_case(name))
    }
}

/// One side of a conversion function.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Side {
    Elementary(Elementary),
    Text,
}

impl Side {
    fn find(name: &str) -> Option<Side> {
        if name.eq_ignore_ascii_case("STRING") {
            return Some(Side::Text);
        }
        super::literal::elementary(name).map(Side::Elementary)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Elementary(ty) => ty.name(),
            Self::Text => "STRING",
        }
    }
}

/// The two names of `X_TO_Y`. The first may be the name of an enumeration, with a `_TO_` of its
/// own.
pub fn split_conversion(name: &str) -> Option<(&str, &str)> {
    let at = name.to_ascii_uppercase().rfind("_TO_")?;
    Some((&name[..at], &name[at + 4..]))
}

/// The sides of `X_TO_Y`, when both are types. The conversion may still not exist.
pub fn conversion_sides(name: &str) -> Option<(Side, Side)> {
    let (from, to) = split_conversion(name)?;
    Some((Side::find(from)?, Side::find(to)?))
}

/// Whether `X_TO_Y` exists: the table of R-5.2.1.
pub fn conversion_exists(from: Side, to: Side) -> bool {
    #[derive(Copy, Clone, PartialEq)]
    enum Group {
        Bool,
        Integer,
        Bits,
        Real,
        Time,
        Text,
    }
    use Group::*;
    let group = |side| match side {
        Side::Text => Text,
        Side::Elementary(Elementary::Bool) => Bool,
        Side::Elementary(Elementary::Time) => Time,
        Side::Elementary(ty) if is_integer(ty) => Integer,
        Side::Elementary(ty) if is_bits(ty) => Bits,
        Side::Elementary(ty) => {
            debug_assert!(is_real(ty));
            Real
        }
    };
    let targets: &[Group] = match group(from) {
        Bool => &[Integer, Bits, Text],
        Integer => &[Bool, Integer, Bits, Real, Time, Text],
        Bits => &[Bool, Integer, Bits],
        Real => &[Integer, Real, Time, Text],
        Time => &[Integer, Real],
        Text => &[Bool, Integer, Real],
    };
    from != to && targets.contains(&group(to))
}

/// The conversion functions with these names.
pub fn conversion(name: &str) -> Option<(Side, Side)> {
    conversion_sides(name).filter(|(from, to)| conversion_exists(*from, *to))
}

/// The type of the property `Class` of an `ALARM` (R-9.10.7). Every project has it.
pub const ALARM_CLASS: &str = "TYPE AlarmClass : (Error, Warning, Info); END_TYPE";

/// Whether a function, block or type of the standard library has this name (R-1.3.6).
pub fn is_standard(name: &str) -> bool {
    Signature::find(name).is_some()
        || Block::from_name(name).is_some()
        || conversion(name).is_some()
        || name.eq_ignore_ascii_case("AlarmClass")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_parameters() {
        let max = Signature::find("max").unwrap();
        assert_eq!(max.most(), 16);
        assert_eq!(max.parameter_name(0), "IN1");
        assert_eq!(max.parameter_name(15), "IN16");
        assert_eq!(max.position("in7"), Some(6));
        assert_eq!((max.position("IN0"), max.position("IN17")), (None, None));
        let mux = Signature::find("MUX").unwrap();
        assert_eq!(mux.most(), 17);
        assert_eq!(
            (mux.position("K"), mux.position("IN15")),
            (Some(0), Some(16))
        );
        assert_eq!(mux.parameter(16).map(|p| p.ty), Some(ParameterType::Common));
        assert_eq!(mux.parameter(17), None);
        let limit = Signature::find("LIMIT").unwrap();
        assert_eq!((limit.most(), limit.position("MX")), (3, Some(2)));
        assert_eq!(Signature::find("TIME").unwrap().most(), 0);
    }

    #[test]
    fn names_of_conversions() {
        let int = Side::Elementary(Elementary::Int);
        assert_eq!(conversion("int_TO_string"), Some((int, Side::Text)));
        assert_eq!(conversion("INT_TO_INT"), None);
        assert_eq!(conversion("REAL_TO_WORD"), None);
        assert_eq!(conversion("INT"), None);
        assert_eq!(split_conversion("A_TO_B_TO_INT"), Some(("A_TO_B", "INT")));
        assert!(is_standard("ton") && is_standard("Word_To_Int") && !is_standard("PID"));
    }
}
