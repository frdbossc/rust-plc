//! Makes programs that the compiler must accept, with every kind of statement, expression, call
//! and type. Few variables of each type and functions that change global ones, so that what
//! happens too early or too late shows.

use std::collections::HashMap;

use plc_lang::stdlib::{conversion_exists, Side, Signature};
use plc_lang::types::{as_real, converts, is_bits, is_integer, is_number, is_real};
use plc_vm::{Block, Elementary as E};

/// SplitMix64. The same seed gives the same sequence.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    /// True in `percent` of the cases.
    fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'t, T>(&mut self, list: &'t [T]) -> &'t T {
        &list[self.below(list.len())]
    }

    fn shuffle<T>(&mut self, list: &mut [T]) {
        for i in (1..list.len()).rev() {
            list.swap(i, self.below(i + 1));
        }
    }
}

pub struct Program {
    pub text: String,
    /// Statement `n` runs alone when `Main.Step` is `n + 1`.
    pub statements: Vec<String>,
}

#[derive(Clone, Debug, PartialEq)]
enum Ty {
    El(E),
    Text(u8),
    Color,
    Small,
    Big,
    Array(Vec<(i32, i32)>, Box<Ty>),
    /// Position in `Gen::pous`.
    Block(usize),
    /// Position in `Gen::interfaces`.
    Interface(usize),
    Std(Block),
}

const TYPES: &str = "TYPE
    Color : (Red, Green := Cn5, Blue, Black := -7) := Green;
    Small : STRUCT a : INT := Cn3; b : BOOL; c : REAL; END_STRUCT;
    Big : STRUCT s : Small := (a := 4); t : STRING[Cn6 + Cn2] := 'big'; m : ARRAY[Cn1..Cn3] OF DINT := [1, 2]; w : WORD; e : Color; l : LREAL := 0.5; END_STRUCT;
END_TYPE
";

/// Bounds and lengths of the types. `Cn5` is a constant with the value 5.
const NUMBERS: [i32; 10] = [0, 1, 2, 3, 4, 5, 6, 20, 80, 254];

/// The constants in a random order. Some need others.
fn numbers(rng: &mut Rng) -> String {
    let mut lines: Vec<_> = NUMBERS
        .iter()
        .enumerate()
        .map(|(i, number)| match i > 0 && rng.chance(50) {
            true => {
                let other = NUMBERS[rng.below(i)];
                format!("    Cn{number} : INT := {} + Cn{other};\n", number - other)
            }
            false => format!("    Cn{number} : INT := {number};\n"),
        })
        .collect();
    lines.push("    Usual : Color;\n".to_string());
    lines.push("    Same : Color := Usual;\n".to_string());
    lines.push("    Dark : Color := Color#Black;\n".to_string());
    rng.shuffle(&mut lines);
    format!("VAR_GLOBAL CONSTANT\n{}END_VAR\n", lines.concat())
}
const COLORS: [&str; 4] = ["Red", "Green", "Blue", "Black"];

#[derive(Clone, PartialEq)]
enum Part {
    Text(String),
    Index(Vec<(i32, i32)>),
}

/// A variable or a part of one.
#[derive(Clone)]
struct Access {
    parts: Vec<Part>,
    ty: Ty,
    write: bool,
    in_out: bool,
}

/// A FUNCTION or FUNCTION_BLOCK that can be called.
struct Pou {
    name: String,
    is_block: bool,
    result: Option<Ty>,
    inputs: Vec<(String, Ty)>,
    in_outs: Vec<(String, Ty)>,
    outputs: Vec<(String, Ty)>,
}

/// A method of a block, or a property with both parts.
#[derive(Clone)]
struct Method {
    /// Position of the block in `Gen::pous`.
    owner: usize,
    /// A method only calls those with a lower number, also in a version of another block. So
    /// nothing calls itself, except through a `VAR_IN_OUT`.
    number: usize,
    name: String,
    is_property: bool,
    is_abstract: bool,
    result: Option<Ty>,
    inputs: Vec<(String, Ty)>,
    in_outs: Vec<(String, Ty)>,
    outputs: Vec<(String, Ty)>,
    /// The sections with the parameters. Every version has the same.
    head: String,
}

/// An INTERFACE with its bases and members.
#[derive(Clone)]
struct Interface {
    name: String,
    extends: Vec<usize>,
    methods: Vec<Method>,
}

/// What a block can have besides its body.
#[derive(Clone, Default)]
struct Shape {
    base: Option<usize>,
    implements: Vec<usize>,
    is_abstract: bool,
    /// Its variables and those of its bases, as its methods see them.
    members: Vec<Access>,
}

struct Gen<'r> {
    rng: &'r mut Rng,
    interfaces: Vec<Interface>,
    pous: Vec<Pou>,
    scope: Vec<Access>,
    shapes: HashMap<usize, Shape>,
    methods: Vec<Method>,
    /// Next unique method/property number across interfaces and blocks.
    next_method: usize,
    /// The block of which this is a method or the body.
    this: Option<usize>,
    /// Only methods with a lower number can be called here.
    below: usize,
    /// Loops around this statement.
    loops: usize,
    is_program: bool,
}

/// Declares variables and puts them in the scope.
struct Section {
    text: String,
}

fn array(bounds: &[(i32, i32)], element: Ty) -> Ty {
    Ty::Array(bounds.to_vec(), Box::new(element))
}

/// The types of parameters and variables that aren't elementary.
fn larger_types() -> Vec<Ty> {
    vec![
        Ty::Text(5),
        Ty::Text(20),
        Ty::Text(254),
        Ty::Color,
        Ty::Small,
        Ty::Big,
        array(&[(0, 2)], Ty::El(E::Int)),
        array(&[(-1, 1), (2, 3)], Ty::El(E::Real)),
        array(&[(1, 2)], Ty::Small),
        array(&[(1, 3)], Ty::El(E::Byte)),
        array(&[(0, 1)], Ty::Text(5)),
        array(&[(5, 6)], array(&[(0, 1)], Ty::El(E::Lint))),
    ]
}

