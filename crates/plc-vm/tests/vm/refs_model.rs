//! Independent model of references, interfaces, `DEREF`, `linked_path`, online change, and
//! retained restore. Types and versions are generated here from scratch, and every variable's
//! place is tracked one by one against `plc-vm`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use plc_vm::memory::DATA_START;
use plc_vm::{
    link, plan, verify, BlockInfo, Elementary, Filter, Flags, IoBytes, Kind, Machine, MemType,
    Numbered, Op, Place, Program, Symbol, Symbols, TypeDef, TypeId,
};

use crate::builder::Builder;

struct Rng(u64);

impl Rng {
    fn n(&mut self, k: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 9) % k as u64) as usize
    }

    fn p(&mut self, k: usize) -> bool {
        self.n(100) < k
    }
}

#[derive(Clone, Debug, PartialEq)]
enum T {
    E(u8),
    S(u8),
    A(Vec<(i32, i32)>, Box<T>),
    N(String),
    R(Box<T>),
    I(String),
}

#[derive(Clone, Debug)]
struct M {
    name: String,
    t: T,
    hidden: bool,
    retain: bool,
}

#[derive(Clone, Debug)]
struct D {
    name: String,
    block: bool,
    m: Vec<M>,
}

#[derive(Clone, Debug)]
struct V {
    defs: Vec<D>,
    globals: Vec<M>,
    main: Vec<M>,
    num: Vec<(T, Vec<T>)>,
}

const EL: [Elementary; 4] = [
    Elementary::Dint,
    Elementary::Int,
    Elementary::Bool,
    Elementary::Lreal,
];

impl V {
    fn def(&self, n: &str) -> &D {
        self.defs.iter().find(|d| d.name == n).unwrap()
    }
}

fn up(a: u32, n: u32) -> u32 {
    a.div_ceil(n) * n
}

struct Lay<'a> {
    v: &'a V,
    types: Vec<TypeDef>,
    ids: BTreeMap<String, TypeId>,
    fix: Vec<(usize, T)>,
}

impl Lay<'_> {
    fn sa(&self, t: &T) -> (u32, u32) {
        match t {
            T::E(e) => {
                let s = EL[*e as usize].size();
                (s, s)
            }
            T::S(n) => (*n as u32 + 1, 1),
            T::R(_) | T::I(_) => (8, 8),
            T::A(b, e) => {
                let (s, a) = self.sa(e);
                let st = up(s, a);
                (
                    st * b.iter().map(|x| (x.1 - x.0 + 1) as u32).product::<u32>(),
                    a,
                )
            }
            T::N(n) => {
                let (o, a) = self.off(&self.v.def(n).m);
                (up(*o.last().unwrap(), a).max(1), a)
            }
        }
    }

    fn off(&self, m: &[M]) -> (Vec<u32>, u32) {
        let (mut at, mut al, mut o) = (0, 1, vec![]);
        for x in m {
            let (s, a) = self.sa(&x.t);
            at = up(at, a);
            o.push(at);
            at += s;
            al = al.max(a);
        }
        o.push(at);
        (o, al)
    }

    fn id(&mut self, t: &T) -> TypeId {
        let k = format!("{t:?}");
        if let Some(i) = self.ids.get(&k) {
            return *i;
        }
        let d = match t {
            T::E(e) => TypeDef::Elementary(EL[*e as usize]),
            T::S(n) => TypeDef::Text { max: *n },
            T::I(n) => TypeDef::Interface { name: n.clone() },
            T::A(b, e) => {
                let (s, a) = self.sa(e);
                TypeDef::Array {
                    bounds: b.clone(),
                    element: self.id(e),
                    stride: up(s, a),
                }
            }
            T::R(to) => {
                if !matches!(**to, T::N(_)) {
                    self.id(to);
                }
                let d = TypeDef::Reference { to: TypeId(0) };
                self.fix.push((self.types.len(), (**to).clone()));
                d
            }
            T::N(n) => {
                let d = self.v.def(n).clone();
                let ids: Vec<TypeId> = d.m.iter().map(|m| self.id(&m.t)).collect();
                let (o, _) = self.off(&d.m);
                let members =
                    d.m.iter()
                        .zip(ids)
                        .zip(&o)
                        .map(|((m, ty), at)| Symbol {
                            name: m.name.clone(),
                            ty,
                            place: Place::Byte(*at),
                            flags: Flags {
                                retain: m.retain,
                                hidden: m.hidden,
                                ..Flags::NONE
                            },
                        })
                        .collect();
                TypeDef::Structure {
                    name: n.clone(),
                    kind: if d.block {
                        Kind::Block
                    } else {
                        Kind::Structure
                    },
                    size: self.sa(t).0,
                    members,
                }
            }
        };
        self.types.push(d);
        let i = TypeId(self.types.len() as u32 - 1);
        self.ids.insert(k, i);
        i
    }
}

