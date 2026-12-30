//! Source text.

use plc_lang::lexer::{Sym, TokenKind};
use plc_lang::literal::{self, Literal, Value};
use plc_lang::names::{Keyword, NoCase};
use plc_vm::Elementary;

use crate::support::*;

/// What `number` gives for a text without type.
fn integer(text: &str) -> Option<u64> {
    match literal::number(text) {
        Ok(Literal::Integer(value)) => Some(value),
        _ => None,
    }
}

fn real(text: &str) -> Option<f64> {
    match literal::number(text) {
        Ok(Literal::Real(value)) => Some(value),
        _ => None,
    }
}

/// All of `texts` are one token with this error.
fn refused(code: &str, texts: &[&str]) {
    for text in texts {
        assert_eq!(lexer_errors(text), [(code, 1)], "{text}");
        assert_eq!(one_bad_token(text), *text);
    }
}

// 1.1 Characters and lines

// R-1.1.2
#[test]
fn a_byte_order_mark_is_only_allowed_at_the_start() {
    assert_eq!(words("\u{feff}a"), ["a"]);
    assert_eq!(lexer_errors("\u{feff}a"), []);
    assert_eq!(lexer_errors("\u{feff}\u{feff}a"), [("E0101", 1)]);
    assert_eq!(lexer_errors("a\n\u{feff}"), [("E0101", 2)]);
}

// R-1.1.3
#[test]
fn cr_lf_and_crlf_each_end_one_line() {
    for (text, line) in [
        ("?", 1),
        ("\n?", 2),
        ("\r?", 2),
        ("\r\n?", 2),
        ("\n\r?", 3),
        ("a\r\n\r\nb\r\rc\n\n?", 7),
        ("(*\r\n*)\r?", 3),
    ] {
        assert_eq!(lexer_errors(text), [("E0101", line)], "{text:?}");
    }
}

// R-1.1.4
#[test]
fn blanks_only_separate_words() {
    for text in ["a:=b;", " a\t:=\r\nb\n\n;", "a // x\n := b\r;"] {
        assert_eq!(words(text), ["a", ":=", "b", ";"], "{text:?}");
    }
    assert_eq!(words("a b"), ["a", "b"]);
    // A line end inside a literal ends it.
    assert_eq!(lexer_errors("'ab\nc"), [("E0105", 1)]);
    assert_eq!(words("1_\n0"), ["1_", "0"]);
    assert_eq!(lexer_errors("1_\n0"), [("E0102", 1)]);
}

// R-1.1.5
#[test]
fn characters_that_hide_code_are_refused_everywhere() {
    let ranges = [
        ('\u{0}', '\u{8}'),
        ('\u{b}', '\u{c}'),
        ('\u{e}', '\u{1f}'),
        ('\u{7f}', '\u{9f}'),
        ('\u{ad}', '\u{ad}'),
        ('\u{61c}', '\u{61c}'),
        ('\u{180e}', '\u{180e}'),
        ('\u{200b}', '\u{200f}'),
        ('\u{2028}', '\u{202e}'),
        ('\u{2060}', '\u{206f}'),
        ('\u{feff}', '\u{feff}'),
        ('\u{e0000}', '\u{e007f}'),
    ];
    for (first, last) in ranges {
        for c in first..=last {
            for text in [
                format!("a {c} b"),
                format!("a // {c}"),
                format!("(* {c} *)"),
                format!("/* {c} */"),
                format!("'{c}'"),
            ] {
                assert_eq!(lexer_errors(&text), [("E0101", 1)], "{text:?}");
            }
        }
    }
    for text in ["// a\tb", "'\u{a0}'", "(* \u{2010} é € 漢 😀 *)"] {
        assert_eq!(lexer_errors(text), [], "{text:?}");
    }
}

// R-1.1.6
#[test]
fn other_characters_only_belong_in_comments() {
    for c in [
        'é', '?', '\u{a0}', '!', '\\', '~', '@', '`', '|', '漢', '€', '’', '–',
    ] {
        assert_eq!(lexer_errors(&format!("a {c} b")), [("E0101", 1)], "{c}");
        assert_eq!(lexer_errors(&format!("(* {c} *) // {c}")), [], "{c}");
    }
}