impl Gen<'_> {
    /// A bound or a length: the number, or a constant with that value.
    fn bound(&mut self, number: i32) -> String {
        let all = [
            number.to_string(),
            match number < 0 {
                true => format!("-Cn{}", -number),
                false => format!("Cn{number}"),
            },
            format!("Cn3 + {}", number - 3),
        ];
        self.rng.pick(&all).clone()
    }

    fn name(&mut self, ty: &Ty) -> String {
        match ty {
            Ty::El(e) => e.name().to_string(),
            Ty::Text(80) => "STRING".to_string(),
            Ty::Text(max) => format!("STRING[{}]", self.bound(i32::from(*max))),
            Ty::Color => "Color".to_string(),
            Ty::Small => "Small".to_string(),
            Ty::Big => "Big".to_string(),
            Ty::Array(bounds, element) => {
                let bounds = bounds.iter();
                let bounds: Vec<_> = bounds
                    .map(|(low, high)| format!("{}..{}", self.bound(*low), self.bound(*high)))
                    .collect();
                format!("ARRAY[{}] OF {}", bounds.join(", "), self.name(element))
            }
            Ty::Block(i) => self.pous[*i].name.clone(),
            Ty::Interface(i) => self.interfaces[*i].name.clone(),
            Ty::Std(block) => block.name().to_string(),
        }
    }

    // Variables

    fn add(&mut self, name: &str, ty: &Ty, write: bool, in_out: bool) {
        let access = Access {
            parts: vec![Part::Text(name.to_string())],
            ty: ty.clone(),
            write,
            in_out,
        };
        self.add_parts(access, name.starts_with('%'));
    }

    fn add_parts(&mut self, access: Access, is_address: bool) {
        let more = |part: Part, ty: &Ty| {
            let mut access = access.clone();
            access.parts.push(part);
            access.ty = ty.clone();
            access
        };
        let member = |name: &str, ty: Ty| more(Part::Text(format!(".{name}")), &ty);
        match &access.ty {
            Ty::El(e) if is_bits(*e) && !is_address => {
                for bit in [0, e.size() * 8 - 1] {
                    let mut access = member(&bit.to_string(), Ty::El(E::Bool));
                    access.in_out = false;
                    self.scope.push(access);
                }
            }
            Ty::Small => {
                for (name, ty) in [("a", E::Int), ("b", E::Bool), ("c", E::Real)] {
                    self.add_parts(member(name, Ty::El(ty)), false);
                }
            }
            Ty::Big => {
                let m = array(&[(1, 3)], Ty::El(E::Dint));
                let l = Ty::El(E::Lreal);
                for (name, ty) in [
                    ("s", Ty::Small),
                    ("t", Ty::Text(8)),
                    ("m", m),
                    ("w", Ty::El(E::Word)),
                    ("e", Ty::Color),
                    ("l", l),
                ] {
                    self.add_parts(member(name, ty), false);
                }
            }
            Ty::Array(bounds, element) => {
                self.add_parts(more(Part::Index(bounds.clone()), element), false)
            }
            Ty::Block(i) => {
                let pou = &self.pous[*i];
                let inputs = pou.inputs.iter().map(|(name, ty)| member(name, ty.clone()));
                let mut all: Vec<_> = inputs
                    .map(|a| Access {
                        write: true,
                        in_out: true,
                        ..a
                    })
                    .collect();
                let outputs = pou
                    .outputs
                    .iter()
                    .map(|(name, ty)| member(name, ty.clone()));
                all.extend(outputs.map(|a| Access {
                    write: false,
                    in_out: false,
                    ..a
                }));
                for access in all {
                    self.add_parts(access, false);
                }
            }
            Ty::Std(block) => {
                for m in block.members().iter().filter(|m| !m.flags.hidden) {
                    let mut access = member(m.name, Ty::El(m.ty));
                    (access.write, access.in_out) = (m.flags.input, m.flags.input);
                    self.add_parts(access, false);
                }
            }
            _ => {}
        }
        self.scope.push(access);
    }

    fn render(&mut self, access: &Access, d: usize) -> String {
        let mut text = String::new();
        for part in &access.parts {
            match part {
                Part::Text(part) => text += part,
                Part::Index(bounds) => {
                    let indexes: Vec<_> = bounds.iter().map(|b| self.index(*b, d)).collect();
                    text += &format!("[{}]", indexes.join(", "));
                }
            }
        }
        text
    }

    /// Mostly inside the bounds.
    fn index(&mut self, (low, high): (i32, i32), d: usize) -> String {
        let inside = low + self.rng.below((high - low + 1) as usize) as i32;
        match self.rng.below(20) {
            0..5 => inside.to_string(),
            5 if d > 0 => self.variable(&Ty::El(E::Int)).unwrap_or(inside.to_string()),
            6..12 if d > 0 => {
                let ty = *self.rng.pick(&[
                    E::Sint,
                    E::Usint,
                    E::Int,
                    E::Uint,
                    E::Dint,
                    E::Udint,
                    E::Lint,
                ]);
                if low < 0 && matches!(ty, E::Usint | E::Uint | E::Udint) {
                    return inside.to_string();
                }
                let value = self.exact(&Ty::El(ty), d - 1);
                format!("LIMIT({low}, {value}, {high})")
            }
            12..16 if d > 0 => {
                let ty = *self.rng.pick(&[E::Int, E::Dint, E::Sint]);
                let call = self.function(&Ty::El(ty), d - 1);
                let call = call.unwrap_or(inside.to_string());
                format!("LIMIT({low}, {call}, {high})")
            }
            _ if d > 0 => {
                // One of the indexes that a function may change in between.
                let i = self.variable(&Ty::El(E::Int)).unwrap_or(inside.to_string());
                format!("LIMIT({low}, {i}, {high})")
            }
            _ => inside.to_string(),
        }
    }

    fn accesses(&mut self, fits: impl Fn(&Access) -> bool) -> Option<Access> {
        let all: Vec<_> = self.scope.iter().filter(|a| fits(a)).collect();
        if all.is_empty() {
            return None;
        }
        let access = (*self.rng.pick(&all)).clone();
        Some(access)
    }

    fn variable(&mut self, ty: &Ty) -> Option<String> {
        let access = self.accesses(|a| a.ty == *ty)?;
        let d = usize::from(self.rng.chance(30));
        Some(self.render(&access, d))
    }

    // Values

    /// An integer that fits, without a type.
    fn small(&mut self, ty: E) -> String {
        if is_real(ty) {
            return self
                .rng
                .pick(&["0.5", "2.0", "10", "1.5E3", "-0.25", "3"])
                .to_string();
        }
        let signed = !is_bits(ty) && converts(E::Sint, ty) || ty == E::Sint;
        match self.rng.below(5) {
            0 if signed => format!("-{}", self.rng.below(100)),
            1 => format!("16#{:X}", self.rng.below(120)),
            _ => self.rng.below(100).to_string(),
        }
    }

    /// Something without a type of its own that takes `ty` (R-6.2.4 to R-6.2.8).
    fn untyped(&mut self, ty: E, d: usize) -> String {
        let (a, b) = (self.small(ty), self.small(ty));
        let choice = if d == 0 { 9 } else { self.rng.below(12) };
        match choice {
            0 => format!("SEL({}, {a}, {b})", self.exact(&Ty::El(E::Bool), d - 1)),
            1 if is_number(ty) => format!("MAX({a}, {b})"),
            2 if is_number(ty) => format!("ABS(MIN({a}, {b}))"),
            3 if is_real(ty) => format!("SQRT({a})"),
            _ => a,
        }
    }

    fn literal(&mut self, ty: &Ty) -> String {
        match ty {
            Ty::El(E::Bool) => self.rng.pick(&["TRUE", "FALSE", "BOOL#1"]).to_string(),
            Ty::El(E::Time) => {
                let all = [
                    "T#0s",
                    "T#5ms",
                    "T#1.5s",
                    "T#-7ns",
                    "T#1h2m3s",
                    "T#9223372036854775807ns",
                    "T#-3us",
                    "T#12345678ns",
                ];
                self.rng.pick(&all).to_string()
            }
            Ty::El(e) if is_real(*e) => {
                let all = [
                    "0.0", "1.0", "-1.5", "0.1", "1.0E10", "-2.5", "3.0E38", "1.0E-5", "100.25",
                ];
                format!("{}#{}", e.name(), self.rng.pick(&all))
            }
            Ty::El(e) => {
                let (low, high) = plc_lang::literal::range(*e).expect("a range");
                let value = match self.rng.below(8) {
                    0 => high,
                    1 => low,
                    2 => high - 1,
                    3 => low.min(0).max(-(self.rng.below(100) as i128)).max(low),
                    _ => (self.rng.below(120) as i128).min(high),
                };
                format!("{}#{value}", e.name())
            }
            Ty::Text(_) => {
                let all = [
                    "''",
                    "'a'",
                    "'abc'",
                    "'Hello world'",
                    "'12'",
                    "' -7 '",
                    "'1.5'",
                    "'TRUE'",
                    "'b$N$FF'",
                    "'abcabcabcabcabcabcabcabc'",
                ];
                self.rng.pick(&all).to_string()
            }
            Ty::Color => format!(
                "Color{}{}",
                self.rng.pick(&["#", "."]),
                self.rng.pick(&COLORS)
            ),
            Ty::Interface(_) => "NULL".to_string(),
            _ => panic!("no literal of {ty:?}"),
        }
    }

    /// All interfaces that `iface` is or extends (transitive closure).
    fn iface_all(&self, iface: usize) -> Vec<usize> {
        let mut all = vec![iface];
        let mut i = 0;
        while i < all.len() {
            for &base in &self.interfaces[all[i]].extends {
                if !all.contains(&base) {
                    all.push(base);
                }
            }
            i += 1;
        }
        all
    }

    /// All interfaces implemented by `block` (through `EXTENDS` of blocks and interfaces).
    fn block_implements(&self, block: usize) -> Vec<usize> {
        let mut all = Vec::new();
        for b in self.bases(block) {
            if let Some(shape) = self.shapes.get(&b) {
                for &iface in &shape.implements {
                    for id in self.iface_all(iface) {
                        if !all.contains(&id) {
                            all.push(id);
                        }
                    }
                }
            }
        }
        all
    }

    /// Whether a value of `ty` implicitly converts to `Ty::Interface(wanted)`.
    fn fits_interface(&self, ty: &Ty, wanted: usize) -> bool {
        match ty {
            Ty::Interface(i) => self.iface_all(*i).contains(&wanted),
            Ty::Block(b) => self.block_implements(*b).contains(&wanted),
            _ => false,
        }
    }

    /// All methods and properties of `iface` and its extended interfaces, below `self.below`.
    fn iface_methods(&self, iface: usize) -> Vec<Method> {
        let mut found: Vec<Method> = Vec::new();
        for id in self.iface_all(iface) {
            for method in &self.interfaces[id].methods {
                if method.number < self.below && found.iter().all(|f| f.name != method.name) {
                    found.push(method.clone());
                }
            }
        }
        found
    }

    /// An expression whose type converts by itself.
    fn converting(&mut self, ty: &Ty, d: usize) -> String {
        if let Ty::Interface(wanted) = ty {
            return self.interface_expr(*wanted, d);
        }
        let Ty::El(to) = ty else {
            return self.exact(ty, d);
        };
        let from: Vec<_> = E::ALL.iter().filter(|from| converts(**from, *to)).collect();
        if !from.is_empty() && self.rng.chance(45) {
            let from = **self.rng.pick(&from);
            return self.exact(&Ty::El(from), d);
        }
        self.exact(ty, d)
    }

    /// An expression convertible to `Iface{wanted}`: a block instance, an interface variable
    /// (exact or sub-interface), `NULL`, or a call returning one.
    fn interface_expr(&mut self, wanted: usize, d: usize) -> String {
        if self.rng.chance(15) {
            return "NULL".to_string();
        }
        if d > 0 && self.rng.chance(20) {
            if let Some(call) = self.function(&Ty::Interface(wanted), d - 1) {
                return call;
            }
        }
        // Prefer block instances (TO_REF) and interface variables (exact or widening).
        let prefer_block = self.rng.chance(45);
        if prefer_block {
            let all: Vec<_> = self
                .scope
                .iter()
                .filter(|a| {
                    matches!(a.ty, Ty::Block(b) if self.block_implements(b).contains(&wanted))
                        && a.in_out
                })
                .cloned()
                .collect();
            if !all.is_empty() {
                let access = self.rng.pick(&all).clone();
                let depth = usize::from(d > 0 && self.rng.chance(30));
                return self.render(&access, depth);
            }
        }
        let all: Vec<_> = self
            .scope
            .iter()
            .filter(|a| {
                self.fits_interface(&a.ty, wanted) && (!matches!(a.ty, Ty::Block(_)) || a.in_out)
            })
            .cloned()
            .collect();
        if !all.is_empty() {
            let access = self.rng.pick(&all).clone();
            let depth = usize::from(d > 0 && self.rng.chance(30));
            return self.render(&access, depth);
        }
        "NULL".to_string()
    }

    /// The right side of an operation: a value or an untyped number.
    fn right(&mut self, ty: E, d: usize) -> String {
        if self.rng.chance(30) && (is_number(ty) || is_bits(ty)) {
            self.untyped(ty, d)
        } else {
            self.converting(&Ty::El(ty), d)
        }
    }

    /// Seldom 0, and never a constant 0.
    fn divisor(&mut self, ty: E, d: usize) -> String {
        match self.rng.below(10) {
            0..5 => (self.rng.below(9) + 1).to_string(),
            5..9 => format!("MAX(1, {})", self.converting(&Ty::El(ty), d)),
            _ => self.variable(&Ty::El(ty)).unwrap_or("3".to_string()),
        }
    }

    /// Sometimes the next operand stands on a new line.
    fn sign(&mut self, sign: &str) -> String {
        let end = if self.rng.chance(4) {
            "\n        "
        } else {
            " "
        };
        format!(" {sign}{end}")
    }

    /// A call of a standard function, with or without names.
    fn standard(&mut self, name: &str, arguments: Vec<String>) -> String {
        if self.rng.chance(70) {
            return format!("{name}({})", arguments.join(", "));
        }
        let signature = Signature::find(name).expect("a function");
        let arguments = arguments.into_iter().enumerate();
        let mut arguments: Vec<_> = arguments
            .map(|(i, a)| format!("{} := {a}", signature.parameter_name(i)))
            .collect();
        self.rng.shuffle(&mut arguments);
        format!("{name}({})", arguments.join(", "))
    }

    /// `SEL`, `MUX` or `MOVE`.
    fn chosen(&mut self, ty: &Ty, d: usize) -> String {
        // One of them has the type, and the others may convert to it.
        let mut values = vec![self.exact(ty, d)];
        let is_mux = self.rng.chance(50);
        let count = if is_mux { self.rng.below(4) } else { 1 };
        for _ in 0..count {
            let value = match ty {
                Ty::El(e) if is_number(*e) || is_bits(*e) => self.right(*e, d),
                _ => self.converting(ty, d),
            };
            values.push(value);
        }
        self.rng.shuffle(&mut values);
        if self.rng.chance(10) {
            let value = self.exact(ty, d);
            return self.standard("MOVE", vec![value]);
        }
        let (name, first) = match is_mux {
            true => ("MUX", self.converting(&Ty::El(E::Dint), d)),
            false => ("SEL", self.exact(&Ty::El(E::Bool), d)),
        };
        let first = if is_mux && self.rng.chance(60) {
            format!("LIMIT(-1, DINT#1 * {first}, 4)")
        } else {
            first
        };
        values.insert(0, first);
        self.standard(name, values)
    }

    /// A call of a FUNCTION with this result, if there is one.
    fn function(&mut self, ty: &Ty, d: usize) -> Option<String> {
        let all: Vec<_> = (0..self.pous.len())
            .filter(|i| self.pous[*i].result.as_ref() == Some(ty))
            .collect();
        if self.rng.chance(35) {
            if let Some(call) = self.method_call(Some(ty), d) {
                return Some(call);
            }
        }
        if all.is_empty() {
            return None;
        }
        let i = *self.rng.pick(&all);
        self.call(i, "", d)
    }

    fn conversion(&mut self, to: Side, d: usize) -> String {
        let sides = E::ALL
            .iter()
            .map(|e| Side::Elementary(*e))
            .chain([Side::Text]);
        let from: Vec<_> = sides.filter(|from| conversion_exists(*from, to)).collect();
        let from = *self.rng.pick(&from);
        let value = match from {
            Side::Elementary(e) => self.converting(&Ty::El(e), d),
            Side::Text => self.exact(&Ty::Text(254), d),
        };
        format!("{}_TO_{}({value})", from.name(), to.name())
    }

    /// An expression with this type. For a STRING, one of any length.
    fn exact(&mut self, ty: &Ty, d: usize) -> String {
        if let Ty::Interface(wanted) = ty {
            return self.interface_expr(*wanted, d);
        }
        if d == 0 || self.rng.chance(25) {
            let variable = match ty {
                Ty::Text(_) => {
                    let access = self.accesses(|a| matches!(a.ty, Ty::Text(_)));
                    access.map(|a| self.render(&a, 0))
                }
                _ => self.variable(ty),
            };
            let is_single = matches!(ty, Ty::El(_) | Ty::Text(_) | Ty::Color);
            return match variable {
                Some(variable) if !is_single || self.rng.chance(75) => variable,
                _ => self.literal(ty),
            };
        }
        let d = d - 1;
        if self.rng.chance(20) {
            if let Some(call) = self.function(ty, d) {
                return call;
            }
        }
        match ty {
            Ty::El(E::Bool) => self.boolean(d),
            Ty::El(E::Time) => self.time(d),
            Ty::El(e) if is_real(*e) => self.real(*e, d),
            Ty::El(e) if is_bits(*e) => self.bits(*e, d),
            Ty::El(e) => self.integer(*e, d),
            Ty::Text(_) => self.text(d),
            Ty::Color => self.chosen(ty, d),
            _ => self.exact(ty, 0),
        }
    }

    fn integer(&mut self, ty: E, d: usize) -> String {
        let this = Ty::El(ty);
        let signed = converts(E::Sint, ty) || ty == E::Sint;
        match self.rng.below(16) {
            0..4 => {
                let sign = *self.rng.pick(&["+", "-", "*"]);
                let (a, b) = (self.exact(&this, d), self.right(ty, d));
                let sign = self.sign(sign);
                if self.rng.chance(50) {
                    format!("({a}{sign}{b})")
                } else {
                    format!("({b}{sign}{a})")
                }
            }
            4 => {
                let (a, b, c) = (self.exact(&this, d), self.right(ty, d), self.right(ty, d));
                let (x, y) = (self.sign("+"), self.sign("-"));
                format!("({a}{x}{b}{y}{c})")
            }
            5 | 6 => {
                let sign = *self.rng.pick(&["/", "MOD"]);
                let (a, b) = (self.exact(&this, d), self.divisor(ty, d));
                let sign = self.sign(sign);
                format!("({a}{sign}{b})")
            }
            7 if signed => format!("(-({}))", self.exact(&this, d)),
            8 => format!("ABS({})", self.exact(&this, d)),
            9 => self.smallest(ty, d),
            10 | 11 => self.chosen(&this, d),
            12 if ty == E::Int => match self.rng.below(3) {
                0 => format!("LEN({})", self.exact(&Ty::Text(254), d)),
                1 => {
                    let (a, b) = (self.exact(&Ty::Text(254), d), self.exact(&Ty::Text(254), d));
                    self.standard("FIND", vec![a, b])
                }
                _ => format!("Color_TO_INT({})", self.exact(&Ty::Color, d)),
            },
            12 if ty == E::Dint => {
                let real = *self.rng.pick(&[E::Real, E::Lreal]);
                format!("TRUNC({})", self.exact(&Ty::El(real), d))
            }
            _ => self.conversion(Side::Elementary(ty), d),
        }
    }

    /// `MIN`, `MAX` or `LIMIT`.
    fn smallest(&mut self, ty: E, d: usize) -> String {
        let name = *self.rng.pick(&["MIN", "MAX", "LIMIT"]);
        let more = if name == "LIMIT" {
            2
        } else {
            1 + self.rng.below(3)
        };
        let mut values = vec![self.exact(&Ty::El(ty), d)];
        for _ in 0..more {
            values.push(self.right(ty, d));
        }
        self.rng.shuffle(&mut values);
        self.standard(name, values)
    }

    fn real(&mut self, ty: E, d: usize) -> String {
        let this = Ty::El(ty);
        // Some functions make a real of an integer.
        let from: Vec<_> = E::ALL
            .iter()
            .filter(|from| as_real(**from) == Some(ty))
            .collect();
        let from = **self.rng.pick(&from);
        match self.rng.below(16) {
            0..4 => {
                let sign = *self.rng.pick(&["+", "-", "*", "/"]);
                let (a, b) = (self.exact(&this, d), self.right(ty, d));
                let sign = self.sign(sign);
                format!("({a}{sign}{b})")
            }
            4 => format!("({} * 0.5)", self.exact(&Ty::El(from), d)),
            5 => format!(
                "({} ** {})",
                self.exact(&Ty::El(from), d),
                self.right(from, d)
            ),
            6 => format!("(-({}))", self.exact(&this, d)),
            7 => format!("ABS({})", self.exact(&this, d)),
            8 => self.smallest(ty, d),
            9 => self.chosen(&this, d),
            10 | 11 => {
                let name = *self.rng.pick(&[
                    "SQRT", "LN", "LOG", "EXP", "SIN", "COS", "TAN", "ASIN", "ACOS", "ATAN",
                ]);
                format!("{name}({})", self.exact(&Ty::El(from), d))
            }
            12 => {
                let name = *self.rng.pick(&["ATAN2", "EXPT"]);
                let values = vec![self.exact(&Ty::El(from), d), self.right(from, d)];
                self.standard(name, values)
            }
            13 => {
                let name = *self.rng.pick(&["NORM_X", "SCALE_X"]);
                let mut values = vec![
                    self.exact(&Ty::El(from), d),
                    self.right(from, d),
                    self.right(from, d),
                ];
                self.rng.shuffle(&mut values);
                self.standard(name, values)
            }
            _ => self.conversion(Side::Elementary(ty), d),
        }
    }

    fn bits(&mut self, ty: E, d: usize) -> String {
        let this = Ty::El(ty);
        match self.rng.below(10) {
            0..4 => {
                let sign = *self.rng.pick(&["AND", "OR", "XOR", "&"]);
                let (a, b) = (self.exact(&this, d), self.right(ty, d));
                format!("({a} {sign} {b})")
            }
            4 => format!("(NOT {})", self.exact(&this, d)),
            5 | 6 => {
                let name = *self.rng.pick(&["SHL", "SHR", "ROL", "ROR"]);
                let n = self.converting(&Ty::El(E::Dint), d);
                let n = if self.rng.chance(70) {
                    format!("LIMIT(-1, DINT#0 + {n}, 70)")
                } else {
                    n
                };
                let values = vec![self.exact(&this, d), n];
                self.standard(name, values)
            }
            7 => self.chosen(&this, d),
            _ => self.conversion(Side::Elementary(ty), d),
        }
    }

    fn time(&mut self, d: usize) -> String {
        let this = Ty::El(E::Time);
        match self.rng.below(12) {
            0 | 1 => {
                let sign = *self.rng.pick(&["+", "-"]);
                let (a, b) = (self.exact(&this, d), self.exact(&this, d));
                format!("({a} {sign} {b})")
            }
            2..5 => {
                let ty = *self.rng.pick(&[
                    E::Sint,
                    E::Usint,
                    E::Int,
                    E::Uint,
                    E::Dint,
                    E::Udint,
                    E::Lint,
                    E::Real,
                    E::Lreal,
                ]);
                let t = self.exact(&this, d);
                match self.rng.below(3) {
                    0 => format!("({t} * {})", self.right(ty, d)),
                    1 => format!("({} * {t})", self.right(ty, d)),
                    _ if is_real(ty) => {
                        let sign = self.sign("/");
                        format!("({t}{sign}{})", self.exact(&Ty::El(ty), d))
                    }
                    _ => {
                        let sign = self.sign("/");
                        format!("({t}{sign}{})", self.divisor(ty, d))
                    }
                }
            }
            5 => format!("(-({}))", self.exact(&this, d)),
            6 => {
                let name = *self.rng.pick(&["MIN", "MAX", "LIMIT"]);
                let count = if name == "LIMIT" { 3 } else { 2 };
                let values = (0..count).map(|_| self.exact(&this, d)).collect();
                self.standard(name, values)
            }
            7 => self.chosen(&this, d),
            8 => "TIME()".to_string(),
            _ => self.conversion(Side::Elementary(E::Time), d),
        }
    }

    fn boolean(&mut self, d: usize) -> String {
        let this = Ty::El(E::Bool);
        let compare = ["=", "<>", "<", "<=", ">", ">="];
        match self.rng.below(16) {
            0..5 => {
                let numbers: Vec<_> = E::ALL
                    .iter()
                    .filter(|e| is_number(**e) || is_bits(**e))
                    .collect();
                let ty = **self.rng.pick(&numbers);
                let sign = *self.rng.pick(&compare);
                let (a, b) = (self.exact(&Ty::El(ty), d), self.right(ty, d));
                if self.rng.chance(50) {
                    format!("({a} {sign} {b})")
                } else {
                    format!("({b} {sign} {a})")
                }
            }
            5 | 6 => {
                let ty = [Ty::Text(254), Ty::El(E::Time)][self.rng.below(2)].clone();
                let sign = *self.rng.pick(&compare);
                format!("({} {sign} {})", self.exact(&ty, d), self.exact(&ty, d))
            }
            7 => {
                if !self.interfaces.is_empty() && self.rng.chance(45) {
                    if let Some(left) = self.accesses(|a| matches!(a.ty, Ty::Interface(_))) {
                        let Ty::Interface(wanted) = left.ty else {
                            unreachable!()
                        };
                        let sign = *self.rng.pick(&compare[..2]);
                        let a = self.render(&left, usize::from(d > 0));
                        let b = self.interface_expr(wanted, d);
                        return if self.rng.chance(50) {
                            format!("({a} {sign} {b})")
                        } else {
                            format!("({b} {sign} {a})")
                        };
                    }
                }
                let ty = [Ty::Color, this][self.rng.below(2)].clone();
                let sign = *self.rng.pick(&compare[..2]);
                format!("({} {sign} {})", self.exact(&ty, d), self.exact(&ty, d))
            }
            8..12 => {
                let sign = *self.rng.pick(&["AND", "OR", "XOR"]);
                let (a, b) = (self.exact(&this, d), self.exact(&this, d));
                if self.rng.chance(30) {
                    return format!("({a} {sign} {b} {sign} {})", self.exact(&this, d));
                }
                format!("({a} {sign} {b})")
            }
            12 => format!("(NOT {})", self.exact(&this, d)),
            13 => self.chosen(&this, d),
            _ => self.conversion(Side::Elementary(E::Bool), d),
        }
    }

    fn text(&mut self, d: usize) -> String {
        let this = Ty::Text(254);
        let number = |g: &mut Self| {
            let n = g.converting(&Ty::El(E::Dint), d.min(1));
            if g.rng.chance(70) {
                format!("LIMIT(-1, DINT#1 * {n}, 9)")
            } else {
                n
            }
        };
        match self.rng.below(12) {
            0..3 => {
                let count = 2 + self.rng.below(3);
                let values = (0..count).map(|_| self.exact(&this, d)).collect();
                self.standard("CONCAT", values)
            }
            3 => {
                let name = *self.rng.pick(&["LEFT", "RIGHT"]);
                let values = vec![self.exact(&this, d), number(self)];
                self.standard(name, values)
            }
            4 => {
                let name = *self.rng.pick(&["MID", "DELETE"]);
                let values = vec![self.exact(&this, d), number(self), number(self)];
                self.standard(name, values)
            }
            5 => {
                let values = vec![self.exact(&this, d), self.exact(&this, d), number(self)];
                self.standard("INSERT", values)
            }
            6 => {
                let values = vec![
                    self.exact(&this, d),
                    self.exact(&this, d),
                    number(self),
                    number(self),
                ];
                self.standard("REPLACE", values)
            }
            7 | 8 => self.chosen(&this, d),
            _ => self.conversion(Side::Text, d),
        }
    }

    // Calls

    /// A call of a POU, with the instance in front for a block. `None` when a `VAR_IN_OUT` has
    /// no variable.
    fn call(&mut self, i: usize, instance: &str, d: usize) -> Option<String> {
        let Pou {
            name,
            is_block,
            inputs,
            in_outs,
            outputs,
            ..
        } = &self.pous[i];
        let (name, is_block) = (name.clone(), *is_block);
        let lists = [inputs.clone(), in_outs.clone(), outputs.clone()];
        let callee = if is_block { instance } else { &name };
        self.call_with(callee, is_block, lists, d)
    }

    /// The block and those that it extends, from the nearest to the farthest.
    fn bases(&self, block: usize) -> Vec<usize> {
        let base = |block: &usize| self.shapes.get(block).and_then(|shape| shape.base);
        std::iter::successors(Some(block), base).collect()
    }

    /// The nearest version of each method that a block has.
    fn methods_of(&self, block: usize) -> Vec<Method> {
        let mut found: Vec<Method> = Vec::new();
        for block in self.bases(block) {
            for method in self.methods.iter().filter(|m| m.owner == block) {
                if found.iter().all(|f| f.name != method.name) {
                    found.push(method.clone());
                }
            }
        }
        found.retain(|method| method.number < self.below);
        found
    }

    /// A method of any instance or interface that is there, of this one, or of SUPER: one that
    /// is called, and the text in front of its name.
    fn some_method(&mut self, fits: impl Fn(&Method) -> bool) -> Option<(Method, String)> {
        if !self.interfaces.is_empty() && self.rng.chance(40) {
            if let Some(access) = self.accesses(|a| matches!(a.ty, Ty::Interface(_))) {
                let Ty::Interface(iface) = access.ty else {
                    unreachable!()
                };
                let mut all = self.iface_methods(iface);
                all.retain(&fits);
                if !all.is_empty() {
                    let before = self.render(&access, 1) + ".";
                    return Some((self.rng.pick(&all).clone(), before));
                }
            }
        }
        let is_instance = |a: &Access| matches!(a.ty, Ty::Block(_)) && a.in_out;
        let (block, before) = match self.this {
            Some(this) if self.rng.chance(50) => match self.shapes[&this].base {
                Some(base) if self.rng.chance(30) => {
                    (base, self.rng.pick(&["SUPER.", "SUPER^."]).to_string())
                }
                _ => (this, self.rng.pick(&["", "THIS.", "THIS^."]).to_string()),
            },
            _ => {
                let access = self.accesses(|a| is_instance(a) && a.write)?;
                let Ty::Block(block) = access.ty else {
                    return None;
                };
                (block, self.render(&access, 1) + ".")
            }
        };
        let mut all = self.methods_of(block);
        all.retain(|m| fits(m) && !(m.is_abstract && before.starts_with("SUPER")));
        if all.is_empty() {
            return None;
        }
        Some((self.rng.pick(&all).clone(), before))
    }

    /// A call of a method, or a property that is read.
    fn method_call(&mut self, result: Option<&Ty>, d: usize) -> Option<String> {
        let (method, before) = self.some_method(|m| match result {
            Some(ty) => m.result.as_ref() == Some(ty),
            None => !m.is_property,
        })?;
        let callee = before + &method.name;
        if method.is_property {
            return Some(callee);
        }
        let lists = [method.inputs, method.in_outs, method.outputs];
        self.call_with(&callee, false, lists, d)
    }

    fn property_write(&mut self) -> Option<String> {
        let (property, before) = self.some_method(|m| m.is_property)?;
        let d = self.depth();
        let value = self.exact(&property.result?, d);
        Some(format!("{before}{} := {value};", property.name))
    }

    /// Whether an instance or variable fits for a `VAR_IN_OUT` of this type.
    fn is_for(&self, ty: &Ty, wanted: &Ty) -> bool {
        match (ty, wanted) {
            (Ty::Block(block), Ty::Block(wanted)) => self.bases(*block).contains(wanted),
            _ => ty == wanted,
        }
    }

    fn call_with(
        &mut self,
        callee: &str,
        is_block: bool,
        [inputs, in_outs, outputs]: [Vec<(String, Ty)>; 3],
        d: usize,
    ) -> Option<String> {
        let is_named = is_block || self.rng.chance(60);
        let mut arguments = Vec::new();
        for (name, ty) in inputs {
            if is_named && self.rng.chance(20) {
                continue;
            }
            // Sometimes the old input of an instance, maybe of this one.
            let input = Part::Text(format!(".{name}"));
            let fits = |a: &Access| a.ty == ty && a.parts.last() == Some(&input);
            let old = if is_block && self.rng.chance(30) {
                self.accesses(fits)
            } else {
                None
            };
            let value = match (&ty, old) {
                (_, Some(old)) => self.render(&old, d.min(1)),
                (Ty::El(e), _) => self.right(*e, d),
                (Ty::Interface(_), _) => self.converting(&ty, d),
                _ => self.exact(&ty, d),
            };
            arguments.push((name, ":=", value));
        }
        for (name, ty) in in_outs {
            let all = self
                .scope
                .iter()
                .filter(|a| a.in_out && self.is_for(&a.ty, &ty));
            let all: Vec<_> = all.cloned().collect();
            if all.is_empty() {
                return None;
            }
            let access = self.rng.pick(&all).clone();
            arguments.push((name, ":=", self.render(&access, d.min(1))));
        }
        if !is_named {
            let values: Vec<_> = arguments.into_iter().map(|(_, _, value)| value).collect();
            return Some(format!("{callee}({})", values.join(", ")));
        }
        for (name, ty) in outputs {
            if self.rng.chance(40) {
                continue;
            }
            let all: Vec<_> = self
                .scope
                .iter()
                .filter(|a| {
                    a.write
                        && match (&ty, &a.ty) {
                            (Ty::El(from), Ty::El(to)) => from == to || converts(*from, *to),
                            (Ty::Text(_), Ty::Text(_)) => true,
                            (Ty::Interface(from), Ty::Interface(to)) => {
                                self.iface_all(*from).contains(to)
                            }
                            (a, b) => a == b,
                        }
                })
                .cloned()
                .collect();
            if !all.is_empty() {
                let access = self.rng.pick(&all).clone();
                arguments.push((name, "=>", self.render(&access, d.min(2))));
            }
        }
        self.rng.shuffle(&mut arguments);
        let arguments: Vec<_> = arguments
            .into_iter()
            .map(|(name, sign, value)| format!("{name} {sign} {value}"))
            .collect();
        Some(format!("{callee}({})", arguments.join(", ")))
    }

    fn call_standard(&mut self, block: Block, instance: &str, d: usize) -> String {
        let mut arguments = Vec::new();
        for m in block.members().iter().filter(|m| !m.flags.hidden) {
            if self.rng.chance(20) {
                continue;
            }
            let input = Part::Text(format!(".{}", m.name));
            let is_input = |a: &Access| a.ty == Ty::El(m.ty) && a.parts.last() == Some(&input);
            let old = if m.flags.input && self.rng.chance(25) {
                self.accesses(is_input)
            } else {
                None
            };
            if let Some(old) = old {
                arguments.push(format!("{} := {}", m.name, self.render(&old, 1)));
            } else if m.flags.output {
                let fits =
                    |a: &Access| matches!(a.ty, Ty::El(to) if m.ty == to || converts(m.ty, to));
                if let Some(access) = self.accesses(|a| a.write && fits(a)) {
                    arguments.push(format!("{} => {}", m.name, self.render(&access, 1)));
                }
            } else if m.ty == E::Time {
                let short = self
                    .rng
                    .pick(&["T#0s", "T#5ms", "T#10ms", "T#12ms", "T#-1s"])
                    .to_string();
                let value = if self.rng.chance(70) {
                    short
                } else {
                    self.exact(&Ty::El(E::Time), d)
                };
                arguments.push(format!("{} := {value}", m.name));
            } else {
                arguments.push(format!(
                    "{} := {}",
                    m.name,
                    self.converting(&Ty::El(m.ty), d)
                ));
            }
        }
        self.rng.shuffle(&mut arguments);
        format!("{instance}({})", arguments.join(", "))
    }

    // Statements

    fn body(&mut self, least: usize) -> String {
        let count = least + self.rng.below(2);
        (0..count).map(|_| self.statement() + " ").collect()
    }

    fn depth(&mut self) -> usize {
        *self.rng.pick(&[0, 1, 1, 2, 2, 3])
    }

    fn assignment(&mut self) -> String {
        // Every type is as likely as the others.
        let mut types: Vec<Ty> = E::ALL.iter().map(|e| Ty::El(*e)).collect();
        types.extend(larger_types());
        types.extend(larger_types());
        types.extend([E::Real, E::Real, E::Lreal, E::Lreal].map(Ty::El));
        for i in 0..self.interfaces.len() {
            types.push(Ty::Interface(i));
            types.push(Ty::Interface(i));
        }
        let ty = self.rng.pick(&types).clone();
        let Some(to) = self.accesses(|a| a.write && a.ty == ty) else {
            return ";".to_string();
        };
        let d = self.depth();
        let value = match &ty {
            Ty::El(e) if is_number(*e) || is_bits(*e) => self.right(*e, d),
            _ => self.converting(&ty, d),
        };
        format!("{} := {value};", self.render(&to, 2))
    }

    /// `h ?= d;` where `h` and `d` are interface variables.
    fn interface_cast(&mut self) -> Option<String> {
        let to = self.accesses(|a| a.write && matches!(a.ty, Ty::Interface(_)))?;
        let from = self.accesses(|a| matches!(a.ty, Ty::Interface(_)))?;
        Some(format!(
            "{} ?= {};",
            self.render(&to, 1),
            self.render(&from, 1)
        ))
    }

    fn statement(&mut self) -> String {
        let is_deep = self.loops >= 3;
        let bool = Ty::El(E::Bool);
        match self.rng.below(25) {
            0..2 if !self.methods.is_empty() || !self.interfaces.is_empty() => {
                let d = self.depth();
                let call = self.method_call(None, d).map(|call| call + ";");
                call.unwrap_or_else(|| self.assignment())
            }
            2 if !self.methods.is_empty() || !self.interfaces.is_empty() => {
                let text = self.property_write();
                text.unwrap_or_else(|| self.assignment())
            }
            24 if !self.interfaces.is_empty() => {
                self.interface_cast().unwrap_or_else(|| self.assignment())
            }
            0..9 => self.assignment(),
            9 => {
                let d = self.depth();
                let mut text = format!("IF {} THEN {}", self.exact(&bool, d), self.body(1));
                for _ in 0..self.rng.below(3) {
                    text += &format!("ELSIF {} THEN {}", self.exact(&bool, 1), self.body(1));
                }
                if self.rng.chance(50) {
                    text += &format!("ELSE {}", self.body(0));
                }
                text + "END_IF;"
            }
            10 | 11 => self.case(),
            12 if !is_deep => self.for_loop(),
            13 | 14 if !is_deep => self.counted_loop(),
            15..18 => {
                let functions: Vec<_> = (0..self.pous.len())
                    .filter(|i| !self.pous[*i].is_block)
                    .collect();
                if functions.is_empty() {
                    return self.assignment();
                }
                let i = *self.rng.pick(&functions);
                let d = self.depth();
                self.call(i, "", d)
                    .map_or(";".to_string(), |call| call + ";")
            }
            18..21 => {
                let Some(access) =
                    self.accesses(|a| matches!(a.ty, Ty::Block(_) | Ty::Std(_)) && a.write)
                else {
                    return self.assignment();
                };
                let instance = self.render(&access, 2);
                let d = self.depth();
                match access.ty {
                    Ty::Block(i) => self
                        .call(i, &instance, d)
                        .map_or(";".to_string(), |call| call + ";"),
                    Ty::Std(block) => self.call_standard(block, &instance, d) + ";",
                    _ => ";".to_string(),
                }
            }
            21 => {
                // A standard function as a statement.
                let ty = self
                    .rng
                    .pick(&[
                        Ty::El(E::Int),
                        Ty::El(E::Lreal),
                        Ty::Text(254),
                        Ty::Color,
                        bool,
                    ])
                    .clone();
                let value = self.exact(&ty, 2);
                self.standard("MOVE", vec![value]) + ";"
            }
            22 if self.loops > 0 => {
                let word = *self.rng.pick(&["EXIT", "CONTINUE"]);
                format!("IF {} THEN {word}; END_IF;", self.exact(&bool, 1))
            }
            22 | 23 if !self.is_program || self.rng.chance(20) => {
                format!("IF {} THEN RETURN; END_IF;", self.exact(&bool, 1))
            }
            _ => self.assignment(),
        }
    }

    fn case(&mut self) -> String {
        let mut types: Vec<_> = E::ALL
            .iter()
            .filter(|e| is_integer(**e) || is_bits(**e))
            .map(|e| Ty::El(*e))
            .collect();
        types.push(Ty::Color);
        let ty = self.rng.pick(&types).clone();
        let d = self.depth();
        let mut selector = self.exact(&ty, d);
        let mut labels: Vec<String> = Vec::new();
        if let Ty::El(e) = ty {
            if self.rng.chance(80) {
                selector = match is_bits(e) {
                    true => format!("{selector} AND 16#0F"),
                    false => format!("LIMIT(0, {selector}, 12)"),
                };
            }
            // Single values and ranges, one behind the other.
            let mut next = self.rng.below(3);
            while next < 14 {
                let last = next + self.rng.below(4);
                labels.push(if last > next {
                    format!("{next}..{last}")
                } else {
                    next.to_string()
                });
                next = last + 1 + self.rng.below(3);
            }
            let (_, high) = plc_lang::literal::range(e).expect("a range");
            labels.push(high.to_string());
        } else {
            // `Usual` is the start value of the type, which is green.
            let green = ["Color#Green", "Usual", "Same"][self.rng.below(3)];
            let labels_of = ["Color#Red", green, "Color#Blue"];
            labels.extend(labels_of.map(str::to_string));
            if self.rng.chance(50) {
                labels.push("Dark".to_string());
            }
        }
        self.rng.shuffle(&mut labels);
        let mut text = format!("CASE {selector} OF ");
        while !labels.is_empty() {
            let count = (1 + self.rng.below(3)).min(labels.len());
            let some: Vec<_> = labels.drain(..count).collect();
            text += &format!("{}: {}", some.join(", "), self.body(1));
        }
        if self.rng.chance(60) {
            text += &format!("ELSE {}", self.body(1));
        }
        text + "END_CASE;"
    }

    fn for_loop(&mut self) -> String {
        let level = self.loops;
        // The type of the variable follows from its number, see `loop_variables`.
        let choice = self.rng.below(LOOP_TYPES.len());
        let ty = LOOP_TYPES[choice];
        let variable = format!("i{level}_{}", ty.name());
        let (low, high) = plc_lang::literal::range(ty).expect("a range");
        let limited = |g: &mut Self| format!("LIMIT(0, {}, 4)", g.converting(&Ty::El(ty), 1));
        let head = match self.rng.below(8) {
            0 => format!("{} TO {high}", high - self.rng.below(3) as i128),
            1 => format!("{} TO {low} BY -1", low + self.rng.below(3) as i128),
            2 => format!("{} TO {high} BY 100", high - 150.min(high - low)),
            3 => format!(
                "{} TO {} BY LIMIT(-2, LINT#1 * {}, 2)",
                limited(self),
                limited(self),
                self.converting(&Ty::El(E::Lint), 1)
            ),
            4 => format!(
                "{} TO {} BY {}",
                limited(self),
                limited(self),
                self.rng.pick(&["2", "-1", "3"])
            ),
            _ => format!("{} TO {}", limited(self), limited(self)),
        };
        self.loops += 1;
        let body = self.body(1);
        self.loops -= 1;
        format!("FOR {variable} := {head} DO {body}END_FOR;")
    }

    /// `WHILE` or `REPEAT`, at most a few passes.
    fn counted_loop(&mut self) -> String {
        let k = format!("k{}", self.loops);
        let last = 1 + self.rng.below(4);
        let condition = self.exact(&Ty::El(E::Bool), 1);
        self.loops += 1;
        let body = self.body(1);
        self.loops -= 1;
        if self.rng.chance(50) {
            let both = if self.rng.chance(50) {
                format!("{k} < {last}")
            } else {
                format!("({k} < {last} AND {condition})")
            };
            format!("{k} := 0; WHILE {both} DO {k} := {k} + 1; {body}END_WHILE;")
        } else {
            format!("{k} := 0; REPEAT {k} := {k} + 1; {body}UNTIL {k} >= {last} OR {condition} END_REPEAT;")
        }
    }

    // Declarations

    /// A start value, or nothing.
    fn start(&mut self, ty: &Ty) -> String {
        // An alarm needs its text.
        if *ty != Ty::Std(Block::Alarm) && self.rng.chance(40) {
            return String::new();
        }
        match self.start_value(ty) {
            Some(value) => format!(" := {value}"),
            None => String::new(),
        }
    }

    fn start_value(&mut self, ty: &Ty) -> Option<String> {
        Some(match ty {
            Ty::El(_) | Ty::Text(_) | Ty::Color | Ty::Interface(_) => self.literal(ty),
            Ty::Small => format!("(b := TRUE, a := {})", self.small(E::Int)),
            Ty::Big => format!(
                "(m := [2(7)], s := (c := 1.5), e := {})",
                self.literal(&Ty::Color)
            ),
            Ty::Array(bounds, element) => {
                let count: i32 = bounds.iter().map(|(low, high)| high - low + 1).product();
                let first = self.start_value(element)?;
                let more = self.start_value(element)?;
                let list = [
                    format!("[{first}, {more}]"),
                    format!("[{count}({first})]"),
                    format!("[{first}]"),
                ];
                self.rng.pick(&list).clone()
            }
            Ty::Std(Block::Ton) => "(PT := T#7ms)".to_string(),
            Ty::Std(Block::Alarm) => {
                let all = [
                    "Text := 'It is $'on$''",
                    "Class := AlarmClass#Warning",
                    "Class := AlarmClass.Error",
                    "NeedsAck := TRUE",
                    "NeedsAck := Cn3 > 5",
                    "Delay := T#7ms",
                    "Signal := TRUE",
                ];
                // One of each kind, and any order.
                let class = self.rng.below(3);
                let needs_ack = self.rng.below(3);
                let mut parts = vec![all[0]];
                parts.extend((class > 0).then(|| all[class]));
                parts.extend((needs_ack > 0).then(|| all[2 + needs_ack]));
                parts.extend(all[5..].iter().filter(|_| self.rng.chance(30)));
                self.rng.shuffle(&mut parts);
                format!("({})", parts.join(", "))
            }
            _ => return None,
        })
    }

    fn declare(
        &mut self,
        section: &mut Section,
        name: &str,
        ty: &Ty,
        (write, in_out): (bool, bool),
    ) {
        let start = self.start(ty);
        section.text += &format!("    {name} : {}{start};\n", self.name(ty));
        self.add(name, ty, write, in_out);
    }

    /// Variables for loops. Only the loops change them.
    fn loop_variables(&mut self) -> String {
        let mut text = String::new();
        for level in 0..3 {
            text += &format!("    k{level} : DINT;\n");
            self.add(&format!("k{level}"), &Ty::El(E::Dint), false, false);
            for ty in LOOP_TYPES {
                let name = format!("i{level}_{}", ty.name());
                text += &format!("    {name} : {};\n", ty.name());
                self.add(&name, &Ty::El(ty), false, false);
            }
        }
        text
    }

    fn random_type(&mut self) -> Ty {
        if !self.interfaces.is_empty() && self.rng.chance(12) {
            return Ty::Interface(self.rng.below(self.interfaces.len()));
        }
        if self.rng.chance(60) {
            Ty::El(*self.rng.pick(E::ALL))
        } else {
            self.rng.pick(&larger_types()).clone()
        }
    }

    /// Declares `INTERFACE`s at the start of the program.
    fn make_interfaces(&mut self) -> String {
        let mut text = String::new();
        for id in 0..3 {
            let name = format!("Iface{id}");
            let extends = match id {
                0 => Vec::new(),
                1 if self.rng.chance(60) => vec![0],
                1 => Vec::new(),
                _ => match self.rng.below(3) {
                    0 => vec![1],
                    1 => vec![0, 1],
                    _ => vec![0],
                },
            };
            let mut iface_methods = Vec::new();
            let count = if id == 0 { 2 } else { 1 + self.rng.below(2) };
            for slot in 0..count {
                let number = self.next_method;
                self.next_method += 1;
                let is_property = slot == 1 || (id > 0 && self.rng.chance(40));
                let mut method = Method {
                    owner: usize::MAX,
                    number,
                    name: format!("{}{number}", if is_property { "IProp" } else { "IMeth" }),
                    is_property,
                    is_abstract: false,
                    result: (is_property || self.rng.chance(70)).then(|| self.random_type()),
                    inputs: Vec::new(),
                    in_outs: Vec::new(),
                    outputs: Vec::new(),
                    head: String::new(),
                };
                if !is_property {
                    method.inputs = self.parameters("iin", 2);
                    method.in_outs = self.parameters("iio", 1);
                    method.outputs = self.parameters("iout", 1);
                    let mut head = String::new();
                    for (word, list) in [
                        ("INPUT", &method.inputs),
                        ("OUTPUT", &method.outputs),
                        ("IN_OUT", &method.in_outs),
                    ] {
                        if !list.is_empty() {
                            head += &format!("VAR_{word}\n");
                            for (pname, pty) in list {
                                head += &format!("    {pname} : {};\n", self.name(pty));
                            }
                            head += "END_VAR\n";
                        }
                    }
                    method.head = head;
                }
                iface_methods.push(method);
            }
            let ext_str = if extends.is_empty() {
                String::new()
            } else {
                let names: Vec<_> = extends
                    .iter()
                    .map(|&e| self.interfaces[e].name.clone())
                    .collect();
                format!(" EXTENDS {}", names.join(", "))
            };
            text += &format!("INTERFACE {name}{ext_str}\n");
            for m in &iface_methods {
                let result = m
                    .result
                    .as_ref()
                    .map(|ty| format!(" : {}", self.name(ty)))
                    .unwrap_or_default();
                if m.is_property {
                    text += &format!(
                        "PROPERTY {}{result}\nGET\nEND_GET\nSET\nEND_SET\nEND_PROPERTY\n",
                        m.name
                    );
                } else {
                    text += &format!("METHOD {}{result}\n{}END_METHOD\n", m.name, m.head);
                }
            }
            text += "END_INTERFACE\n";
            self.interfaces.push(Interface {
                name,
                extends,
                methods: iface_methods,
            });
        }
        text
    }

    fn parameters(&mut self, prefix: &str, most: usize) -> Vec<(String, Ty)> {
        let count = self.rng.below(most + 1);
        (0..count)
            .map(|i| (format!("{prefix}{i}"), self.random_type()))
            .collect()
    }

    /// Adds a FUNCTION with a result of type `i` that gives back its input and changes the
    /// global variable of this type, some others and a timer. What is read too late, or written
    /// too early, is different then.
    fn change(&mut self, i: usize, types: &[Ty]) -> String {
        let ty = self.name(&types[i]);
        let mut text = format!(
            "FUNCTION Change{i} : {ty}\nVAR_INPUT\n    in0 : {ty};\nEND_VAR\nVAR_OUTPUT\n    out0 : {ty};\nEND_VAR\n    out0 := g{i};\n    g{i} := in0;\n    Change{i} := in0;\n    gt(IN := NOT gt.IN, PT := gt.PT + T#1ms);\n"
        );
        if i == 0 && !self.interfaces.is_empty() && self.rng.chance(50) {
            text += "    gi0 := NULL;\n";
        }
        // A string and a structure always, and two more.
        let first = Ty::Text(5);
        let texts = types.iter().position(|ty| *ty == first).unwrap_or(0);
        let small = types.iter().position(|ty| *ty == Ty::Small).unwrap_or(0);
        let mut others = vec![texts + self.rng.below(3), small];
        others.extend((0..2).map(|_| self.rng.below(types.len())));
        for other in others {
            let value = match &types[other] {
                Ty::El(E::Bool) => format!("NOT g{other}"),
                Ty::El(E::Time) => format!("g{other} + T#1ms"),
                Ty::El(e) if is_bits(*e) => format!("NOT g{other}"),
                Ty::El(_) => format!("g{other} + 1"),
                Ty::Text(_) => format!("CONCAT('+', g{other})"),
                Ty::Color => format!("SEL(g{other} = Color#Red, Color#Red, Color#Blue)"),
                Ty::Small => {
                    text += &format!("    g{other}.a := g{other}.a + 1;\n");
                    continue;
                }
                Ty::Big => {
                    text += &format!("    g{other}.t := 'new'; g{other}.s.a := 77;\n");
                    continue;
                }
                _ => continue,
            };
            text += &format!("    g{other} := {value};\n");
        }
        self.pous.push(Pou {
            name: format!("Change{i}"),
            is_block: false,
            result: Some(types[i].clone()),
            inputs: vec![("in0".to_string(), types[i].clone())],
            in_outs: Vec::new(),
            outputs: vec![("out0".to_string(), types[i].clone())],
        });
        text + "END_FUNCTION\n"
    }

    /// Adds a FUNCTION or FUNCTION_BLOCK, which can call those before it.
    fn pou(&mut self, i: usize) -> String {
        let is_block = self.rng.chance(45);
        let globals = self.scope.len();
        let result = (!is_block && self.rng.chance(90)).then(|| self.random_type());
        let name = format!("{}{i}", if is_block { "Block" } else { "Func" });
        let earlier: Vec<_> = (0..i).filter(|i| self.pous[*i].is_block).collect();
        let base = (is_block && !earlier.is_empty() && self.rng.chance(65))
            .then(|| *self.rng.pick(&earlier));
        let mut implements = Vec::new();
        if is_block && !self.interfaces.is_empty() && self.rng.chance(75) {
            let already = base.map_or(Vec::new(), |b| self.block_implements(b));
            let choices: Vec<_> = (0..self.interfaces.len())
                .filter(|id| !already.contains(id))
                .collect();
            if !choices.is_empty() {
                let first = *self.rng.pick(&choices);
                implements.push(first);
                if choices.len() > 1 && self.rng.chance(35) {
                    let second = *self.rng.pick(&choices);
                    if second != first
                        && !self.iface_all(first).contains(&second)
                        && !self.iface_all(second).contains(&first)
                    {
                        implements.push(second);
                    }
                }
            }
        }
        let shape = Shape {
            base,
            implements: implements.clone(),
            is_abstract: is_block && self.rng.chance(20),
            members: base.map_or(Vec::new(), |base| self.shapes[&base].members.clone()),
        };
        if is_block {
            self.shapes.insert(i, shape.clone());
        }
        // All blocks of a row have other names.
        let own = if base.is_some() {
            format!("{i}_")
        } else {
            String::new()
        };
        let mut pou = Pou {
            name: name.clone(),
            is_block,
            result: result.clone(),
            inputs: self.parameters(&format!("in{own}"), 4),
            // With more VAR_IN_OUT than the base, its body couldn't be called (R-17.5.2).
            in_outs: if base.is_some() {
                Vec::new()
            } else {
                let mut all = self.parameters("io", 2);
                if self.rng.chance(40) {
                    let mut blocks: Vec<_> = (0..i)
                        .filter(|i| self.pous[*i].is_block)
                        .map(Ty::Block)
                        .collect();
                    blocks.push(Ty::Std(Block::Ton));
                    all.push(("iob".to_string(), self.rng.pick(&blocks).clone()));
                }
                all
            },
            outputs: self.parameters(&format!("out{own}"), 3),
        };
        let start = self.scope.len();
        let mut text = Section {
            text: String::new(),
        };
        for (head, list, rights) in [
            ("VAR_INPUT", &pou.inputs, (false, false)),
            ("VAR_OUTPUT", &pou.outputs, (true, true)),
        ] {
            text.text += &format!("{head}\n");
            for (name, ty) in list {
                self.declare(&mut text, name, ty, rights);
            }
            text.text += "END_VAR\n";
        }
        text.text += "VAR_IN_OUT\n";
        for (name, ty) in &pou.in_outs {
            text.text += &format!("    {name} : {};\n", self.name(ty));
            self.add(name, ty, true, true);
        }
        text.text += "END_VAR\nVAR\n";
        for n in 0..2 {
            let ty = self.random_type();
            self.declare(&mut text, &format!("v{own}{n}"), &ty, (true, true));
        }
        if is_block {
            let mut blocks: Vec<_> = (0..i)
                .filter(|i| self.pous[*i].is_block && !self.shapes[i].is_abstract)
                .map(Ty::Block)
                .collect();
            blocks.push(Ty::Std(*self.rng.pick(Block::ALL)));
            let ty = self.rng.pick(&blocks).clone();
            self.declare(&mut text, &format!("inner{own}"), &ty, (true, true));
            text.text += "END_VAR\nVAR CONSTANT\n";
            let ty = array(&[(0, 2)], Ty::El(E::Int));
            text.text += &format!("    fix{own} : {} := [3, -{i}, 1];\n", self.name(&ty));
            self.add(&format!("fix{own}"), &ty, false, false);
        }
        if let Some(base) = base {
            // The parameters and variables of the base are also those of this block.
            let of = &self.pous[base];
            pou.inputs = [of.inputs.clone(), pou.inputs].concat();
            pou.outputs = [of.outputs.clone(), pou.outputs].concat();
            pou.in_outs = of.in_outs.clone();
            for (name, ty) in pou.in_outs.clone() {
                self.add(&name, &ty, true, true);
            }
            let inherited = shape.members.iter().cloned();
            self.scope.splice(start..start, inherited);
        }
        let in_outs: Vec<String> = pou.in_outs.iter().map(|(name, _)| name.clone()).collect();
        let is_in_out = |a: &Access| {
            let Part::Text(name) = &a.parts[0] else {
                return false;
            };
            in_outs.contains(name)
        };
        let members_end = self.scope.len() - globals;
        text.text += "END_VAR\nVAR_TEMP\n";
        for n in 0..2 {
            let ty = self.random_type();
            self.declare(&mut text, &format!("tmp{n}"), &ty, (true, true));
        }
        text.text += &self.loop_variables();
        text.text += "END_VAR\n";
        if let Some(ty) = &result {
            self.add(&name, ty, true, true);
        }
        if is_block {
            let of_body = self.scope.split_off(globals);
            let members = of_body[..members_end]
                .iter()
                .filter(|a| !is_in_out(a))
                .cloned();
            self.shapes.get_mut(&i).expect("this block").members = members.collect();
            self.this = Some(i);
            text.text += &self.methods_for(i);
            self.scope.extend(of_body);
            if base.is_some() && self.rng.chance(70) {
                text.text += "    SUPER();\n";
            }
        }
        let count = 2 + self.rng.below(4);
        for _ in 0..count {
            text.text += &format!("    {}\n", self.statement());
        }
        self.this = None;
        self.scope.truncate(globals);
        self.pous.push(pou);
        let (word, of) = match (is_block, result) {
            (true, _) => ("FUNCTION_BLOCK", String::new()),
            (false, Some(ty)) => ("FUNCTION", format!(" : {}", self.name(&ty))),
            (false, None) => ("FUNCTION", String::new()),
        };
        let extends = base.map_or(String::new(), |base| {
            format!(" EXTENDS {}", self.pous[base].name)
        });
        let impl_str = if implements.is_empty() {
            String::new()
        } else {
            let names: Vec<_> = implements
                .iter()
                .map(|&id| self.interfaces[id].name.clone())
                .collect();
            format!(" IMPLEMENTS {}", names.join(", "))
        };
        let is_abstract = if shape.is_abstract { "ABSTRACT " } else { "" };
        format!(
            "{word} {is_abstract}{name}{extends}{impl_str}{of}\n{}END_{word}\n",
            text.text
        )
    }

    /// Other versions of what block `i` has from its base, and some new ones.
    fn methods_for(&mut self, i: usize) -> String {
        let is_abstract = self.shapes[&i].is_abstract;
        let mut text = String::new();
        for old in self.methods_of(i) {
            let must = old.is_abstract && !is_abstract;
            if must || self.rng.chance(45) {
                let new = Method {
                    owner: i,
                    is_abstract: false,
                    ..old
                };
                text += &self.method(new, "OVERRIDE ");
            }
        }
        // Implement any interface methods/properties not yet inherited from a base block.
        self.below = usize::MAX;
        let required_ifaces = self.block_implements(i);
        let mut required_methods: Vec<Method> = Vec::new();
        for iface in required_ifaces {
            for m in &self.interfaces[iface].methods {
                if required_methods.iter().all(|r| r.name != m.name) {
                    required_methods.push(m.clone());
                }
            }
        }
        let existing: Vec<String> = self.methods_of(i).into_iter().map(|m| m.name).collect();
        for req in required_methods {
            if existing.iter().any(|n| n == &req.name) {
                continue;
            }
            if !is_abstract || self.rng.chance(50) {
                let new = Method {
                    owner: i,
                    is_abstract: false,
                    ..req
                };
                text += &self.method(new, "");
            }
        }
        for _ in 0..self.rng.below(3) {
            let number = self.next_method;
            self.next_method += 1;
            let is_property = self.rng.chance(35);
            let mut method = Method {
                owner: i,
                number,
                name: format!("{}{number}", if is_property { "Prop" } else { "Meth" }),
                is_property,
                is_abstract: is_abstract && self.rng.chance(50),
                result: (is_property || self.rng.chance(70)).then(|| self.random_type()),
                inputs: Vec::new(),
                in_outs: Vec::new(),
                outputs: Vec::new(),
                head: String::new(),
            };
            if !is_property {
                method.inputs = self.parameters("min", 3);
                method.in_outs = self.parameters("mio", 2);
                let blocks: Vec<_> = (0..i).filter(|i| self.pous[*i].is_block).collect();
                if !blocks.is_empty() && self.rng.chance(35) {
                    let block = Ty::Block(*self.rng.pick(&blocks));
                    method.in_outs.push(("mob".to_string(), block));
                }
                method.outputs = self.parameters("mout", 2);
                let from = self.scope.len();
                let mut head = Section {
                    text: String::new(),
                };
                for (word, list) in [("INPUT", &method.inputs), ("OUTPUT", &method.outputs)] {
                    head.text += &format!("VAR_{word}\n");
                    for (name, ty) in list {
                        self.declare(&mut head, name, ty, (false, false));
                    }
                    head.text += "END_VAR\n";
                }
                head.text += "VAR_IN_OUT\n";
                for (name, ty) in &method.in_outs {
                    head.text += &format!("    {name} : {};\n", self.name(ty));
                }
                method.head = head.text + "END_VAR\n";
                self.scope.truncate(from);
            }
            text += &self.method(method, "");
        }
        self.below = usize::MAX;
        text
    }

    /// The text of one version. It can be called from now on.
    fn method(&mut self, method: Method, word: &str) -> String {
        self.below = method.number;
        let Method { name, head, .. } = &method;
        let word = match method.is_abstract {
            true => format!("{word}ABSTRACT "),
            false => word.to_string(),
        };
        let result = method
            .result
            .as_ref()
            .map(|ty| format!(" : {}", self.name(ty)));
        let result = result.unwrap_or_default();
        let text = if method.is_property {
            let (get, set) = match method.is_abstract {
                true => (String::new(), String::new()),
                false => (
                    self.method_body(&method, (true, true)),
                    self.method_body(&method, (false, false)),
                ),
            };
            format!("PROPERTY {word}{name}{result}\nGET\n{get}END_GET\nSET\n{set}END_SET\nEND_PROPERTY\n")
        } else {
            let body = match method.is_abstract {
                true => String::new(),
                false => self.method_body(&method, (true, true)),
            };
            format!("METHOD {word}{name}{result}\n{head}{body}END_METHOD\n")
        };
        self.methods.push(method);
        text
    }

    /// `rights` are those of the variable with the name of the method.
    fn method_body(&mut self, method: &Method, rights: (bool, bool)) -> String {
        let from = self.scope.len();
        let i = method.owner;
        for mut access in self.shapes[&i].members.clone() {
            if let (Part::Text(name), true) = (&mut access.parts[0], self.rng.chance(30)) {
                *name = format!("THIS.{name}");
            }
            self.scope.push(access);
        }
        self.scope.push(Access {
            parts: vec![Part::Text("THIS".to_string())],
            ty: Ty::Block(i),
            write: false,
            in_out: true,
        });
        for (name, ty) in &method.inputs {
            self.add(name, ty, false, false);
        }
        for (name, ty) in method.in_outs.iter().chain(&method.outputs) {
            self.add(name, ty, true, true);
        }
        if let Some(ty) = &method.result {
            self.add(&method.name, ty, rights.0, rights.1);
        }
        let mut text = Section {
            text: "VAR\n".to_string(),
        };
        let ty = self.random_type();
        self.declare(&mut text, "mv", &ty, (true, true));
        text.text += "END_VAR\nVAR_TEMP\n";
        text.text += &self.loop_variables();
        text.text += "END_VAR\n";
        for _ in 0..1 + self.rng.below(3) {
            text.text += &format!("    {}\n", self.statement());
        }
        self.scope.truncate(from);
        text.text
    }
}

