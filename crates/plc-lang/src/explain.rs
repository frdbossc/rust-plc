//! Explanations for every compiler error and warning code (chapter 13 of `docs/language.md`).

use crate::diag::codes;

/// What kind of diagnostic a code represents.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CodeKind {
    Error,
    Warning,
    Retired,
}

impl CodeKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Retired => "retired",
        }
    }
}

/// Full explanation of one compiler diagnostic code.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Explanation {
    pub code: &'static str,
    pub kind: CodeKind,
    pub summary: &'static str,
    pub detail: &'static str,
}

macro_rules! entry {
    ($code:expr, $kind:ident, $summary:expr, $detail:expr) => {
        Explanation {
            code: $code,
            kind: CodeKind::$kind,
            summary: $summary,
            detail: $detail,
        }
    };
}

const EXPLANATIONS: &[Explanation] = &[
    entry!(
        codes::BAD_CHARACTER,
        Error,
        "a character that isn't allowed",
        "The source contains a character that is not part of Structured Text, or a hidden control\n\
         or directional character (such as a zero-width space, a BOM after the start of the file,\n\
         or a non-breaking space U+00A0).\n\n\
         Outside comments and string literals, only ASCII characters that belong to the language\n\
         are allowed. Control characters other than tab, CR and LF, and invisible formatting\n\
         characters, are refused everywhere (including comments and strings).\n\n\
         Fix: remove or replace the unexpected character with ordinary ASCII text.\n\
         See docs/language.md: R-1.1.2, R-1.1.5, R-1.1.6."
    ),
    entry!(
        codes::BAD_NUMBER,
        Error,
        "a number that is malformed, too large, or doesn't fit its type name",
        "A numeric literal is malformed, exceeds the largest representable value, or does not fit\n\
         its explicit type prefix (such as INT#40000 or REAL#1.0E39).\n\n\
         Rules:\n\
         - Bases must be 2#, 8# or 16#.\n\
         - Single underscores may appear only between digits (1_000, not 1__000 or 1_).\n\
         - Reals need digits on both sides of the decimal point (1.0 and 0.5, not 1. or .5).\n\
         - Integer literals may not exceed 18446744073709551615.\n\
         - No letters or digits may follow a literal directly (12ab, 16#FG).\n\n\
         Fix: correct the literal syntax or choose a wider type prefix (for example DINT#40000).\n\
         See docs/language.md: R-1.4.2 to R-1.4.9."
    ),
    entry!(
        codes::BAD_ADDRESS,
        Error,
        "an address that is malformed",
        "A direct I/O address does not match the syntax %I or %Q followed by a size and byte\n\
         offset.\n\n\
         Valid forms:\n\
         - Bits: %IX0.3 or %I0.3 (bit 0 to 7, no leading zeros).\n\
         - Bytes, words, double words: %IB0, %IW64, %ID80 (and %Q equivalents).\n\n\
         A bit suffix on a word or byte address (such as %IW64.3) or leading zeros are refused.\n\n\
         Fix: write the address in standard form, or bind a variable with AT to a valid address.\n\
         See docs/language.md: R-10.1.1."
    ),
    entry!(
        codes::NO_SUCH_ADDRESS,
        Error,
        "an address that doesn't exist",
        "The direct I/O address refers to a byte outside the process image.\n\n\
         Available byte ranges:\n\
         - Inputs  (%I): bytes 0..=7 (digital) and 64..=95 (analog and encoders).\n\
         - Outputs (%Q): bytes 0..=7 (digital) and 64..=79 (analog).\n\n\
         Multi-byte addresses (%IW, %ID, %QW, %QD) must have all their bytes inside these ranges.\n\
         Note that addresses count bytes: analog inputs start at %IW64, %IW66, ..., and encoders\n\
         start at %ID80, %ID84, ....\n\n\
         Fix: use an address inside the valid input or output ranges.\n\
         See docs/language.md: R-10.4.1."
    ),
    entry!(
        codes::BAD_STRING,
        Error,
        "a string that isn't closed, is too long, or has a wrong character or escape",
        "A single-quoted string literal is invalid.\n\n\
         Common causes:\n\
         - Missing closing single quote ' before the end of the line.\n\
         - A character outside Latin-1 printable bytes (U+0020..=U+007E and U+00A0..=U+00FF,\n\
           excluding U+00AD), such as the euro sign.\n\
         - An unknown $ escape sequence (valid escapes are $$, $', $L, $N, $P, $R, $T, $xx).\n\
         - More than 254 characters after expanding escapes.\n\n\
         Fix: close the string on the same line, use valid $ escapes, and keep it within 254 bytes.\n\
         See docs/language.md: R-1.6.1 to R-1.6.4."
    ),
    entry!(
        codes::BAD_TIME,
        Error,
        "a time that is malformed or doesn't fit",
        "A TIME literal (T#... or TIME#...) is malformed or overflows TIME.\n\n\
         Rules:\n\
         - Units must appear in descending order (d, h, m, s, ms, us, ns), each at most once.\n\
         - Only the last unit may have a decimal fraction (T#1.5s is valid; T#1.5h2m is not).\n\
         - Only the first unit may exceed its normal bound (T#90m is valid; T#1h90m is not).\n\
         - The total must be an exact whole number of nanoseconds that fits in TIME (T#0.5ns is\n\
           refused).\n\n\
         Fix: rewrite the literal with ordered units and valid values.\n\
         See docs/language.md: R-1.5.1 to R-1.5.7."
    ),
    entry!(
        codes::NOT_UTF8,
        Error,
        "the file isn't UTF-8",
        "A source file contains byte sequences that are not valid UTF-8.\n\n\
         Fix: convert and save the .st file as UTF-8.\n\
         See docs/language.md: R-1.1.1."
    ),
    entry!(
        codes::SCL_NAME,
        Error,
        "the SCL form `#name` or `\"name\"`",
        "The Siemens SCL forms #name (local variable) and \"name\" (quoted identifier) are not\n\
         part of standard IEC 61131-3 Structured Text.\n\n\
         Fix: write the plain identifier name without # or double quotes.\n\
         See docs/language.md: R-1.3.4."
    ),
    entry!(
        codes::SYNTAX,
        Error,
        "something is missing or in the wrong place",
        "The parser found an unexpected token or a missing delimiter.\n\n\
         Common causes:\n\
         - A missing semicolon ';' at the end of a statement or declaration.\n\
         - A variable section (VAR ... END_VAR) placed after the first statement of a POU.\n\
         - Statements written outside any PROGRAM, FUNCTION_BLOCK or FUNCTION.\n\
         - Unsupported shorthand such as a := b := 5;, a += 1;, STRING(n), or F(x).Member.\n\
         - A lone underscore '_' used as a name.\n\n\
         Fix: check the token reported at the file, line and column and compare with standard ST.\n\
         See docs/language.md: R-1.3.1, R-2.1.3, R-3.1.3, R-7.1.1."
    ),
    entry!(
        codes::NOT_CLOSED,
        Error,
        "a part, statement or comment that isn't closed",
        "A block, statement, parenthesis or (* ... *) comment was opened and never closed before\n\
         the end of the file or enclosing construct.\n\n\
         Fix: add the matching END_PROGRAM, END_FUNCTION_BLOCK, END_FUNCTION, END_VAR, END_IF,\n\
         END_CASE, END_FOR, END_WHILE, END_REPEAT, ')', or '*)'.\n\
         See docs/language.md: R-1.2.4."
    ),
    entry!(
        codes::NESTED_TOO_DEEP,
        Error,
        "nested too deep",
        "A construct exceeds the compiler's nesting limit:\n\
         - At most 64 nested statements, parentheses, unary operators, calls and array indexes.\n\
         - At most 32 nested structures, arrays, type aliases, constant dependencies, or\n\
           function blocks inside function blocks.\n\n\
         Fix: simplify the expression, split deeply nested blocks into helper functions, or\n\
         flatten nested types.\n\
         See docs/language.md: R-12.1.1, R-12.1.2."
    ),
    entry!(
        codes::NOT_SUPPORTED,
        Error,
        "a part of the standard, SCL or TwinCAT that isn't supported",
        "The code uses a keyword, type, address or vendor extension outside the 1.0 language\n\
         subset, such as:\n\
         - Object-oriented features (CLASS, METHOD, INTERFACE, EXTENDS, IMPLEMENTS).\n\
         - Unsupported types (LTIME, CHAR, WCHAR, WSTRING, DATE, TOD, DT) or subranges INT(0..10).\n\
         - Variable-length arrays ARRAY[*], inline STRUCT or enum declarations in VAR sections.\n\
         - Memory addresses %M, long size L, incomplete addresses with *, or byte/word slices w.%B0.\n\
         - Pragmas {...} or pointers (^).\n\n\
         Fix: rewrite using the supported 1.0 Structured Text features.\n\
         See docs/language.md: R-1.3.7, R-2.5.3, R-4.1.3, R-10.1.3, R-15.1.1."
    ),
    entry!(
        codes::POWER_NEEDS_BRACKETS,
        Error,
        "`**` needs brackets here",
        "Exponentiation `**` was combined with a leading unary operator (`-a ** b`, `+a ** b`,\n\
         `NOT a ** b`) or chained (`a ** b ** c`) without parentheses.\n\n\
         Because different languages disagree on whether `-2.0 ** 2.0` means `-(2.0 ** 2.0)` or\n\
         `(-2.0) ** 2.0`, parentheses are required so the intent is unambiguous.\n\n\
         Fix: write `-(a ** b)`, `(-a) ** b`, `(a ** b) ** c`, or `a ** (b ** c)`.\n\
         See docs/language.md: R-6.1.3."
    ),
    entry!(
        codes::NOT_IN_A_LOOP,
        Error,
        "`EXIT` or `CONTINUE` outside a loop",
        "`EXIT` and `CONTINUE` may only appear inside a FOR, WHILE or REPEAT loop.\n\n\
         Fix: move the statement inside a loop, or use `RETURN` to leave a POU early.\n\
         See docs/language.md: R-7.7.3."
    ),
    entry!(
        codes::UNDECLARED,
        Error,
        "a name that isn't declared",
        "An identifier was referenced that is not declared in the current POU or in VAR_GLOBAL.\n\n\
         Note that enumeration values must always be qualified with their type name, such as\n\
         `Mode#Auto` or `Mode.Auto`; writing `Auto` alone gives E0301.\n\n\
         Fix: declare the variable, constant or type, check the spelling, or qualify enum values.\n\
         See docs/language.md: R-4.3.3."
    ),
    entry!(
        codes::DUPLICATE_NAME,
        Error,
        "a name that is declared twice",
        "The same identifier (compared without regard to case) is declared more than once in the\n\
         same scope:\n\
         - Two POUs, types or global variables share a name across the project.\n\
         - Two declarations inside the same POU share a name (including the POU's own name).\n\
         - An enumeration reuses a value name or numeric value.\n\n\
         Fix: rename one of the declarations or remove the duplicate.\n\
         See docs/language.md: R-2.2.1, R-3.1.5, R-4.3.2."
    ),
    entry!(
        codes::RESERVED_NAME,
        Error,
        "a name that is a word of the language",
        "A keyword of Structured Text, or the name of a standard function, block, type or\n\
         conversion (such as `TON`, `ABS`, `INT_TO_REAL`, or an enum conversion `Mode_TO_INT`),\n\
         was used where it is reserved.\n\n\
         Keywords can never be names. Standard functions, blocks and types cannot be the name of a\n\
         POU or user type (and `AlarmClass` cannot be a global variable).\n\n\
         Fix: choose a different identifier name.\n\
         See docs/language.md: R-1.3.5, R-1.3.6, R-1.3.7."
    ),
    entry!(
        "E0304",
        Retired,
        "retired (too many variables)",
        "This error code was retired in phase 3 when the fixed variable-count limit was replaced\n\
         by the configurable memory limit (see E0603 and E0601).\n\n\
         Retired codes are never reused for another meaning.\n\
         See docs/language.md: chapter 13."
    ),
    entry!(
        codes::BAD_TYPE,
        Error,
        "an unknown type, or a type that isn't allowed here",
        "The type name is not declared, or a valid type was used in a place that does not permit\n\
         it.\n\n\
         Restrictions on function blocks (including timers, counters and ALARM):\n\
         - Blocks cannot be in VAR_INPUT, VAR_OUTPUT, VAR_TEMP, CONSTANT sections, STRUCT members,\n\
           FUNCTION return types, or FUNCTION VAR sections.\n\
         - ALARM cannot be in an ARRAY or passed as VAR_IN_OUT (wrap it in a FUNCTION_BLOCK\n\
           instead).\n\n\
         Fix: declare the missing type, or move block instances to VAR of a PROGRAM or\n\
         FUNCTION_BLOCK (or VAR_GLOBAL).\n\
         See docs/language.md: R-2.4.4, R-3.2.5, R-3.4.2, R-4.4.1, R-4.6.3, R-9.10.5."
    ),
    entry!(
        codes::NAME_TOO_LONG,
        Error,
        "a name that is too long",
        "An identifier exceeds the maximum length of 128 characters.\n\n\
         Fix: shorten the name to 128 characters or fewer.\n\
         See docs/language.md: R-1.3.3."
    ),
    entry!(
        codes::NOT_ONE_PROGRAM,
        Error,
        "no PROGRAM, or more than one",
        "A project must contain exactly one `PROGRAM ... END_PROGRAM` across all `.st` files\n\
         under `src/`.\n\n\
         Fix: add a single PROGRAM if none exists, or convert extra PROGRAM blocks into\n\
         FUNCTION_BLOCK or FUNCTION units.\n\
         See docs/language.md: R-2.3.1."
    ),
    entry!(
        codes::NEEDS_ITSELF,
        Error,
        "a type or constant that needs itself",
        "A type definition contains itself (directly or through other types), or a constant\n\
         definition depends on itself (including through a type's length or enum value).\n\n\
         Fix: break the cycle so every type and constant resolves without referring back to itself.\n\
         See docs/language.md: R-2.5.2, R-3.2.4."
    ),
    entry!(
        codes::BAD_SECTION,
        Error,
        "a section, CONSTANT, RETAIN or start value that isn't allowed here",
        "A variable section or qualifier is not permitted in this POU or on this declaration.\n\n\
         Rules:\n\
         - Only VAR_GLOBAL may appear at top level outside a POU.\n\
         - CONSTANT may follow only VAR, VAR_GLOBAL and VAR_EXTERNAL.\n\
         - RETAIN may follow only VAR_GLOBAL and VAR of a PROGRAM or FUNCTION_BLOCK.\n\
         - CONSTANT and RETAIN cannot be combined, and neither may be repeated.\n\
         - VAR_IN_OUT, VAR_EXTERNAL and AT variables cannot have start values.\n\n\
         Fix: use an allowed section and qualifier combination, or remove the start value.\n\
         See docs/language.md: R-3.1.1, R-3.1.2, R-3.3.9."
    ),
    entry!(
        codes::EXTERNAL_MISMATCH,
        Error,
        "`VAR_EXTERNAL` doesn't match a global variable",
        "A `VAR_EXTERNAL` declaration does not match any `VAR_GLOBAL` variable, or differs in its\n\
         type or `CONSTANT` qualifier.\n\n\
         Note that global variables are already visible in every POU without `VAR_EXTERNAL`;\n\
         `VAR_EXTERNAL` is optional and checked when present.\n\n\
         Fix: match the exact type and CONSTANT qualifier of the VAR_GLOBAL, or remove the\n\
         redundant VAR_EXTERNAL.\n\
         See docs/language.md: R-3.1.6."
    ),
    entry!(
        codes::BAD_AT,
        Error,
        "`AT` isn't allowed here, or the type doesn't fit the address",
        "A direct-address binding (`Name AT %IX0.0 : BOOL;`) was placed in a disallowed section,\n\
         combined with disallowed qualifiers, or given an incompatible type.\n\n\
         Rules:\n\
         - `AT` is allowed only in `VAR` of a `PROGRAM` or in `VAR_GLOBAL`.\n\
         - It cannot be combined with `CONSTANT` or `RETAIN`, and only one variable name may be\n\
           declared per `AT` entry.\n\
         - The variable type must match the address size (BOOL for %IX/%QX, BYTE/SINT/USINT for\n\
           %IB/%QB, WORD/INT/UINT for %IW/%QW, DWORD/DINT/UDINT/REAL for %ID/%QD).\n\n\
         Fix: move the declaration to PROGRAM VAR or VAR_GLOBAL and use a matching type.\n\
         See docs/language.md: R-3.7.2, R-3.7.3, R-10.2.1."
    ),
    entry!(
        codes::RECURSION,
        Error,
        "a POU that calls itself",
        "A FUNCTION or FUNCTION_BLOCK calls itself, directly or indirectly through another POU.\n\
         Recursion is forbidden so scan-cycle stack depth and execution time remain bounded.\n\n\
         Fix: rewrite the logic with a bounded FOR, WHILE or REPEAT loop.\n\
         See docs/language.md: R-2.4.7."
    ),
    entry!(
        codes::BAD_PROPERTY,
        Error,
        "a property or start value of an `ALARM` that is missing, or in the wrong place",
        "An `ALARM` declaration has a missing, malformed or misplaced property.\n\n\
         Rules:\n\
         - Every `ALARM` variable must declare `Text := '...'` (1 to 254 characters, not only\n\
           blanks, and with no control characters such as `$N` or `$T`).\n\
         - Optional properties (`Class`, `NeedsAck`, `Delay`) belong in the declaration start\n\
           value, not in a call or assignment.\n\
         - An `ALARM` cannot be given a start value inside a `TYPE` definition.\n\n\
         Fix: supply a valid `Text` property on the `ALARM` variable declaration.\n\
         See docs/language.md: R-9.10.3, R-9.10.4."
    ),
    entry!(
        codes::SHARED_TASK_RESOURCE,
        Error,
        "an output or an instance that two tasks use",
        "Two tasks write the same output bit (`%Q`), or two tasks call or pass the same\n\
         function-block/standard-block instance by name.\n\n\
         If two tasks shared an output bit, their delayed commits would overwrite each other.\n\
         If two tasks called the same instance, a faster task could interrupt a slower task\n\
         mid-call and see half-updated instance state.\n\n\
         Fix: assign each output bit and each block instance to a single task.\n\
         See docs/language.md: R-16.3.4, R-16.4.4."
    ),
    entry!(
        codes::BAD_MODIFIER,
        Error,
        "`OVERRIDE`, `FINAL` or `ABSTRACT` is missing, or doesn't fit",
        "A modifier on a FUNCTION_BLOCK, METHOD, PROPERTY, GET or SET is missing, repeated,\n\
         or incompatible with the declaration or its base block:\n\
         - Duplicate modifiers or more than one visibility modifier (`PUBLIC`, `PROTECTED`,\n\
           `PRIVATE`, `INTERNAL`).\n\
         - `OVERRIDE` missing when replacing a base method or property, or present when no\n\
           non-`PRIVATE` base member exists.\n\
         - Replacing a `FINAL` member, extending a `FINAL` block, or combining `FINAL` with\n\
           `ABSTRACT` or `ABSTRACT` with `PRIVATE`.\n\
         - An `ABSTRACT` method/property with statements, or inside a non-`ABSTRACT` block.\n\
         - A `GET`/`SET` accessor that widens visibility beyond its `PROPERTY`, or an `OVERRIDE`\n\
           that changes visibility.\n\n\
         Fix: add or adjust the modifiers to match the base declaration and chapter 17 rules.\n\
         See docs/language.md: R-17.1.10, R-17.2.4, R-17.3.5, R-17.3.6, R-17.3.7."
    ),
    entry!(
        codes::OVERRIDE_MISMATCH,
        Error,
        "a method or property that a block must have is missing, or has other parameters",
        "A derived FUNCTION_BLOCK either:\n\
         - Overrides a method or property with a different result type, property type, or\n\
           different `VAR_INPUT`, `VAR_OUTPUT`, or `VAR_IN_OUT` parameter names, types, order,\n\
           or start values.\n\
         - Is concrete (not `ABSTRACT`), yet does not implement every `ABSTRACT` method and\n\
           property accessor inherited from its base blocks.\n\n\
         Fix: match the base signature exactly, or implement all inherited abstract members\n\
         (or mark the derived block `ABSTRACT`).\n\
         See docs/language.md: R-17.3.5, R-17.3.6."
    ),
    entry!(
        codes::BAD_REFERENCE,
        Error,
        "a variable that can't have a reference",
        "An interface assignment, start value, or reference (`REF(...)`) targets a variable\n\
         that cannot be referenced:\n\
         - An instance or variable belonging to another PROGRAM (except in `VAR_GLOBAL` start\n\
           values).\n\
         - A `VAR_TEMP`, a local variable of a FUNCTION or METHOD, a non-block `VAR_IN_OUT`,\n\
           a constant, an own `VAR_INPUT`, an output of another instance, a variable with `AT`,\n\
           a direct I/O address, a bit, or a property.\n\
         - A start value in a FUNCTION_BLOCK, FUNCTION or METHOD pointing to a PROGRAM variable\n\
           instead of a `VAR_GLOBAL`.\n\n\
         Fix: point to a persistent variable in `VAR_GLOBAL` or the current PROGRAM/block.\n\
         See docs/language.md: R-18.2.2, R-18.2.3, R-19.1.5, R-19.2.4."
    ),
    entry!(
        codes::TYPE_MISMATCH,
        Error,
        "a value of the wrong type",
        "An expression, assignment, condition, parameter or operator received a value whose type\n\
         does not convert automatically to the required type.\n\n\
         The compiler refuses silent narrowing or lossy conversions (such as REAL to INT, DINT to\n\
         REAL, UINT to INT, or between integers, bit strings, BOOL and TIME). Other common causes:\n\
         - Non-BOOL conditions in IF, WHILE or REPEAT.\n\
         - Mixing incompatible enumerations or using arithmetic on bit strings (`%IW64 * 2`).\n\
         - Assigning or comparing function block instances, or using a void FUNCTION / FB call as\n\
           a value.\n\
         - Using `AND`/`OR`/`XOR`/`NOT` or shifts on integers or untyped literals alone.\n\n\
         Fix: add an explicit conversion such as `INT_TO_REAL(x)` or `WORD_TO_INT(%IW64)`, or\n\
         type the literal (for example `BYTE#16#F0 OR 16#0F`).\n\
         See docs/language.md: R-5.1.2, R-6.2.6 to R-6.7.4, R-7.2.1."
    ),
    entry!(
        codes::NOT_WRITABLE,
        Error,
        "something that can't be written",
        "An assignment or output binding (`=>`) targets a location that cannot be modified:\n\
         - A `CONSTANT` variable.\n\
         - A direct input `%I` or a variable bound to `%I` via `AT`.\n\
         - A `VAR_INPUT` inside its own POU.\n\
         - Any member of a block instance from outside except its `VAR_INPUT`.\n\n\
         Fix: write to a local `VAR`, `VAR_OUTPUT`, `VAR_IN_OUT`, or `%Q` output instead.\n\
         See docs/language.md: R-3.2.1, R-7.2.4, R-8.1.6."
    ),
    entry!(
        codes::NOT_CONSTANT,
        Error,
        "a constant is needed here",
        "A compile-time constant expression is required (for a `CONSTANT` start value, variable\n\
         start value, array bound, STRING length, enumeration value, or CASE label), or a\n\
         `CONSTANT` variable has no start value.\n\n\
         Constant expressions may use only literals, other elementary/STRING/enum constants,\n\
         single-bit reads of constants, enum values, operators and parentheses—not runtime\n\
         variables or function calls.\n\n\
         Fix: replace the expression with a literal or a declared `VAR CONSTANT`.\n\
         See docs/language.md: R-3.2.1, R-3.2.2."
    ),
    entry!(
        codes::OUT_OF_RANGE,
        Error,
        "a constant, index or bit number outside its range",
        "A compile-time value does not fit the target type or valid bounds:\n\
         - A constant arithmetic result overflows its type or produces infinity/NaN.\n\
         - An untyped integer next to a typed operand does not fit (for example `i + 40000` where\n\
           `i` is `INT`).\n\
         - A constant array index is outside the declared array bounds.\n\
         - A bit-access index (`w.16` on a `WORD`) is outside the bit width of the type.\n\
         - An enumeration value does not fit in `INT`.\n\n\
         Fix: bring the value into range, or widen the type (for example `DINT#40000`).\n\
         See docs/language.md: R-3.2.3, R-4.3.2, R-4.5.3, R-6.2.3 to R-6.2.8, R-6.8.3."
    ),
    entry!(
        codes::BAD_BOUNDS,
        Error,
        "wrong array bounds, number of dimensions or string length",
        "An ARRAY or STRING declaration has invalid bounds:\n\
         - `STRING[n]` requires `n` between 1 and 254.\n\
         - `ARRAY[lo..hi]` requires `lo` and `hi` within `DINT`, with `lo <= hi`.\n\
         - An array may have at most 6 dimensions.\n\n\
         Fix: adjust the string length to 1..=254 or fix the array lower/upper bounds and\n\
         dimension count.\n\
         See docs/language.md: R-4.2.1, R-4.5.1, R-4.5.2."
    ),
    entry!(
        codes::BAD_START_VALUE,
        Error,
        "a start value that doesn't match its array or structure",
        "An array or structure initializer does not match the declared type:\n\
         - An array start value list has more elements than the array.\n\
         - A structure or instance start value names the same field twice.\n\
         - An initializer form does not fit the variable's type.\n\n\
         Fix: remove extra elements or duplicate field names from the start value.\n\
         See docs/language.md: R-3.3.4, R-3.3.5."
    ),
    entry!(
        codes::LOOP_VARIABLE_CHANGED,
        Error,
        "a FOR variable is changed in its loop",
        "The control variable of a `FOR` loop is read-only inside the loop body. Assigning to it,\n\
         passing it to a `VAR_IN_OUT` or `=>` parameter, or reusing it in a nested `FOR` loop is\n\
         refused.\n\n\
         Fix: use `EXIT` to leave the loop early, or introduce a separate variable.\n\
         See docs/language.md: R-7.5.7."
    ),
    entry!(
        codes::STEP_IS_ZERO,
        Error,
        "a step of 0",
        "A `FOR ... BY 0` loop has a constant step of 0, which would never advance.\n\n\
         Fix: use a non-zero `BY` step, or omit `BY` to default to 1.\n\
         See docs/language.md: R-7.5.6."
    ),
    entry!(
        codes::BAD_CASE_LABEL,
        Error,
        "a CASE label that occurs twice, or an empty range",
        "A `CASE` statement contains a duplicate label value (directly or overlapping with a\n\
         `lo..hi` range) or a range where `lo > hi`.\n\n\
         Fix: remove the duplicate value or fix the range bounds so each value matches at most\n\
         one branch.\n\
         See docs/language.md: R-7.4.4."
    ),
    entry!(
        codes::DIVISION_BY_ZERO,
        Error,
        "division by a constant 0",
        "A division (`/`) or remainder (`MOD`) has a constant divisor that evaluates to 0\n\
         (including after compile-time integer wrap-around).\n\n\
         Fix: correct the divisor so it is non-zero.\n\
         See docs/language.md: R-6.2.3, R-6.4.6, R-6.4.10, R-6.5.2."
    ),
    entry!(
        codes::BAD_INDEX,
        Error,
        "the wrong number of indexes, or an index on something that isn't an array",
        "Indexing (`[...]`) was applied to a non-array (including a `STRING`), or with the wrong\n\
         number of dimensions.\n\n\
         Notes:\n\
         - Multi-dimensional arrays `ARRAY[1..2, 0..9]` are indexed as `a[i, j]`, not `a[i][j]`.\n\
         - Single characters of a `STRING` are read with `MID`, not `s[1]`.\n\n\
         Fix: match the array's dimensions or use `MID` for strings.\n\
         See docs/language.md: R-4.2.3, R-4.5.2."
    ),
    entry!(
        codes::NO_SUCH_MEMBER,
        Error,
        "a member that doesn't exist or can't be used from here",
        "A `.Member` access names a field that does not exist on the structure or block, is not\n\
         accessible from outside a block instance, or applies bit access (`.0`) to a type other\n\
         than a bit string.\n\n\
         Outside a function block instance, only its `VAR_INPUT` and `VAR_OUTPUT` members can be\n\
         accessed; internal `VAR`, `VAR_TEMP`, and `VAR_IN_OUT` members are private.\n\n\
         Fix: check the member name, or expose the value via `VAR_INPUT` / `VAR_OUTPUT`.\n\
         See docs/language.md: R-3.3.5, R-3.3.6, R-4.4.2, R-6.8.3, R-8.2.7, R-8.4.4."
    ),
    entry!(
        codes::BAD_LOOP_VARIABLE,
        Error,
        "a variable that can't be a FOR variable",
        "The control variable of a `FOR` loop must be a plain integer variable declared in `VAR`\n\
         or `VAR_TEMP` of the same POU—not a global, input/output parameter, `AT` variable, array\n\
         element, or structure member.\n\n\
         Fix: declare a local integer variable (for example `i : INT;`) in `VAR` or `VAR_TEMP`.\n\
         See docs/language.md: R-7.5.1."
    ),
    entry!(
        codes::NOT_CALLABLE,
        Error,
        "an unknown function or block, or something that can't be called",
        "A call `Name(...)` refers to a name that is neither a declared function nor a function\n\
         block instance, or attempts to call a `PROGRAM` or an unsupported conversion `X_TO_Y`.\n\n\
         Note: an array of instances must be indexed before calling (`Timers[1](IN := x)`).\n\n\
         Fix: check the function or instance name, or declare the function block instance in `VAR`.\n\
         See docs/language.md: R-2.3.3, R-5.2.1, R-8.1.1."
    ),
    entry!(
        "E0502",
        Retired,
        "retired (block numbers and constant block parameters)",
        "This error code was retired in phase 3 when the old numbered-timer dialect\n\
         (`TON(0, in, 20)`) was replaced by standard IEC 61131-3 function block instances.\n\n\
         Retired codes are never reused for another meaning.\n\
         See docs/language.md: chapter 13."
    ),
    entry!(
        "E0503",
        Retired,
        "retired (block numbers and constant block parameters)",
        "This error code was retired in phase 3 when the old numbered-timer dialect\n\
         (`TON(0, in, 20)`) was replaced by standard IEC 61131-3 function block instances.\n\n\
         Retired codes are never reused for another meaning.\n\
         See docs/language.md: chapter 13."
    ),
    entry!(
        "E0504",
        Retired,
        "retired (block numbers and constant block parameters)",
        "This error code was retired in phase 3 when the old numbered-timer dialect\n\
         (`TON(0, in, 20)`) was replaced by standard IEC 61131-3 function block instances.\n\n\
         Retired codes are never reused for another meaning.\n\
         See docs/language.md: chapter 13."
    ),
    entry!(
        codes::UNKNOWN_PARAMETER,
        Error,
        "an unknown parameter, or `:=` and `=>` mixed up",
        "A named call argument refers to a parameter that does not exist on the function or block,\n\
         or uses `:=` for a `VAR_OUTPUT` or `=>` for a `VAR_INPUT` / `VAR_IN_OUT`.\n\n\
         Fix: check the parameter name and use `:=` for inputs/in-outs and `=>` for outputs.\n\
         See docs/language.md: R-8.1.2."
    ),
    entry!(
        codes::MISSING_PARAMETER,
        Error,
        "a parameter is missing",
        "A required parameter was omitted from a call:\n\
         - A positional function call did not supply every `VAR_INPUT` and `VAR_IN_OUT`.\n\
         - A `VAR_IN_OUT` parameter was omitted (they must always be passed).\n\
         - A standard function call left out one of its required inputs.\n\n\
         Fix: supply all required arguments to the call.\n\
         See docs/language.md: R-8.1.3, R-8.2.2, R-8.3.2."
    ),
    entry!(
        codes::TOO_MANY_PARAMETERS,
        Error,
        "a parameter is given twice, or there are too many",
        "A call passed the same named parameter more than once, gave more positional arguments\n\
         than the function accepts, or exceeded the 16-input limit on `MIN`, `MAX`, `MUX` or\n\
         `CONCAT`.\n\n\
         Fix: remove the duplicate or extra argument, or nest calls when combining more than 16\n\
         values.\n\
         See docs/language.md: R-8.1.2, R-8.1.3, R-9.5.9."
    ),
    entry!(
        codes::PARAMETER_NAMES,
        Error,
        "parameters with and without names mixed, or names are needed",
        "A call mixed named (`IN := x`) and positional (`x`) arguments, or called a function block\n\
         instance without parameter names.\n\n\
         Function block instance calls must always use named parameters (for example\n\
         `Delay(IN := Start, PT := T#2s)`). Function calls may use either all named or all\n\
         positional arguments.\n\n\
         Fix: use named parameters throughout the call.\n\
         See docs/language.md: R-8.1.4."
    ),
    entry!(
        codes::BAD_IN_OUT,
        Error,
        "this can't be passed to a `VAR_IN_OUT`",
        "The argument passed to a `VAR_IN_OUT` parameter is not a writable variable of the exact\n\
         same type (including `STRING` length).\n\n\
         Values that cannot be passed to `VAR_IN_OUT`: expressions, constants, `VAR_INPUT` of the\n\
         calling POU, outputs of another instance (`t.Q`), `%I` inputs, and single bits (`w.3` or\n\
         `%QX0.0`, even via `AT`).\n\n\
         Fix: pass a matching writable variable.\n\
         See docs/language.md: R-8.2.3, R-8.2.4."
    ),
    entry!(
        codes::PROGRAM_TOO_LARGE,
        Error,
        "the program is too large",
        "The compiled program exceeds one of the fixed bytecode or table limits:\n\
         - At most 1,000,000 VM instructions.\n\
         - At most 65,536 types or 250,000 symbol names in the symbol table.\n\
         - At most 65,536 POUs, CASE statements, `VAR_IN_OUT` entries, or array index descriptors.\n\
         - At most 5,000 `ALARM` instances (including those inside arrays of blocks).\n\
         - At most 262,144 rows of instances of blocks whose methods have more than one version\n\
           or that implement an interface.\n\
         - At most 32 interfaces implemented by a single function block.\n\
         - At most 4,096 references and interface variables in a program.\n\n\
         Fix: reduce duplicated code, factor shared logic into function blocks, or trim unused\n\
         structures and alarms.\n\
         See docs/language.md: R-12.1.5, R-12.1.9, R-12.1.10, R-12.1.11, R-12.1.12, R-18.1.6, R-19.4.4."
    ),
    entry!(
        codes::EXPRESSION_TOO_COMPLEX,
        Error,
        "the expression is too complex",
        "Evaluating one expression would need more than 64 simultaneous intermediate values on the\n\
         VM operand stack.\n\n\
         Fix: break the expression into smaller steps using temporary variables.\n\
         See docs/language.md: R-12.1.3."
    ),
    entry!(
        codes::TOO_MUCH_MEMORY,
        Error,
        "the program needs too much memory",
        "The program's variables, constants and temporary storage exceed `[limits].memory_kib` in\n\
         `machine.toml` (default 1,024 KiB, configurable from 64 to 16,384 KiB), or a single\n\
         variable exceeds 16,384 KiB.\n\n\
         Fix: shrink large arrays/strings, or raise `memory_kib` under `[limits]` in `machine.toml`.\n\
         See docs/language.md: R-12.1.8, R-12.2.1."
    ),
    entry!(
        codes::CALLS_TOO_DEEP,
        Error,
        "calls are nested too deep",
        "The call chain starting from `PROGRAM` exceeds 32 levels of POUs calling each other.\n\n\
         Fix: flatten the call hierarchy so no call path is deeper than 32 POUs.\n\
         See docs/language.md: R-12.1.4."
    ),
    entry!(
        codes::SOURCE_TOO_LARGE,
        Error,
        "too much source text",
        "The source files under `src/` exceed a source-size limit:\n\
         - At most 1 MiB for any single `.st` file.\n\
         - At most 1,000 `.st` files and 16 MiB total across the project.\n\n\
         Fix: split very large files or remove unneeded files from `src/`.\n\
         See docs/language.md: R-12.1.6, R-12.1.7."
    ),
    entry!(
        codes::INTERNAL,
        Error,
        "a bug in the compiler",
        "An internal invariant of `plc-lang` failed, or the compiler emitted bytecode that the\n\
         bytecode verifier refused. This is a bug in `rust-plc`, not in your Structured Text.\n\n\
         Fix: please report the source snippet and full error text as an issue.\n\
         See docs/language.md: chapter 13."
    ),
    entry!(
        "W0003",
        Warning,
        "a hardware module in machine.toml is not used",
        "An I/O or encoder module declared under `[[rack.slots]]` in `machine.toml` has no\n\
         address referenced by the program, `tags.toml`, or `[safe_outputs]`.\n\n\
         The project still builds and runs, because spare terminals are common on a rack, but\n\
         an unused module can also mean a wrong slot order or a forgotten channel.\n\n\
         Fix: wire an address on this module in your program or `tags.toml`, or remove the slot\n\
         from `machine.toml` if the terminal is not fitted."
    ),
    entry!(
        "W0004",
        Warning,
        "more than one POU writes the same output",
        "Two POUs of the program write the same `%Q` address, by its address, a name with `AT`, an\n\
         output parameter or a `VAR_IN_OUT`. In a scan in which both run, the last one wins, so\n\
         the output may not do what the other one says. It is fine when only one of them runs at a\n\
         time, such as hand and automatic. A POU that nothing calls doesn't count.\n\n\
         Fix: let each block write a variable, and write the output in one place."
    ),
    entry!(
        codes::HIDES_GLOBAL,
        Warning,
        "a local name hides a global variable",
        "A local variable, parameter or constant inside a POU has the same name as a `VAR_GLOBAL`\n\
         variable. Inside this POU, the local declaration takes precedence and the global variable\n\
         is hidden.\n\n\
         Fix: rename the local declaration if you meant to access the global variable.\n\
         See docs/language.md: R-3.1.7."
    ),
    entry!(
        codes::NEVER_CALLED,
        Warning,
        "an instance that is never called",
        "A function block instance (such as a `TON`, `R_TRIG`, `ALARM`, or user `FUNCTION_BLOCK`)\n\
         is declared, but never called and never passed as a `VAR_IN_OUT`. Its outputs will never\n\
         update and an uncalled `ALARM` can never raise.\n\n\
         Fix: call the instance in the scan logic, or remove it if it is unused.\n\
         See docs/language.md: R-8.4.9, R-9.10.1."
    ),
    entry!(
        codes::TEXT_IS_CUT,
        Warning,
        "a start value that is too long for its STRING",
        "A `STRING[n]` variable or constant was given a start value longer than `n` bytes. The\n\
         compiler keeps the first `n` bytes and truncates the rest.\n\n\
         Fix: shorten the string literal or increase the declared `STRING[n]` length (up to 254).\n\
         See docs/language.md: R-3.3.10."
    ),
    entry!(
        codes::SUPER_NOT_CALLED,
        Warning,
        "the body of the block behind `EXTENDS` is never run",
        "A FUNCTION_BLOCK extends a base block whose body has statements, yet no statement in\n\
         the derived block's body calls `SUPER()`.\n\n\
         Because the base block's body is not run automatically, timers, alarms, or state updates\n\
         in the base body would never execute.\n\n\
         Fix: call `SUPER();` in the derived block's body if the base body should run.\n\
         See docs/language.md: R-17.3.4."
    ),
    entry!(
        codes::HIDES_MEMBER,
        Warning,
        "a name in a method hides one of the block",
        "A variable declared inside a METHOD or PROPERTY accessor has the same name (ignoring\n\
         case) as a variable, method, or property of its owning FUNCTION_BLOCK.\n\n\
         Inside the method, the bare name refers to the local variable; use `THIS.Name` to reach\n\
         the hidden member of the block.\n\n\
         Fix: rename the local variable if hiding the block member was not intended.\n\
         See docs/language.md: R-17.1.5."
    ),
    entry!(
        codes::SHARED_TASK_WRITE,
        Warning,
        "a variable that two tasks write",
        "Two different tasks write to the same global variable (directly or through a called\n\
         FUNCTION). Because a faster task can run between statements of a slower task, concurrent\n\
         writes can overwrite each other.\n\n\
         Fix: give each shared variable a single writer task and have other tasks only read it.\n\
         See docs/language.md: R-16.3.2, R-16.3.3."
    ),
    entry!(
        codes::TORN_TASK_READ,
        Warning,
        "parts of a variable are read one after the other, while a faster task can replace it",
        "A faster task replaces a whole variable in one assignment (for example `Last := Now;`),\n\
         while a slower task that can be paused between statements reads parts of that variable\n\
         at more than one place (or inside a loop). The faster task can run between those reads,\n\
         so the parts may come from two different moments.\n\n\
         Fix: copy the whole variable into a local variable in one assignment first, then read\n\
         parts of the copy.\n\
         See docs/language.md: R-16.3.6."
    ),
];