/// A name with a foreign letter stays one word, and gives one error however often it is used.
#[test]
fn a_name_with_a_foreign_letter_gives_one_error() {
    let text = "Zähler := Zähler + 1;\nZÄHLER := größe;";
    assert_eq!(
        lexer_errors(text),
        [("E0101", 1), ("E0101", 2), ("E0101", 2)]
    );
    assert_eq!(words("Zähler := 1;")[0], "Zähler");
    let message = &lexer_problems(text)[0].message;
    assert!(message.contains("'ä'"), "{message}");
}

// 1.2 Comments

// R-1.2.1
#[test]
fn a_line_comment_ends_at_the_end_of_the_line() {
    for text in [
        "a // b\nc",
        "a // b\rc",
        "a // b\r\nc",
        "a//* b\nc",
        "a //(* b\nc",
    ] {
        assert_eq!(words(text), ["a", "c"], "{text:?}");
    }
    assert_eq!(words("a //"), ["a"]);
}

// R-1.2.2
#[test]
fn block_comments_may_have_several_lines() {
    assert_eq!(
        words("a (* 1\n2\r\n3 *) b /* 1\n// 2\n*/ c"),
        ["a", "b", "c"]
    );
    assert_eq!(words("(**) a /**/ (***) b"), ["a", "b"]);
}

// R-1.2.3
#[test]
fn comments_nest_only_in_their_own_kind() {
    for text in [
        "(* a (* b *) c *)",
        "(* /* *)",
        "/* (* // */",
        "/* /* */ */",
        "(* (* (* *) *) // *)",
        "// (* /*",
    ] {
        assert_eq!(tokens(text), [], "{text}");
        assert_eq!(lexer_errors(text), [], "{text}");
    }
    assert_eq!(words("(* (* *) *) a"), ["a"]);
}

// R-1.2.4
#[test]
fn an_open_comment_is_an_error_where_it_starts() {
    for text in [
        "a\n(* b\nc",
        "a\n/* b\nc",
        "a\n(* (* b *)\n",
        "a\n(*",
        "\n(*)",
    ] {
        assert_eq!(lexer_errors(text), [("E0202", 2)], "{text:?}");
    }
}

// R-1.2.5
#[test]
fn a_comment_separates_words() {
    assert_eq!(words("a(* x *)b"), ["a", "b"]);
    assert_eq!(words("a/* x */b"), ["a", "b"]);
    assert_eq!(words(":(**)="), [":", "="]);
}

// R-1.2.6
#[test]
fn comment_marks_in_a_string_are_text() {
    let text = "'(* a // b'";
    assert_eq!(tokens(text), [(TokenKind::Text, text)]);
    assert_eq!(literal::string("(* a // b").unwrap().len(), 9);
    assert_eq!(words("'/*' a"), ["'/*'", "a"]);
}

#[test]
fn the_end_of_a_comment_alone_is_an_error() {
    assert_eq!(lexer_errors("a *) b"), [("E0201", 1)]);
    assert_eq!(lexer_errors("a */ b"), [("E0201", 1)]);
}

// 1.3 Names

// R-1.3.1
#[test]
fn letters_digits_and_underscores_make_a_name() {
    for name in ["a", "Z9", "_a", "a__b", "a_", "_1", "x1y2", "Motor_1_On"] {
        assert_eq!(tokens(name), [(TokenKind::Word, name)]);
        assert_eq!(lexer_errors(name), [], "{name}");
    }
    assert_eq!(lexer_errors("_"), [("E0201", 1)]);
    assert_eq!(lexer_errors("___"), [("E0201", 1)]);
    // A digit can't be first.
    assert_eq!(lexer_errors("1a"), [("E0102", 1)]);
}

// R-1.3.4
#[test]
fn names_in_the_style_of_scl_are_refused() {
    for text in ["#name", "\"name\""] {
        let problems = lexer_problems(text);
        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].code, "E0108");
        assert!(problems[0].message.starts_with("write name without"));
        assert_eq!(tokens(text), [(TokenKind::Word, text)]);
    }
    // Each name once.
    assert_eq!(lexer_errors("#a := #b + #A + \"a\";").len(), 3);
    assert_eq!(lexer_errors("\"my name\""), [("E0108", 1)]);
}