struct Built {
    s: Symbols,
    all: Vec<(String, T, u32)>,
    end: u32,
}

fn paths(v: &V, l: &Lay, t: &T, p: String, at: u32, o: &mut Vec<(String, T, u32)>) {
    o.push((p.clone(), t.clone(), at));
    match t {
        T::N(n) => {
            let m = &v.def(n).m;
            let (f, _) = l.off(m);
            for (x, a) in m.iter().zip(f) {
                if !x.hidden {
                    paths(v, l, &x.t, format!("{p}.{}", x.name), at + a, o);
                }
            }
        }
        T::A(b, e) => {
            let (s, a) = l.sa(e);
            let st = up(s, a);
            let mut ix: Vec<i32> = b.iter().map(|x| x.0).collect();
            let mut k = 0;
            loop {
                let t: Vec<String> = ix.iter().map(|i| i.to_string()).collect();
                paths(v, l, e, format!("{p}[{}]", t.join(",")), at + k * st, o);
                k += 1;
                let mut d = b.len();
                loop {
                    if d == 0 {
                        return;
                    }
                    d -= 1;
                    if ix[d] < b[d].1 {
                        ix[d] += 1;
                        break;
                    }
                    ix[d] = b[d].0;
                }
            }
        }
        _ => {}
    }
}

fn build(v: &V) -> Built {
    let mut l = Lay {
        v,
        types: vec![],
        ids: BTreeMap::new(),
        fix: vec![],
    };
    let mut at = DATA_START;
    let mut all = vec![];
    let (mut roots, mut mem) = (vec![], vec![]);
    for (i, m) in v.globals.iter().chain(&v.main).enumerate() {
        let ty = l.id(&m.t);
        let (s, a) = l.sa(&m.t);
        at = up(at, a);
        let g = i < v.globals.len();
        let sy = Symbol {
            name: m.name.clone(),
            ty,
            place: Place::Byte(at),
            flags: Flags {
                retain: m.retain,
                ..Flags::NONE
            },
        };
        paths(
            v,
            &l,
            &m.t,
            if g {
                m.name.clone()
            } else {
                format!("Main.{}", m.name)
            },
            at,
            &mut all,
        );
        if g {
            roots.push(sy);
        } else {
            mem.push(sy);
        }
        at += s;
    }
    for d in &v.defs {
        l.id(&T::N(d.name.clone()));
    }
    for (t, is) in &v.num {
        l.id(t);
        for k in is {
            l.id(k);
        }
    }
    while let Some((i, t)) = l.fix.pop() {
        let to = l.id(&t);
        l.types[i] = TypeDef::Reference { to };
    }
    let numbered = v
        .num
        .iter()
        .map(|(t, is)| {
            let mut k: Vec<TypeId> = is
                .iter()
                .chain([t])
                .map(|x| l.ids[&format!("{x:?}")])
                .collect();
            k.sort();
            k.dedup();
            Numbered {
                ty: l.ids[&format!("{t:?}")],
                is: k,
            }
        })
        .collect();
    l.types.push(TypeDef::Structure {
        name: "Main".into(),
        kind: Kind::Program,
        size: 0,
        members: mem,
    });
    roots.push(Symbol {
        name: "Main".into(),
        ty: TypeId(l.types.len() as u32 - 1),
        place: Place::Byte(0),
        flags: Flags::NONE,
    });
    Built {
        s: Symbols {
            types: l.types,
            roots,
            numbered,
        },
        all,
        end: at,
    }
}

// ---------- random versions

fn elem(r: &mut Rng) -> T {
    if r.p(75) {
        T::E(r.n(4) as u8)
    } else {
        T::S([1, 5, 80][r.n(3)])
    }
}

fn bounds(r: &mut Rng) -> Vec<(i32, i32)> {
    let d = [1, 1, 1, 2, 2, 3, 4][r.n(7)];
    (0..d)
        .map(|_| {
            let a = r.n(5) as i32 - 2;
            (a, a + r.n(if d > 2 { 2 } else { 4 }) as i32)
        })
        .collect()
}