/// Looks up the full explanation of a compiler code, ignoring case and surrounding spaces.
pub fn explain(code: &str) -> Option<Explanation> {
    let needle = code.trim();
    EXPLANATIONS
        .iter()
        .find(|entry| entry.code.eq_ignore_ascii_case(needle))
        .copied()
}

#[cfg(test)]
mod tests {
    use crate::diag::{severity, Severity};

    use super::*;

    const RETIRED: [&str; 4] = ["E0304", "E0502", "E0503", "E0504"];
    const PROJECT_WARNINGS: [&str; 2] = ["W0003", "W0004"];

    #[test]
    fn every_compiler_code_has_a_matching_explanation() {
        assert!(EXPLANATIONS.is_sorted_by(|a, b| a.code < b.code));
        for &(code, meaning) in codes::ALL {
            let found = explain(code).unwrap_or_else(|| panic!("missing explanation for {code}"));
            assert_eq!(found.code, code);
            assert_eq!(found.summary, meaning, "{code}");
            let expected_kind = match severity(code) {
                Severity::Error => CodeKind::Error,
                Severity::Warning => CodeKind::Warning,
            };
            assert_eq!(found.kind, expected_kind, "{code}");
            assert!(!found.detail.trim().is_empty(), "{code}");
        }
    }