#[test]
fn names_ignore_case() {
    assert_eq!(NoCase("Speed_1"), NoCase("sPEED_1"));
    assert_ne!(NoCase("Speed_1"), NoCase("Speed_2"));
    assert_eq!(Keyword::find("if"), Keyword::find("IF"));
    assert_eq!(literal::address("%ix0.3"), literal::address("%IX0.3"));
    assert_eq!(literal::number("int#16#fF"), literal::number("INT#16#Ff"));
    assert_eq!(literal::time("t#1H2M"), literal::time("T#1h2m"));
}

// 1.4 Numbers

// R-1.4.1
#[test]
fn integers() {
    for (text, value) in [("0", 0), ("42", 42), ("007", 7), ("4294967296", 1 << 32)] {
        assert_eq!(integer(text), Some(value));
        assert_eq!(tokens(text), [(TokenKind::Number, text)]);
    }
}

// R-1.4.2
#[test]
fn numbers_with_a_base() {
    for (text, value) in [
        ("2#1010", 10),
        ("8#17", 15),
        ("16#fF", 255),
        ("16#0", 0),
        ("2#0001", 1),
    ] {
        assert_eq!(integer(text), Some(value), "{text}");
    }
    refused(
        "E0102",
        &[
            "10#5", "3#1", "0#1", "02#1", "2#2", "8#8", "16#G", "2#", "16#",
        ],
    );
}

// R-1.4.3
#[test]
fn underscores_in_numbers() {
    for (text, value) in [
        ("1_000_000", 1_000_000),
        ("16#FF_FF", 0xFFFF),
        ("2#1111_0000", 0xF0),
        ("1_2", 12),
    ] {
        assert_eq!(integer(text), Some(value), "{text}");
    }
    assert_eq!(real("1_0.2_5"), Some(10.25));
    refused(
        "E0102",
        &[
            "1_", "1__0", "16#_F", "16#F_", "16#F__F", "1_.5", "1._5", "1.5_", "1.5E1_", "1_#0",
        ],
    );
}

// R-1.4.4
#[test]
fn reals() {
    for (text, value) in [
        ("1.5", 1.5),
        ("0.5", 0.5),
        ("1.5E3", 1500.0),
        ("1.5e-3", 0.0015),
        ("1.0E+3", 1000.0),
        ("00.10", 0.1),
    ] {
        assert_eq!(real(text), Some(value), "{text}");
        assert_eq!(tokens(text), [(TokenKind::Number, text)]);
    }
    refused("E0102", &["1.", "1E3", "1e-3", "1.5E", "1.5E3.2", "1.5.2"]);
    // `.5` is a point and a number.
    statements_refused("E0201", &["x := .5;"]);
    let message = &lexer_problems("1E3")[0].message;
    assert!(message.contains("1.0E3"), "{message}");
}

// R-1.4.5
#[test]
fn a_range_is_not_a_real() {
    use TokenKind::{Number, Symbol};
    let range = Symbol(Sym::Range);
    assert_eq!(
        tokens("1..5"),
        [(Number, "1"), (range, ".."), (Number, "5")]
    );
    assert_eq!(words("-1..16#F"), ["-", "1", "..", "16#F"]);
    assert_eq!(words("1.5..2.5"), ["1.5", "..", "2.5"]);
}

#[test]
fn a_number_after_a_point_is_a_bit() {
    assert_eq!(words("w.3"), ["w", ".", "3"]);
    assert_eq!(words("a.w.1.5"), ["a", ".", "w", ".", "1", ".", "5"]);
    assert_eq!(words("w.3..5"), ["w", ".", "3", "..", "5"]);
    assert_eq!(words("w.%X3"), ["w", ".", "%X3"]);
}