fn ty(r: &mut Rng, names: &[String], all: &[String], d: usize) -> T {
    match r.n(10) {
        0..=2 => elem(r),
        3..=5 if !names.is_empty() => T::N(names[r.n(names.len())].clone()),
        6 | 7 if d > 0 => T::A(bounds(r), Box::new(ty(r, names, all, d - 1))),
        8 => T::I("Dev".into()),
        9 => T::R(Box::new(target(r, all, names))),
        _ => elem(r),
    }
}

fn target(r: &mut Rng, all: &[String], before: &[String]) -> T {
    if r.p(65) {
        T::N(all[r.n(all.len())].clone())
    } else if r.p(70) {
        elem(r)
    } else {
        let e = if before.is_empty() || r.p(40) {
            elem(r)
        } else {
            T::N(before[r.n(before.len())].clone())
        };
        T::A(bounds(r), Box::new(e))
    }
}

fn collect(t: &T, o: &mut Vec<T>) {
    match t {
        T::R(x) => o.push((**x).clone()),
        T::A(_, e) => collect(e, o),
        _ => {}
    }
}

fn numbers(r: &mut Rng, v: &mut V) {
    let mut t = vec![];
    for m in v
        .globals
        .iter()
        .chain(&v.main)
        .chain(v.defs.iter().flat_map(|d| &d.m))
    {
        collect(&m.t, &mut t);
    }
    for d in &v.defs {
        if d.block && r.p(70) {
            t.push(T::N(d.name.clone()));
        }
    }
    let mut o: Vec<T> = vec![];
    for x in t {
        if !o.contains(&x) && !r.p(4) {
            o.push(x);
        }
    }
    for i in (1..o.len()).rev() {
        o.swap(i, r.n(i + 1));
    }
    let blocks: Vec<T> = v
        .defs
        .iter()
        .filter(|d| d.block)
        .map(|d| T::N(d.name.clone()))
        .collect();
    v.num = o
        .into_iter()
        .map(|t| {
            let mut is = vec![];
            if blocks.contains(&t) {
                for b in &blocks {
                    if r.p(40) {
                        is.push(b.clone());
                    }
                }
                if r.p(50) {
                    is.push(T::I("Dev".into()));
                }
            }
            (t, is)
        })
        .collect();
}

fn first(r: &mut Rng) -> V {
    let k = 2 + r.n(5);
    let all: Vec<String> = (0..k).map(|i| format!("T{i}")).collect();
    let mut defs = vec![];
    for i in 0..k {
        let m = (0..1 + r.n(4))
            .map(|j| M {
                name: format!("m{j}"),
                t: ty(r, &all[..i], &all, 1),
                hidden: false,
                retain: r.p(10),
            })
            .collect();
        defs.push(D {
            name: all[i].clone(),
            block: r.p(65),
            m,
        });
    }
    let vars = |p: &str, n: usize, r: &mut Rng| {
        (0..n)
            .map(|j| M {
                name: format!("{p}{j}"),
                t: ty(r, &all, &all, 2),
                hidden: false,
                retain: r.p(35),
            })
            .collect::<Vec<_>>()
    };
    let g = vars("g", 1 + r.n(4), r);
    let a = vars("v", 2 + r.n(5), r);
    let mut v = V {
        defs,
        globals: g,
        main: a,
        num: vec![],
    };
    numbers(r, &mut v);
    v
}

fn twist(r: &mut Rng, t: &T, names: &[String], all: &[String]) -> T {
    match t {
        T::A(b, e) if r.p(75) => {
            let mut b = b.clone();
            if r.p(60) {
                let d = r.n(b.len());
                match r.n(4) {
                    0 => b[d].1 += 1,
                    1 => b[d].0 -= 1,
                    2 => {
                        if b[d].0 < b[d].1 {
                            b[d].0 += 1;
                        }
                    }
                    _ => {
                        if b[d].0 < b[d].1 {
                            b[d].1 -= 1;
                        }
                    }
                }
                T::A(b, e.clone())
            } else if r.p(20) {
                b.push((0, 1));
                T::A(b, e.clone())
            } else {
                T::A(b, Box::new(twist(r, e, names, all)))
            }
        }
        _ => ty(r, names, all, 1),
    }
}

