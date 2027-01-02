//! What the compiler reports, and the codes.

use std::fmt;
use std::ops::Range;

macro_rules! codes {
    ($($name:ident = $code:literal, $meaning:literal;)*) => {
        /// The codes of chapter 13 of `docs/language.md`. A code never gets another meaning, and
        /// one that isn't used any more doesn't come back.
        pub mod codes {
            $(#[doc = $meaning] pub const $name: &str = $code;)*

            /// Every code with its meaning in one line, in the order of the codes.
            pub const ALL: &[(&str, &str)] = &[$(($code, $meaning),)*];
        }
    };
}

// `cargo xtask rules` compares this list with chapter 13.
codes! {
    BAD_CHARACTER = "E0101", "a character that isn't allowed";
    BAD_NUMBER = "E0102", "a number that is malformed, too large, or doesn't fit its type name";
    BAD_ADDRESS = "E0103", "an address that is malformed";
    NO_SUCH_ADDRESS = "E0104", "an address that doesn't exist";
    BAD_STRING = "E0105", "a string that isn't closed, is too long, or has a wrong character or escape";
    BAD_TIME = "E0106", "a time that is malformed or doesn't fit";
    NOT_UTF8 = "E0107", "the file isn't UTF-8";
    SCL_NAME = "E0108", "the SCL form `#name` or `\"name\"`";
    SYNTAX = "E0201", "something is missing or in the wrong place";
    NOT_CLOSED = "E0202", "a part, statement or comment that isn't closed";
    NESTED_TOO_DEEP = "E0203", "nested too deep";
    NOT_SUPPORTED = "E0204", "a part of the standard, SCL or TwinCAT that isn't supported";
    POWER_NEEDS_BRACKETS = "E0205", "`**` needs brackets here";
    NOT_IN_A_LOOP = "E0206", "`EXIT` or `CONTINUE` outside a loop";
    UNDECLARED = "E0301", "a name that isn't declared";
    DUPLICATE_NAME = "E0302", "a name that is declared twice";
    RESERVED_NAME = "E0303", "a name that is a word of the language";
    BAD_TYPE = "E0305", "an unknown type, or a type that isn't allowed here";
    NAME_TOO_LONG = "E0306", "a name that is too long";
    NOT_ONE_PROGRAM = "E0307", "no PROGRAM, or more than one";
    NEEDS_ITSELF = "E0308", "a type or constant that needs itself";
    BAD_SECTION = "E0309", "a section, CONSTANT, RETAIN or start value that isn't allowed here";
    EXTERNAL_MISMATCH = "E0310", "`VAR_EXTERNAL` doesn't match a global variable";
    BAD_AT = "E0311", "`AT` isn't allowed here, or the type doesn't fit the address";
    RECURSION = "E0312", "a POU that calls itself";
    BAD_PROPERTY = "E0313", "a property or start value of an `ALARM` that is missing, or in the wrong place";
    SHARED_TASK_RESOURCE = "E0314", "an output or an instance that two tasks use";
    BAD_MODIFIER = "E0315", "`OVERRIDE`, `FINAL` or `ABSTRACT` is missing, or doesn't fit";
    OVERRIDE_MISMATCH = "E0316", "a method or property that a block must have is missing, or has other parameters";
    BAD_REFERENCE = "E0317", "a variable that can't have a reference";
    TYPE_MISMATCH = "E0401", "a value of the wrong type";
    NOT_WRITABLE = "E0402", "something that can't be written";
    NOT_CONSTANT = "E0403", "a constant is needed here";
    OUT_OF_RANGE = "E0404", "a constant, index or bit number outside its range";
    BAD_BOUNDS = "E0405", "wrong array bounds, number of dimensions or string length";
    BAD_START_VALUE = "E0406", "a start value that doesn't match its array or structure";
    LOOP_VARIABLE_CHANGED = "E0407", "a FOR variable is changed in its loop";
    STEP_IS_ZERO = "E0408", "a step of 0";
    BAD_CASE_LABEL = "E0409", "a CASE label that occurs twice, or an empty range";
    DIVISION_BY_ZERO = "E0410", "division by a constant 0";
    BAD_INDEX = "E0411", "the wrong number of indexes, or an index on something that isn't an array";
    NO_SUCH_MEMBER = "E0412", "a member that doesn't exist or can't be used from here";
    BAD_LOOP_VARIABLE = "E0413", "a variable that can't be a FOR variable";
    NOT_CALLABLE = "E0501", "an unknown function or block, or something that can't be called";
    UNKNOWN_PARAMETER = "E0505", "an unknown parameter, or `:=` and `=>` mixed up";
    MISSING_PARAMETER = "E0506", "a parameter is missing";
    TOO_MANY_PARAMETERS = "E0507", "a parameter is given twice, or there are too many";
    PARAMETER_NAMES = "E0508", "parameters with and without names mixed, or names are needed";
    BAD_IN_OUT = "E0509", "this can't be passed to a `VAR_IN_OUT`";
    PROGRAM_TOO_LARGE = "E0601", "the program is too large";
    EXPRESSION_TOO_COMPLEX = "E0602", "the expression is too complex";
    TOO_MUCH_MEMORY = "E0603", "the program needs too much memory";
    CALLS_TOO_DEEP = "E0604", "calls are nested too deep";
    SOURCE_TOO_LARGE = "E0605", "too much source text";
    INTERNAL = "E0901", "a bug in the compiler";
    HIDES_GLOBAL = "W0101", "a local name hides a global variable";
    NEVER_CALLED = "W0102", "an instance that is never called";
    TEXT_IS_CUT = "W0103", "a start value that is too long for its STRING";
    SUPER_NOT_CALLED = "W0104", "the body of the block behind `EXTENDS` is never run";
    HIDES_MEMBER = "W0105", "a name in a method hides one of the block";
    SHARED_TASK_WRITE = "W0106", "a variable that two tasks write";
    TORN_TASK_READ = "W0107", "parts of a variable are read one after the other, while a faster task can replace it";
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Severity {
    /// There is no program.
    Error,
    /// The program is made anyway.
    Warning,
}

/// One problem in the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// One of [`codes`].
    pub code: &'static str,
    /// As in [`SourceFile::path`](super::SourceFile::path).
    pub file: String,
    /// Counts from 1.
    pub line: u32,
    /// Counts characters from 1.
    pub column: u32,
    /// Bytes in the file.
    pub span: Range<u32>,
    pub message: String,
    /// What to do about it, when the message doesn't say it.
    pub help: Option<String>,
}

/// `W` codes are warnings, all others errors.
pub(super) fn severity(code: &str) -> Severity {
    if code.starts_with('W') {
        Severity::Warning
    } else {
        Severity::Error
    }
}

impl Diagnostic {
    /// Follows from the code.
    pub fn severity(&self) -> Severity {
        severity(self.code)
    }
}

impl fmt::Display for Diagnostic {
    /// `src/main.st:3:7: [E0301] text`, without the help.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            code,
            file,
            line,
            column,
            message,
            ..
        } = self;
        write!(f, "{file}:{line}:{column}: [{code}] {message}")
    }
}

impl std::error::Error for Diagnostic {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_sorted_and_each_is_there_once() {
        assert!(codes::ALL.is_sorted_by(|a, b| a.0 < b.0));
    }

    #[test]
    fn a_problem_reads_well_and_knows_its_severity() {
        let mut problem = Diagnostic {
            code: codes::UNDECLARED,
            file: "src/main.st".to_string(),
            line: 3,
            column: 7,
            span: 40..45,
            message: "'speed' is not declared".to_string(),
            help: None,
        };
        assert_eq!(
            problem.to_string(),
            "src/main.st:3:7: [E0301] 'speed' is not declared"
        );
        assert_eq!(problem.severity(), Severity::Error);
        problem.code = codes::HIDES_GLOBAL;
        assert_eq!(problem.severity(), Severity::Warning);
    }
}
