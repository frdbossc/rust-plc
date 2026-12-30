//! Keywords, and names that ignore case.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::OnceLock;

/// A name as a key: upper and lower case are the same (R-1.3.2).
#[derive(Copy, Clone, Debug)]
pub struct NoCase<'a>(pub &'a str);

impl PartialEq for NoCase<'_> {
    fn eq(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(other.0)
    }
}

impl Eq for NoCase<'_> {}

impl Hash for NoCase<'_> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        let mut buffer = [0; 32];
        for chunk in self.0.as_bytes().chunks(buffer.len()) {
            let upper = &mut buffer[..chunk.len()];
            upper.copy_from_slice(chunk);
            upper.make_ascii_uppercase();
            state.write(upper);
        }
        state.write_u8(0xFF);
    }
}

macro_rules! keywords {
    ($($variant:ident $text:literal,)*) => {
        /// A word that can't be a name (R-1.3.5).
        #[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
        pub enum Keyword {
            $($variant,)*
            /// Reserved, but not supported. With the feature it belongs to.
            Unsupported(&'static str),
        }

        const SUPPORTED: &[(&str, Keyword)] = &[$(($text, Keyword::$variant),)*];

        impl Keyword {
            /// In upper case. For an unsupported word this is the feature.
            pub fn text(self) -> &'static str {
                match self {
                    $(Self::$variant => $text,)*
                    Self::Unsupported(feature) => feature,
                }
            }
        }
    };
}

keywords! {
    Program "PROGRAM", EndProgram "END_PROGRAM",
    Function "FUNCTION", EndFunction "END_FUNCTION",
    FunctionBlock "FUNCTION_BLOCK", EndFunctionBlock "END_FUNCTION_BLOCK",
    Interface "INTERFACE", EndInterface "END_INTERFACE",
    Method "METHOD", EndMethod "END_METHOD",
    Property "PROPERTY", EndProperty "END_PROPERTY",
    EndGet "END_GET", EndSet "END_SET",
    Extends "EXTENDS", Implements "IMPLEMENTS",
    This "THIS", Super "SUPER", Null "NULL",
    Type "TYPE", EndType "END_TYPE", Struct "STRUCT", EndStruct "END_STRUCT",
    Var "VAR", VarInput "VAR_INPUT", VarOutput "VAR_OUTPUT", VarInOut "VAR_IN_OUT",
    VarTemp "VAR_TEMP", VarGlobal "VAR_GLOBAL", VarExternal "VAR_EXTERNAL", EndVar "END_VAR",
    Constant "CONSTANT", Retain "RETAIN", At "AT", Array "ARRAY", Of "OF",
    If "IF", Then "THEN", Elsif "ELSIF", Else "ELSE", EndIf "END_IF",
    Case "CASE", EndCase "END_CASE",
    For "FOR", To "TO", By "BY", Do "DO", EndFor "END_FOR",
    While "WHILE", EndWhile "END_WHILE",
    Repeat "REPEAT", Until "UNTIL", EndRepeat "END_REPEAT",
    Exit "EXIT", Continue "CONTINUE", Return "RETURN",
    And "AND", Or "OR", Xor "XOR", Not "NOT", Mod "MOD", True "TRUE", False "FALSE",
    Bool "BOOL", Byte "BYTE", Word "WORD", Dword "DWORD", Lword "LWORD",
    Sint "SINT", Usint "USINT", Int "INT", Uint "UINT", Dint "DINT", Udint "UDINT",
    Lint "LINT", Ulint "ULINT", Real "REAL", Lreal "LREAL", Time "TIME", String "STRING",
}

/// Reserved words with the name of their feature (R-1.3.7).
const UNSUPPORTED: &[(&str, &[&str])] = &[
    ("NON_RETAIN", &["NON_RETAIN"]),
    ("PERSISTENT (use RETAIN)", &["PERSISTENT"]),
    ("VAR_ACCESS", &["VAR_ACCESS"]),
    ("VAR_CONFIG", &["VAR_CONFIG"]),
    ("VAR_INST", &["VAR_INST"]),
    ("VAR_STAT (use VAR)", &["VAR_STAT"]),
    (
        "a configuration in the program (the settings are in machine.toml)",
        &[
            "CONFIGURATION",
            "END_CONFIGURATION",
            "RESOURCE",
            "END_RESOURCE",
        ],
    ),
    ("a namespace", &["NAMESPACE", "END_NAMESPACE"]),
    ("a class", &["CLASS", "END_CLASS"]),
    ("UNION", &["UNION", "END_UNION"]),
    (
        "a pointer or reference (use VAR_IN_OUT)",
        &["POINTER", "REFERENCE", "REF_TO"],
    ),
    ("CHAR (use STRING[1])", &["CHAR"]),
    (
        "a string with wide characters (use STRING)",
        &["WCHAR", "WSTRING"],
    ),
    (
        "LTIME (use TIME, which has 64 bits and nanoseconds)",
        &["LTIME"],
    ),
    (
        "a type for date or time of day",
        &[
            "DATE",
            "LDATE",
            "TIME_OF_DAY",
            "TOD",
            "LTOD",
            "DATE_AND_TIME",
            "DT",
            "LDT",
        ],
    ),
    ("AND_THEN (AND already skips its right side)", &["AND_THEN"]),
    ("OR_ELSE (OR already skips its right side)", &["OR_ELSE"]),
    ("GOTO", &["GOTO"]),
];