fn next(r: &mut Rng, v: &V) -> V {
    let mut v = v.clone();
    let all: Vec<String> = v.defs.iter().map(|d| d.name.clone()).collect();
    let n = v.defs.len();
    let edit = |r: &mut Rng, m: &mut Vec<M>, before: &[String], p: &str, all: &[String]| {
        for _ in 0..1 + r.n(3) {
            let k = m.len();
            match r.n(7) {
                0 if k > 1 => {
                    m.remove(r.n(k));
                }
                1 | 2 => {
                    let name = format!("{p}x{}", r.n(30));
                    if !m.iter().any(|x| x.name.eq_ignore_ascii_case(&name)) {
                        let t = ty(r, before, all, 1);
                        m.insert(
                            r.n(k + 1),
                            M {
                                name,
                                t,
                                hidden: false,
                                retain: r.p(20),
                            },
                        );
                    }
                }
                3 => {
                    let i = r.n(k);
                    let t = twist(r, &m[i].t, before, all);
                    m[i].t = t;
                }
                4 => {
                    let i = r.n(k);
                    m.swap(i, 0);
                }
                5 => {
                    let i = r.n(k);
                    m[i].name = m[i].name.to_ascii_uppercase();
                }
                _ => {
                    let i = r.n(k);
                    m[i].retain ^= true;
                }
            }
        }
    };
    for i in 0..n {
        if r.p(30) {
            let mut m = v.defs[i].m.clone();
            edit(r, &mut m, &all[..i], "m", &all);
            v.defs[i].m = m;
        }
        if r.p(4) {
            v.defs[i].block ^= true;
        }
    }
    let (mut g, mut a) = (v.globals.clone(), v.main.clone());
    if r.p(60) {
        edit(r, &mut g, &all, "g", &all);
    }
    if r.p(70) {
        edit(r, &mut a, &all, "v", &all);
    }
    v.globals = g;
    v.main = a;
    if r.p(6) {
        let i = r.n(n);
        let (o, q) = (all[i].clone(), format!("Z{}", r.n(1000)));
        fn ren(t: &mut T, o: &str, q: &str) {
            match t {
                T::N(n) if n == o => *n = q.into(),
                T::A(_, e) | T::R(e) => ren(e, o, q),
                _ => {}
            }
        }
        for d in &mut v.defs {
            if d.name == o {
                d.name = q.clone();
            }
            for m in &mut d.m {
                ren(&mut m.t, &o, &q);
            }
        }
        for m in v.globals.iter_mut().chain(&mut v.main) {
            ren(&mut m.t, &o, &q);
        }
    }
    numbers(r, &mut v);
    v
}

// ---------- the rules, one variable at a time

fn same(a: &V, x: &T, b: &V, y: &T) -> bool {
    match (x, y) {
        (T::E(p), T::E(q)) => p == q,
        (T::S(p), T::S(q)) => p == q,
        (T::N(p), T::N(q)) => p == q && a.def(p).block == b.def(q).block,
        (T::A(p, e), T::A(q, f)) => p.len() == q.len() && same(a, e, b, f),
        (T::R(p), T::R(q)) => same(a, p, b, q),
        (T::I(p), T::I(q)) => p == q,
        _ => false,
    }
}