/// The types of the variables of a FOR.
const LOOP_TYPES: [E; 8] = [
    E::Sint,
    E::Usint,
    E::Int,
    E::Uint,
    E::Dint,
    E::Udint,
    E::Lint,
    E::Ulint,
];

pub fn program(rng: &mut Rng) -> Program {
    let mut g = Gen {
        rng,
        interfaces: Vec::new(),
        pous: Vec::new(),
        scope: Vec::new(),
        shapes: HashMap::new(),
        methods: Vec::new(),
        next_method: 0,
        this: None,
        below: usize::MAX,
        loops: 0,
        is_program: false,
    };
    let ifaces_text = g.make_interfaces();
    let mut globals = Section {
        text: format!("{TYPES}{ifaces_text}VAR_GLOBAL\n"),
    };
    let mut types: Vec<Ty> = E::ALL.iter().map(|e| Ty::El(*e)).collect();
    types.extend(larger_types());
    for (i, ty) in types.iter().enumerate() {
        g.declare(&mut globals, &format!("g{i}"), ty, (true, true));
    }
    for id in 0..g.interfaces.len() {
        g.declare(
            &mut globals,
            &format!("gi{id}"),
            &Ty::Interface(id),
            (true, true),
        );
    }
    g.declare(
        &mut globals,
        "gis0",
        &array(&[(0, 2)], Ty::Interface(0)),
        (true, true),
    );
    g.declare(&mut globals, "gt", &Ty::Std(Block::Ton), (true, true));
    globals.text +=
        "    gq AT %QW2 : WORD;\n    gb AT %QX4.3 : BOOL;\n    gr AT %QD64 : REAL;\nEND_VAR\n";
    g.add("gq", &Ty::El(E::Word), true, true);
    g.add("gb", &Ty::El(E::Bool), true, false);
    g.add("gr", &Ty::El(E::Real), true, true);
    globals.text += "VAR_GLOBAL CONSTANT\n    c1 : Big := (t := 'const', m := [3(9)]);\n    c2 : ARRAY[0..2] OF INT := [5, -6, 7];\n    c3 : STRING[20] := 'constant';\n    c4 : INT := 12;\nEND_VAR\n";
    g.add("c1", &Ty::Big, false, false);
    g.add("c2", &array(&[(0, 2)], Ty::El(E::Int)), false, false);
    g.add("c3", &Ty::Text(20), false, false);
    for name in ["Usual", "Same", "Dark"] {
        g.add(name, &Ty::Color, false, false);
    }
    for (name, ty, write) in [
        ("%IX0.3", E::Bool, false),
        ("%IB1", E::Byte, false),
        ("%IW2", E::Word, false),
        ("%ID80", E::Dword, false),
        ("%QX0.5", E::Bool, true),
        ("%QB1", E::Byte, true),
        ("%QW66", E::Word, true),
        ("%QD4", E::Dword, true),
    ] {
        g.add(name, &Ty::El(ty), write, write && ty != E::Bool);
    }

    let mut text = globals.text;
    for i in 0..types.len() {
        text += &g.change(i, &types);
    }
    let first = g.pous.len();
    let count = 3 + g.rng.below(4);
    for i in first..first + count {
        text += &g.pou(i);
    }

    g.is_program = true;
    let mut main = Section {
        text: "PROGRAM Main\nVAR\n    Step : INT;\n".to_string(),
    };
    for (i, ty) in types.iter().enumerate() {
        if g.rng.chance(40) {
            g.declare(&mut main, &format!("v{i}"), ty, (true, true));
        }
    }
    for block in Block::ALL {
        g.declare(
            &mut main,
            &format!("std_{}", block.name()),
            &Ty::Std(*block),
            (true, true),
        );
    }
    g.declare(
        &mut main,
        "timers",
        &array(&[(1, 3)], Ty::Std(Block::Ton)),
        (true, true),
    );
    let blocks = (0..g.pous.len()).filter(|i| g.pous[*i].is_block);
    let blocks: Vec<_> = blocks.filter(|i| !g.shapes[i].is_abstract).collect();
    for &i in &blocks {
        g.declare(&mut main, &format!("fb{i}"), &Ty::Block(i), (true, true));
        g.declare(
            &mut main,
            &format!("fbs{i}"),
            &array(&[(0, 1), (3, 4)], Ty::Block(i)),
            (true, true),
        );
    }
    for id in 0..g.interfaces.len() {
        let impls: Vec<_> = blocks
            .iter()
            .copied()
            .filter(|&b| g.block_implements(b).contains(&id))
            .collect();
        let start = if !impls.is_empty() && g.rng.chance(70) {
            let b = *g.rng.pick(&impls);
            if g.rng.chance(50) {
                format!(" := fb{b}")
            } else {
                format!(" := fbs{b}[0, 3]")
            }
        } else if g.rng.chance(50) {
            " := NULL".to_string()
        } else {
            String::new()
        };
        let iname = g.interfaces[id].name.clone();
        main.text += &format!("    d{id} : {iname}{start};\n");
        g.add(&format!("d{id}"), &Ty::Interface(id), true, true);
        if id == 0 {
            let arr_start = if !impls.is_empty() && g.rng.chance(70) {
                let b = *g.rng.pick(&impls);
                format!(" := [fb{b}, NULL, fbs{b}[0, 3]]")
            } else {
                String::new()
            };
            main.text += &format!("    ds0 : ARRAY[0..2] OF {iname}{arr_start};\n");
            g.add("ds0", &array(&[(0, 2)], Ty::Interface(0)), true, true);
        }
    }
    main.text += "    level AT %IW64 : INT;\n    pos AT %ID84 : DINT;\n    ok AT %IX1.7 : BOOL;\n    out AT %QB2 : USINT;\nEND_VAR\nVAR_TEMP\n";
    g.add("level", &Ty::El(E::Int), false, false);
    g.add("pos", &Ty::El(E::Dint), false, false);
    g.add("ok", &Ty::El(E::Bool), false, false);
    g.add("out", &Ty::El(E::Usint), true, true);
    for n in 0..3 {
        let ty = g.random_type();
        g.declare(&mut main, &format!("tmp{n}"), &ty, (true, true));
    }
    main.text += &g.loop_variables();
    main.text += "END_VAR\n";
    let statements: Vec<_> = (0..12).map(|_| g.statement()).collect();
    for (i, statement) in statements.iter().enumerate() {
        main.text += &format!(
            "    IF Step = 0 OR Step = {} THEN\n    {statement}\n    END_IF;\n",
            i + 1
        );
    }
    // They can stand anywhere.
    let numbers = numbers(g.rng);
    text = match g.rng.chance(50) {
        true => numbers + &text,
        false => text + &numbers,
    };
    Program {
        text: text + &main.text + "END_PROGRAM\n",
        statements,
    }
}