impl Keyword {
    /// `None` when `word` is a normal name.
    pub fn find(word: &str) -> Option<Keyword> {
        static WORDS: OnceLock<HashMap<NoCase<'static>, Keyword>> = OnceLock::new();
        let words = WORDS.get_or_init(|| {
            let supported = SUPPORTED
                .iter()
                .map(|(text, keyword)| (NoCase(text), *keyword));
            let others = UNSUPPORTED.iter().flat_map(|(feature, words)| {
                let keyword = Keyword::Unsupported(feature);
                words.iter().map(move |word| (NoCase(word), keyword))
            });
            supported.chain(others).collect()
        });
        words.get(&NoCase(word)).copied()
    }

    /// Whether the word can never be a part of a statement or an expression, except as a
    /// function name. When a program declares it as a name by mistake, its uses can be read as
    /// that name, so that there is only one error.
    pub fn is_only_a_type(self) -> bool {
        matches!(
            self,
            Self::Unsupported(_)
                | Self::Bool
                | Self::Byte
                | Self::Word
                | Self::Dword
                | Self::Lword
                | Self::Sint
                | Self::Usint
                | Self::Int
                | Self::Uint
                | Self::Dint
                | Self::Udint
                | Self::Lint
                | Self::Ulint
                | Self::Real
                | Self::Lreal
                | Self::Time
                | Self::String
        )
    }
}

/// The name that looks most like `wrong`, for "did you mean". At most a few letters differ.
pub fn similar<'a>(wrong: &str, names: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let limit = match wrong.len() {
        0..=2 => return None,
        3..=5 => 1,
        _ => 2,
    };
    let distances = names.filter_map(|name| Some((distance(wrong, name, limit)?, name)));
    // With the same distance, the one that starts most like it.
    let same_start = |name: &str| {
        let pairs = wrong.bytes().zip(name.bytes());
        pairs.take_while(|(a, b)| a.eq_ignore_ascii_case(b)).count()
    };
    distances
        .min_by_key(|(d, name)| (*d, Reverse(same_start(name))))
        .map(|(_, name)| name)
}

/// How many letters must be added, removed, changed or swapped with their neighbour. `None` when
/// it is more than `limit`.
fn distance(a: &str, b: &str, limit: usize) -> Option<usize> {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    if a.len().abs_diff(b.len()) > limit || a.len() > 128 || b.len() > 128 {
        return None;
    }
    let same = |i: usize, j: usize| a[i].eq_ignore_ascii_case(&b[j]);
    // The last two rows of the usual table.
    let mut before: Vec<usize> = Vec::new();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for i in 0..a.len() {
        let mut next = vec![i + 1];
        for j in 0..b.len() {
            let mut best = (row[j] + usize::from(!same(i, j)))
                .min(row[j + 1] + 1)
                .min(next[j] + 1);
            if i > 0 && j > 0 && same(i, j - 1) && same(i - 1, j) {
                best = best.min(before[j - 1] + 1);
            }
            next.push(best);
        }
        before = std::mem::replace(&mut row, next);
    }
    row.last().copied().filter(|d| *d <= limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keywords_ignore_case() {
        assert_eq!(Keyword::find("End_If"), Some(Keyword::EndIf));
        assert_eq!(Keyword::find("step"), None);
        assert_eq!(Keyword::find("T"), None);
        let Some(Keyword::Unsupported(feature)) = Keyword::find("ltime") else {
            panic!("LTIME is reserved");
        };
        assert!(feature.contains("TIME"));
        for (text, keyword) in SUPPORTED {
            assert_eq!(Keyword::find(text), Some(*keyword));
            assert_eq!(keyword.text(), *text);
        }
    }

    #[test]
    fn names_that_look_alike() {
        let names = ["Speed", "SpeedMax", "Pressure", "ab"];
        for (wrong, expected) in [
            ("Sped", Some("Speed")),
            ("Psressure", Some("Pressure")),
            ("rpessure", Some("Pressure")),
            ("PRESURE", Some("Pressure")),
            ("Temperature", None),
            ("ac", None),
        ] {
            assert_eq!(similar(wrong, names.into_iter()), expected, "{wrong}");
        }
    }
}