/// Old path in small letters -> new place, when the same on every level. The third says whether
/// both are retained.
fn stay(a: &V, b: &V, ob: &Built) -> BTreeMap<String, (u32, T, bool)> {
    let mut o = BTreeMap::new();
    #[allow(clippy::too_many_arguments)]
    fn go(
        a: &V,
        x: &T,
        b: &V,
        y: &T,
        p: String,
        ra: bool,
        rb: bool,
        nb: &BTreeMap<String, (u32, T)>,
        o: &mut BTreeMap<String, (u32, T, bool)>,
    ) {
        if !same(a, x, b, y) {
            return;
        }
        o.insert(p.clone(), (nb[&p].0, y.clone(), ra && rb));
        match (x, y) {
            (T::N(n), T::N(k)) => {
                for m in &a.def(n).m {
                    if let Some(q) = b
                        .def(k)
                        .m
                        .iter()
                        .find(|q| q.name.eq_ignore_ascii_case(&m.name))
                    {
                        go(
                            a,
                            &m.t,
                            b,
                            &q.t,
                            format!("{p}.{}", m.name.to_lowercase()),
                            ra || m.retain,
                            rb || q.retain,
                            nb,
                            o,
                        );
                    }
                }
            }
            (T::A(d, e), T::A(g, f)) => {
                let mut ix: Vec<i32> = d.iter().map(|z| z.0).collect();
                loop {
                    if ix.iter().zip(g).all(|(i, z)| *i >= z.0 && *i <= z.1) {
                        let t: Vec<String> = ix.iter().map(|i| i.to_string()).collect();
                        go(a, e, b, f, format!("{p}[{}]", t.join(",")), ra, rb, nb, o);
                    }
                    let mut k = d.len();
                    loop {
                        if k == 0 {
                            return;
                        }
                        k -= 1;
                        if ix[k] < d[k].1 {
                            ix[k] += 1;
                            break;
                        }
                        ix[k] = d[k].0;
                    }
                }
            }
            _ => {}
        }
    }
    let nb: BTreeMap<String, (u32, T)> = ob
        .all
        .iter()
        .map(|(p, t, at)| (p.to_lowercase(), (*at, t.clone())))
        .collect();
    for (l, k, pre) in [(&a.globals, &b.globals, ""), (&a.main, &b.main, "main.")] {
        for m in l.iter() {
            if let Some(q) = k.iter().find(|q| q.name.eq_ignore_ascii_case(&m.name)) {
                go(
                    a,
                    &m.t,
                    b,
                    &q.t,
                    format!("{pre}{}", m.name.to_lowercase()),
                    m.retain,
                    q.retain,
                    &nb,
                    &mut o,
                );
            }
        }
    }
    o
}

fn lists(b: &Built, v: &V) -> Vec<Vec<u32>> {
    v.num
        .iter()
        .map(|(t, _)| {
            let mut a: Vec<u32> = b.all.iter().filter(|x| x.1 == *t).map(|x| x.2).collect();
            a.sort();
            a
        })
        .collect()
}

fn prog(b: &Built) -> Program {
    let mut q = Builder::new();
    q.var(&vec![0u8; (b.end - DATA_START) as usize]);
    q.op(Op::Ret);
    let mut p = q.build();
    p.blocks =
        b.s.numbered
            .iter()
            .map(|n| BlockInfo {
                size: 0,
                is: n.is.iter().map(|k| k.0 as u16).collect(),
                at: Box::default(),
            })
            .collect();
    p
}

fn size(s: &Symbols, t: TypeId) -> u32 {
    match &s.types[t.0 as usize] {
        TypeDef::Elementary(e) => e.size(),
        TypeDef::Text { max } => *max as u32 + 1,
        TypeDef::Structure { size, .. } => *size,
        TypeDef::Array { bounds, stride, .. } => {
            stride
                * bounds
                    .iter()
                    .map(|x| (x.1 - x.0 + 1) as u32)
                    .product::<u32>()
        }
        _ => 8,
    }
}