// R-1.4.6
#[test]
fn the_largest_numbers() {
    assert_eq!(integer("18446744073709551615"), Some(u64::MAX));
    assert_eq!(integer("16#FFFF_FFFF_FFFF_FFFF"), Some(u64::MAX));
    refused(
        "E0102",
        &["18446744073709551616", "16#1_0000_0000_0000_0000"],
    );
    assert_eq!(real("1.7976931348623157E308"), Some(f64::MAX));
    refused("E0102", &["1.8E308", "1.0E99999999999"]);
    assert_eq!(real("1.0E-400"), Some(0.0));
}

// R-1.4.7
#[test]
fn numbers_with_a_type() {
    use Elementary::*;
    let typed = |text: &str| match literal::number(text) {
        Ok(Literal::Typed(ty, value)) => (ty, value),
        other => panic!("{text}: {other:?}"),
    };
    for (text, ty, value) in [
        ("INT#5", Int, 5),
        ("INT#-5", Int, -5),
        ("UINT#16#FFFF", Uint, 0xFFFF),
        ("WORD#2#11", Word, 3),
        ("SINT#-128", Sint, -128),
        ("LINT#-9223372036854775808", Lint, i64::MIN.into()),
        ("ULINT#18446744073709551615", Ulint, u64::MAX.into()),
        ("LWORD#16#FFFF_FFFF_FFFF_FFFF", Lword, u64::MAX.into()),
        ("byte#255", Byte, 255),
    ] {
        assert_eq!(typed(text), (ty, Value::Int(value)), "{text}");
        assert_eq!(tokens(text), [(TokenKind::Number, text)]);
    }
    assert_eq!(typed("REAL#1.5"), (Real, Value::Real(1.5)));
    assert_eq!(typed("REAL#5"), (Real, Value::Real(5.0)));
    assert_eq!(typed("LREAL#-2.0E3"), (Lreal, Value::Lreal(-2000.0)));
    assert_eq!(typed("REAL#16#10"), (Real, Value::Real(16.0)));
    refused(
        "E0102",
        &[
            "INT#40000",
            "INT#-32769",
            "UINT#-1",
            "BYTE#256",
            "REAL#1.0E39",
            "INT#1.5",
            "INT#",
            "INT#TRUE",
            "INT#--5",
            "SPEED#5",
        ],
    );
    // All types that can stand there.
    for ty in Elementary::ALL.iter().filter(|ty| **ty != Time) {
        assert_eq!(typed(&format!("{}#1", ty.name())).0, *ty);
    }
}

/// Reading it as LREAL first would round twice.
#[test]
fn a_real_with_a_type_is_rounded_once() {
    // A little above the middle between 1.0 and the next REAL; the LREAL is exactly the middle.
    let text = "1.00000005960464477539062500001";
    assert_eq!(text.parse::<f64>().unwrap() as f32, 1.0);
    let Ok(Literal::Typed(_, Value::Real(value))) = literal::number(&format!("REAL#{text}")) else {
        panic!("a REAL");
    };
    assert_eq!(value, 1.0f32.next_up());
}

// R-1.4.8
#[test]
fn booleans() {
    for (text, value) in [
        ("BOOL#1", true),
        ("BOOL#0", false),
        ("BOOL#TRUE", true),
        ("bool#False", false),
    ] {
        let expected = Literal::Typed(Elementary::Bool, Value::Bool(value));
        assert_eq!(literal::number(text), Ok(expected), "{text}");
    }
    refused("E0102", &["BOOL#2", "BOOL#YES"]);
    assert_eq!(Keyword::find("TRUE"), Some(Keyword::True));
    assert_eq!(Keyword::find("FALSE"), Some(Keyword::False));
    assert_eq!((integer("0"), integer("1")), (Some(0), Some(1)));
}

// R-1.4.9
#[test]
fn nothing_stands_straight_behind_a_number() {
    refused(
        "E0102",
        &["12ab", "16#FG", "5MOD", "1.5x", "INT#5x", "2#12"],
    );
    assert_eq!(words("12 ab"), ["12", "ab"]);
    assert_eq!(words("INT#5-3"), ["INT#5", "-", "3"]);
    // With a blank inside it is something else.
    assert!(!lexer_errors("INT# 5").is_empty());
    assert!(!lexer_errors("16# FF").is_empty());
}