    #[test]
    fn retired_codes_and_no_extra_codes_are_present() {
        for code in RETIRED {
            let found = explain(code).unwrap_or_else(|| panic!("missing retired code {code}"));
            assert_eq!(found.kind, CodeKind::Retired, "{code}");
            assert!(!found.detail.trim().is_empty(), "{code}");
        }
        for code in PROJECT_WARNINGS {
            let found = explain(code).unwrap_or_else(|| panic!("missing project warning {code}"));
            assert_eq!(found.kind, CodeKind::Warning, "{code}");
            assert!(!found.detail.trim().is_empty(), "{code}");
        }
        for entry in EXPLANATIONS {
            let active = codes::ALL.iter().any(|&(code, _)| code == entry.code);
            let retired = RETIRED.contains(&entry.code);
            let project = PROJECT_WARNINGS.contains(&entry.code);
            assert!(
                active || retired || project,
                "stale explanation for {}",
                entry.code
            );
            assert!(
                !(active && retired),
                "both active and retired: {}",
                entry.code
            );
        }
    }

    #[test]
    fn lookup_ignores_case_and_rejects_unknown_codes() {
        assert_eq!(explain("e0401"), explain("E0401"));
        assert_eq!(explain(" w0102 "), explain("W0102"));
        assert_eq!(explain("E9999"), None);
        assert_eq!(explain(""), None);
    }
}