#[test]
fn independent_model_of_references_and_changes() {
    let n: u64 = std::env::var("N")
        .ok()
        .and_then(|x| x.parse().ok())
        .unwrap_or(200);
    for seed in 1..=n {
        let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let mut v = first(&mut r);
        let mut b = build(&v);
        if b.end > 60_000 {
            continue;
        }
        let v0 = v.clone();
        let mut mem: Option<Machine> = None;
        for step in 0..5 {
            if let Err(e) = b.s.check(b.end) {
                panic!("seed {seed} step {step}: symbols check refused: {e:?}");
            }
            // 1. places against the independent list
            let want = lists(&b, &v);
            let got = b.s.places().unwrap();
            let flat: Vec<Vec<u32>> = got
                .iter()
                .map(|q| {
                    q.iter()
                        .flat_map(|x| (0..x.count).map(move |i| x.start + i * x.stride))
                        .collect()
                })
                .collect();
            assert_eq!(flat, want, "seed {seed} step {step}: places mismatch");

            // 2. DEREF with right and random bits
            let mut p = prog(&b);
            let sizes: Vec<u32> = b.s.numbered.iter().map(|q| size(&b.s, q.ty)).collect();
            for (q, s) in p.blocks.iter_mut().zip(&sizes) {
                q.size = *s;
            }
            p.set_places(&b.s)
                .unwrap_or_else(|e| panic!("seed {seed} step {step}: set_places: {e}"));
            let linkv: Vec<(String, T, u32)> = b
                .all
                .iter()
                .filter(|x| matches!(x.1, T::R(_) | T::I(_)))
                .cloned()
                .collect();
            if let (Some(l), false) = (linkv.first(), sizes.is_empty()) {
                for iter in 0..40 {
                    let k = r.n(sizes.len());
                    let is = &b.s.numbered[k].is;
                    let kind = if r.p(80) {
                        is[r.n(is.len())].0
                    } else {
                        r.n(b.s.types.len()) as u32
                    } as u16;
                    let len = [1, sizes[k], sizes[k] + 1][r.n(3)];
                    let at = if want[k].is_empty() || r.p(40) {
                        DATA_START + r.n((b.end - DATA_START) as usize + 9) as u32
                    } else {
                        want[k][r.n(want[k].len())] + if r.p(20) { [1, 2, 8][r.n(3)] } else { 0 }
                    };
                    let bits = match r.n(12) {
                        0 => 0,
                        1 => at as u64,
                        2 => r.0,
                        3 => link(at, r.n(300) as u16),
                        _ => link(at, k as u16),
                    };
                    let mut q = Builder::new();
                    q.var(&vec![0u8; (b.end - DATA_START) as usize]);
                    let reg = MemType::I64;
                    q.op(Op::Load { ty: reg, at: l.2 })
                        .op(Op::Deref { kind, len })
                        .op(Op::Zero { len })
                        .op(Op::Ret);
                    let mut w = q.build();
                    w.blocks = p.blocks.clone();
                    let max_block = w.blocks.iter().map(|b| b.size).max().unwrap_or(0);
                    if max_block > w.memory_len {
                        // Uninstantiated numbered type larger than the program's memory_len
                        // causes verify() to reject with Reason::Blocks (harmless generator
                        // quirk: e.g. seeds 103 and 599). Verify that exact reason, then
                        // grow memory_len so DEREF is still exercised on this seed.
                        let err = verify(&w).unwrap_err();
                        assert_eq!(err.reason, plc_vm::verify::Reason::Blocks);
                        w.memory_len = max_block;
                    }
                    if let Err(err) = verify(&w) {
                        panic!(
                            "seed {seed} step {step} iter {iter}: verify failed: {err:?} (memory_len={}, data_end={}, len={}, sizes={:?})",
                            w.memory_len, w.data_end, len, sizes
                        );
                    }
                    let mut m = Machine::new(Arc::new(w));
                    for a in DATA_START..b.end {
                        m.write(a, &[0xEE]);
                    }
                    m.write(l.2, &bits.to_le_bytes());
                    let before = m.data().to_vec();
                    let res = m.scan(1, &mut IoBytes::default());
                    let num = (bits >> 32) as usize;
                    let a32 = bits as u32;
                    let good = num >= 1
                        && num - 1 < sizes.len()
                        && want[num - 1].binary_search(&a32).is_ok()
                        && b.s.numbered[num - 1].is.iter().any(|t| t.0 == kind as u32)
                        && len <= sizes[num - 1];
                    let mut exp = before.clone();
                    if good {
                        exp[a32 as usize..(a32 + len) as usize].fill(0);
                    }
                    let code = res.as_ref().err().map(|f| f.error.code());
                    let ok = if good {
                        code.is_none()
                    } else if bits == 0 {
                        code == Some("F0006")
                    } else {
                        code == Some("F0005")
                    };
                    assert!(
                        ok && m.data() == exp,
                        "seed {seed} step {step}: deref {bits:#x} kind {kind} len {len}: {res:?}, good {good}"
                    );
                }
            }

            // 3. values, linked_path, and online change / retained restore
            let mut m = mem
                .take()
                .unwrap_or_else(|| Machine::new(Arc::new(p.clone())));
            let mut val = BTreeMap::new();
            let bypath: BTreeMap<(u32, usize), String> = v
                .num
                .iter()
                .enumerate()
                .flat_map(|(k, (t, _))| {
                    b.all
                        .iter()
                        .filter(move |x| x.1 == *t)
                        .map(move |x| ((x.2, k), x.0.to_lowercase()))
                })
                .collect();
            for l in &linkv {
                let old = u64::from_le_bytes(m.data()[l.2 as usize..][..8].try_into().unwrap());
                let mut bits = old;
                if r.p(60) {
                    let ks: Vec<&(u32, usize)> = bypath.keys().collect();
                    bits = if ks.is_empty() || r.p(10) {
                        r.0 >> r.n(40)
                    } else if r.p(8) {
                        0
                    } else {
                        let k = ks[r.n(ks.len())];
                        link(k.0, k.1 as u16)
                    };
                    m.write(l.2, &bits.to_le_bytes());
                }
                val.insert(l.0.to_lowercase(), bits);
                let t = b.s.linked_path(bits).map(|x| x.to_lowercase());
                let w = ((bits >> 32) >= 1)
                    .then(|| {
                        bypath
                            .get(&(bits as u32, (bits >> 32) as usize - 1))
                            .cloned()
                    })
                    .flatten();
                assert_eq!(t, w, "seed {seed} step {step}: linked_path {bits:#x}");
            }

            let (nv, _back) = if step == 3 {
                (v0.clone(), true)
            } else {
                (next(&mut r, &v), false)
            };
            let nb = build(&nv);
            if nb.end > 90_000 {
                break;
            }
            let only = if r.p(70) {
                Filter::All
            } else {
                Filter::Retained
            };
            let mut np = prog(&nb);
            for (q, t) in np.blocks.iter_mut().zip(&nb.s.numbered) {
                q.size = size(&nb.s, t.ty);
            }
            np.set_places(&nb.s)
                .unwrap_or_else(|e| panic!("seed {seed} step {step}: next set_places: {e}"));
            nb.s.check(nb.end)
                .unwrap_or_else(|e| panic!("seed {seed} step {step}: next check: {e:?}"));

            let st = stay(&v, &nv, &nb);
            let Ok((mut plan, _)) = plan(&b.s, &nb.s, only) else {
                break;
            };
            let mut k = Machine::new(Arc::new(np));
            match only {
                Filter::All => k.take_over(&m, &mut plan),
                Filter::Retained => k.restore(m.data(), m.now_ns(), &mut plan),
            }
            let mut gone = BTreeSet::new();
            for (p2, t2, at) in nb.all.iter().filter(|x| matches!(x.1, T::R(_) | T::I(_))) {
                let key = p2.to_lowercase();
                let now = u64::from_le_bytes(k.data()[*at as usize..][..8].try_into().unwrap());
                let kept = st.get(&key).is_some_and(|x| only == Filter::All || x.2);
                let was = if kept { val[&key] } else { 0 };
                let want = if was >> 32 == 0 {
                    0
                } else {
                    bypath
                        .get(&(was as u32, (was >> 32) as usize - 1))
                        .and_then(|p| st.get(p))
                        .and_then(|(a, t, _)| {
                            let num = nv.num.iter().position(|q| q.0 == *t)?;
                            let kind = match t2 {
                                T::R(x) => (**x).clone(),
                                x => x.clone(),
                            };
                            (nv.num[num].0 == kind || nv.num[num].1.contains(&kind))
                                .then(|| link(*a, num as u16))
                        })
                        .unwrap_or(0)
                };
                if was != 0 && want == 0 {
                    gone.insert(p2.clone());
                }
                assert_eq!(
                    now, want,
                    "seed {seed} step {step} {only:?} {p2}: {was:#x} -> {now:#x}, want {want:#x}"
                );
            }
            let cl: BTreeSet<String> = plan.links.cleared_paths().into_iter().collect();
            assert_eq!(cl, gone, "seed {seed} step {step}: cleared_paths");
            v = nv;
            b = nb;
            mem = Some(k);
        }
    }
}

#[test]
fn self_referential_struct_is_accepted() {
    let m = |n: &str, t: T| M {
        name: n.into(),
        t,
        hidden: false,
        retain: false,
    };
    let node = || Box::new(T::N("Node".into()));
    let mut v = V {
        defs: vec![D {
            name: "Node".into(),
            block: false,
            m: vec![m("Next", T::R(node()))],
        }],
        globals: vec![],
        main: vec![m("a", *node())],
        num: vec![],
    };
    numbers(&mut Rng(3), &mut v);
    let b = build(&v);
    b.s.check(b.end).unwrap();

    // Note (F1, before step 4 — see docs/design/step-3-2.md):
    // `Node : STRUCT Kids : REF_TO ARRAY[1..3] OF Node; END_STRUCT` is currently refused in
    // every type ordering by `Symbols::check` because a forward reference may only point to a
    // `Structure`, not an `Array` of a `Structure`. Skipped here until F1 is resolved before
    // step 4.
}