// 1.5 Times

const MS: i64 = 1_000_000;
const S: i64 = 1000 * MS;

fn times(cases: &[(&str, i64)]) {
    for (text, ns) in cases {
        assert_eq!(literal::time(text), Ok(*ns), "{text}");
        assert_eq!(tokens(text), [(TokenKind::Time, *text)]);
    }
}

// R-1.5.1
#[test]
fn parts_of_a_time() {
    times(&[
        ("T#1h2m3.5s", 3_723_500 * MS),
        ("TIME#5s", 5 * S),
        ("t#1D", 86_400 * S),
        ("T#1d1h1m1s1ms1us1ns", 90_061 * S + 1_001_001),
        ("T#0s", 0),
    ]);
    refused("E0106", &["T#5", "T#", "T#s", "T#5x", "T#1s5", "T#5sec"]);
}

// R-1.5.2
#[test]
fn units_go_from_large_to_small() {
    times(&[("T#1h1ms", 3_600 * S + MS)]);
    refused("E0106", &["T#1m1h", "T#1s1s", "T#1ms1s", "T#1ns1us"]);
}

// R-1.5.3
#[test]
fn only_the_last_part_has_a_point() {
    times(&[
        ("T#1.5s", 1500 * MS),
        ("T#1m0.5s", 60_500 * MS),
        ("T#0.5h", 1800 * S),
    ]);
    refused("E0106", &["T#1.5h2m", "T#1.5.5s"]);
}

// R-1.5.4
#[test]
fn only_the_first_part_may_be_large() {
    times(&[
        ("T#90m", 5400 * S),
        ("T#36h5m", 129_900 * S),
        ("T#5000ms", 5 * S),
        ("T#1d23h59m59s999ms999us999ns", 172_800 * S - 1),
    ]);
    refused(
        "E0106",
        &[
            "T#1h90m",
            "T#1d24h",
            "T#1h60m",
            "T#1m60s",
            "T#1s1000ms",
            "T#1ms1000us",
            "T#1us1000ns",
        ],
    );
}

// R-1.5.5
#[test]
fn underscores_in_times() {
    times(&[
        ("T#1h_30m", 5400 * S),
        ("T#10_000ms", 10 * S),
        ("T#1_0h_3_0m", 37_800 * S),
    ]);
    refused(
        "E0106",
        &["T#_1h", "T#1h__30m", "T#1h_", "T#1__0ms", "T#1_h"],
    );
}

// R-1.5.6
#[test]
fn negative_times() {
    times(&[("T#-1m30s", -90 * S), ("T#-5ms", -5 * MS)]);
    refused("E0106", &["T#--5s", "T#-"]);
    assert_eq!(words("T#1m-30"), ["T#1m", "-", "30"]);
}

// R-1.5.7
#[test]
fn times_are_whole_nanoseconds_and_fit() {
    times(&[
        ("T#0.001us", 1),
        ("T#1.000000001s", S + 1),
        ("T#1.50000000000000000000000000s", 1500 * MS),
        ("T#9223372036854775807ns", i64::MAX),
        ("T#-9223372036854775808ns", i64::MIN),
        ("T#106751d", 106_751 * 86_400 * S),
        // 1 day / 65536 is not a whole number of 0.1 ns steps, but it is whole in ns.
        ("T#0.0000152587890625d", 1_318_359_375),
    ]);
    refused(
        "E0106",
        &[
            "T#0.5ns",
            "T#0.0001us",
            "T#1.0000000001s",
            "T#0.00000000000000000000000001d",
            "T#9223372036854775808ns",
            "T#106752d",
            "T#99999999999999999999999d",
        ],
    );
}

// 1.6 Strings

fn text(inside: &str) -> Vec<u8> {
    let whole = format!("'{inside}'");
    assert_eq!(tokens(&whole), [(TokenKind::Text, whole.as_str())]);
    literal::string(inside).unwrap()
}

// R-1.6.1
#[test]
fn a_string_ends_on_its_line() {
    assert_eq!(text("abc"), b"abc");
    assert_eq!(text(""), b"");
    for open in ["'abc", "'abc\n'", "'abc\r'x", "'", "'abc$'", "'abc$"] {
        assert_eq!(lexer_errors(open)[0], ("E0105", 1), "{open:?}");
    }
    assert_eq!(words("'a','b'"), ["'a'", ",", "'b'"]);
}

// R-1.6.2
#[test]
fn one_character_is_one_byte() {
    assert_eq!(text("é"), [0xE9]);
    for c in (' '..='~').filter(|c| !matches!(c, '$' | '\'')) {
        assert_eq!(text(&c.to_string()), [c as u8]);
    }
    for c in ('\u{a0}'..='\u{ff}').filter(|c| *c != '\u{ad}') {
        assert_eq!(text(&c.to_string()), [c as u8]);
    }
    refused("E0105", &["'€'", "'a漢'", "'\u{100}'", "'\t'"]);
}

// R-1.6.3
#[test]
fn escapes() {
    for (inside, bytes) in [
        ("$$", &b"$"[..]),
        ("$'", b"'"),
        ("$L$l$N$n", &[10, 10, 10, 10]),
        ("$P$p", &[12, 12]),
        ("$R$r", &[13, 13]),
        ("$T$t", &[9, 9]),
        ("$41", b"A"),
        ("$00$fF$e9", &[0, 255, 0xE9]),
        ("a$$41", b"a$41"),
    ] {
        assert_eq!(text(inside), bytes, "{inside}");
    }
    refused("E0105", &["'$x'", "'$4'", "'$4G'", "'$ '", "'$é'", "'$\"'"]);
    // Two quotes are one error, with the right way to write it.
    refused("E0105", &["'it''s'"]);
    let message = &lexer_problems("'it''s'")[0].message;
    assert!(message.contains("$'"), "{message}");
}

// R-1.6.4
#[test]
fn the_longest_string() {
    assert_eq!(text(&"x".repeat(254)).len(), 254);
    assert_eq!(text(&"$41".repeat(254)).len(), 254);
    assert_eq!(text(&"é".repeat(254)).len(), 254);
    refused("E0105", &[&format!("'{}'", "x".repeat(255))]);
}

// What only the lexer sees

#[test]
fn signs_of_other_languages_are_explained_and_read_on() {
    for (text, code, hint, words_then) in [
        ("a == b", "E0201", "=", 3),
        ("a != b", "E0201", "<>", 3),
        ("a && b", "E0201", "AND", 3),
        ("a || b", "E0101", "OR", 2),
        ("{attribute 'x'} a", "E0204", "pragma", 1),
        ("%", "E0103", "MOD", 0),
        ("\"", "E0105", "'text'", 0),
    ] {
        let problems = lexer_problems(text);
        assert_eq!(problems[0].code, code, "{text}");
        assert!(
            problems[0].message.contains(hint),
            "{}",
            problems[0].message
        );
        assert_eq!(tokens(text).len(), words_then, "{text}");
    }
}

// R-15.1.1
#[test]
fn pragmas_and_pointers_are_refused() {
    for text in ["{attribute 'pack_mode' := '1'}", "{a\nb}"] {
        assert_eq!(lexer_errors(text), [("E0204", 1)], "{text}");
    }
    statements_refused("E0204", &["{region}"]);
    // `^` tokenizes as Sym::Deref for Ch. 17/19 syntax, and is refused with E0204 by the checker.
    refused_in(
        "p, x : INT;",
        "E0204",
        &["x := p^;", "x := p^.x;", "p^ := 1;"],
    );
    let found = check(&main_with("p, x : INT;", "x := p^;"));
    assert!(
        found[0].message.contains("VAR_IN_OUT"),
        "{}",
        found[0].message
    );
}

#[test]
fn dates_and_typed_strings_are_not_supported() {
    for text in [
        "LTIME#5s",
        "LT#5s",
        "D#2026-12-27",
        "DATE#2026-12-27",
        "STRING#'a'",
    ] {
        assert_eq!(lexer_errors(text)[0], ("E0204", 1), "{text}");
    }
}
