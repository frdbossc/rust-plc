"""Random constants, types and start values that need each other, with the value of everything.

    python values.py good FROM TO FILE       programs that are right
    python values.py mistake FROM TO FILE    the same with one mistake, and its error

FROM and TO are seeds; the same seed gives the same program. It knows nothing of the compiler: it
works out the values itself while it writes the declarations.
"""
import random
import sys
R = random.Random()
INTS = {'SINT': (-128, 127), 'USINT': (0, 255), 'INT': (-32768, 32767), 'UINT': (0, 65535), 'DINT': (-2 ** 31, 2 ** 31 - 1), 'UDINT': (0, 2 ** 32 - 1), 'LINT': (-2 ** 63, 2 ** 63 - 1)}
CONV = {'SINT': {'SINT', 'INT', 'DINT', 'LINT'}, 'USINT': {'USINT', 'INT', 'UINT', 'DINT', 'UDINT', 'LINT'}, 'INT': {'INT', 'DINT', 'LINT'}, 'UINT': {'UINT', 'DINT', 'UDINT', 'LINT'}, 'DINT': {'DINT', 'LINT'}, 'UDINT': {'UDINT', 'LINT'}, 'LINT': {'LINT'}}


class T:

    def __init__(s, text, k, d, start):
        s.text, s.k, s.d, s.start = (text, k, d, start)

    def key(s):
        if s.k == 'arr':
            return ('arr', tuple(s.d[0]), s.d[1].key())
        if s.k in ('int', 'str'):
            return (s.k, s.d)
        if s.k in ('enum', 'rec'):
            return (s.k, s.d[0])
        return (s.k,)


class C:

    def __init__(s, name, t, v):
        s.name, s.t, s.v = (name, t, v)


def zero(k, d):
    return {'int': 0, 'str': '', 'bool': False, 'time': 0}[k]


class G:

    def __init__(s, seed):
        R.seed(seed)
        s.n = 0
        s.types = []
        s.gc = []
        s.gdecl = []
        s.tdecl = []
        s.lc = []
        s.ldecl = []
        s.deps = {}

    def nm(s, p):
        s.n += 1
        return f'{p}{s.n}'

    def consts(s, local):
        if not local:
            return s.gc
        names = {c.name.lower() for c in s.lc}
        return [c for c in s.gc if c.name.lower() not in names] + s.lc

    def iexpr(s, ty, lo, hi, local):
        lo = max(lo, INTS[ty][0])
        hi = min(hi, INTS[ty][1])
        cs = [c for c in s.consts(local) if c.t.k == 'int' and ty in CONV[c.t.d]]
        for _ in range(12):
            if not cs or R.random() < 0.25:
                break
            c = R.choice(cs)
            l, h = INTS[c.t.d]
            v = c.v
            t = c.name if R.random() < 0.8 else c.name.upper()
            ok = lambda x: l <= x <= h
            f = R.randrange(8)
            k = R.randint(1, 6)
            if f == 0:
                r, e = (v, t)
            elif f == 1:
                r, e = (v + k, f'{t} + {k}')
            elif f == 2:
                r, e = (k + v, f'{k} + {t}')
            elif f == 3:
                r, e = (v - k, f'{t} - {k}')
            elif f == 4:
                r, e = (v * k, f'{t} * {k}')
            elif f == 5:
                if not ok(v + k):
                    continue
                m = R.randint(1, 3)
                r, e = ((v + k) * m, f'({t} + {k}) * {m}')
            elif f == 6:
                r = abs(v) // k * (1 if v >= 0 else -1)
                e = f'{t} / {k}'
            else:
                c2 = R.choice(cs)
                if c2.t.d != c.t.d:
                    continue
                r, e = (v - c2.v, f'{t} - {c2.name}')
            if ok(r) and lo <= r <= hi:
                return (e, r)
        v = R.randint(max(lo, -9), min(hi, 12)) if max(lo, -9) <= min(hi, 12) else R.randint(lo, hi)
        return (str(v) if R.random() < 0.8 else f'{ty}#{v}', v)

    def typ(s, local, depth=2, named=True):
        opts = ['int', 'int', 'str', 'bool', 'time']
        if depth > 0:
            opts += ['arr', 'arr']
        if named and s.types:
            opts += ['name'] * 6
        k = R.choice(opts)
        if k == 'name':
            t = R.choice(s.types)
            return T(t.text if R.random() < 0.8 else t.text.lower(), t.k, t.d, t.start)
        if k == 'int':
            n = R.choice(list(INTS))
            return T(n, 'int', n, 0)
        if k == 'bool':
            return T('BOOL', 'bool', None, False)
        if k == 'time':
            return T('TIME', 'time', None, 0)
        if k == 'str':
            if R.random() < 0.2:
                return T('STRING', 'str', 80, '')
            e, v = s.iexpr('INT', 1, 14, local)
            return T(f'STRING[{e}]', 'str', v, '')
        bs = []
        tx = []
        for _ in range(R.choice([1, 1, 1, 2])):
            a, lo = s.iexpr('INT', -3, 6, local)
            b, hi = s.iexpr('INT', lo, lo + 3, local)
            bs.append((lo, hi))
            tx.append(f'{a}..{b}')
        el = s.typ(local, depth - 1)
        n = 1
        for lo, hi in bs:
            n *= hi - lo + 1
        return T(f"ARRAY[{', '.join(tx)}] OF {el.text}", 'arr', (bs, el), [el.start] * n)

    def start(s, t, local, depth=0):
        if t.k == 'int':
            return s.iexpr(t.d, -10 ** 6, 10 ** 6, local)
        if t.k == 'bool':
            cs = [c for c in s.consts(local) if c.t.k == 'int']
            if cs and R.random() < 0.5:
                c = R.choice(cs)
                k = R.randint(0, 5)
                return (f'{c.name} > {k}', c.v > k)
            v = R.random() < 0.5
            return (str(v).upper(), v)
        if t.k == 'time':
            cs = [c for c in s.consts(local) if c.t.k == 'int']
            if cs and R.random() < 0.5:
                c = R.choice(cs)
                return (f'T#2ms * {c.name}', c.v * 2000000)
            v = R.randint(0, 999)
            return (f'T#{v}ms', v * 1000000)
        if t.k == 'str':
            cs = [c for c in s.consts(local) if c.t.k == 'str']
            if cs and R.random() < 0.5:
                c = R.choice(cs)
                return (c.name, c.v[:t.d])
            v = ''.join((R.choice('abcXYZ') for _ in range(R.randint(0, 16))))
            return (f"'{v}'", v[:t.d])
        if t.k == 'enum':
            cs = [c for c in s.consts(local) if c.t.k == 'enum' and c.t.d[0] == t.d[0]]
            if cs and R.random() < 0.5:
                c = R.choice(cs)
                return (c.name, c.v)
            n, v = R.choice(t.d[1])
            return (f"{t.d[0]}{R.choice('#.')}{n}", v)
        if t.k == 'rec':
            ms = [m for m in t.d[1] if R.random() < 0.5] or [t.d[1][0]]
            R.shuffle(ms)
            val = dict(((m[0], m[2]) for m in t.d[1]))
            tx = []
            for m in ms:
                e, v = s.start(m[1], local, depth + 1)
                val[m[0]] = v
                tx.append(f'{m[0]} := {e}')
            return (f"({', '.join(tx)})", val)
        bs, el = t.d
        n = len(t.start)
        out = []
        tx = []
        want = R.randint(1, n)
        while len(out) < want:
            e, v = s.start(el, local, depth + 1)
            if R.random() < 0.4:
                ce, c = s.iexpr('INT', 1, want - len(out), local)
                names = [x for x in s.consts(local) if x.t.k == 'int' and 1 <= x.v <= want - len(out)]
                if names and R.random() < 0.7:
                    x = R.choice(names)
                    ce, c = (x.name, x.v)
                else:
                    c = R.randint(1, want - len(out))
                    ce = str(c)
                out += [v] * c
                tx.append(f'{ce}({e})')
            else:
                out.append(v)
                tx.append(e)
        return (f"[{', '.join(tx)}]", out + [el.start] * (n - len(out)))

    def newtype(s):
        n = s.nm('Ty')
        k = R.choice(['alias', 'alias', 'enum', 'rec', 'rec'])
        if k == 'alias':
            t = s.typ(False)
            if R.random() < 0.5:
                e, v = s.start(t, False)
                s.tdecl.append(f'{n} : {t.text} := {e};')
                s.types.append(T(n, t.k, t.d, v))
            else:
                s.tdecl.append(f'{n} : {t.text};')
                s.types.append(T(n, t.k, t.d, t.start))
        elif k == 'enum':
            vals = []
            tx = []
            nx = 0
            for i in range(R.randint(1, 5)):
                nm = f'v{i}'
                if R.random() < 0.5:
                    e, v = s.iexpr('INT', -50, 3000, False)
                    if any((v == x for _, x in vals)):
                        v = nx
                    else:
                        nx = v
                        tx.append(f'{nm} := {e}')
                        vals.append((nm, v))
                        nx += 1
                        continue
                if any((nx == x for _, x in vals)):
                    break
                tx.append(nm)
                vals.append((nm, nx))
                nx += 1
            if not vals:
                vals = [('v0', 0)]
                tx = ['v0']
            st = vals[0][1]
            tail = ''
            if R.random() < 0.6:
                a, st = R.choice(vals)
                tail = f' := {a}'
            s.tdecl.append(f"{n} : ({', '.join(tx)}){tail};")
            s.types.append(T(n, 'enum', (n, vals), st))
        else:
            ms = []
            tx = []
            for i in range(R.randint(1, 4)):
                t = s.typ(False, 1)
                v = t.start
                e = ''
                if R.random() < 0.5:
                    x, v = s.start(t, False)
                    e = f' := {x}'
                ms.append((f'm{i}', t, v))
                tx.append(f'm{i} : {t.text}{e};')
            s.tdecl.append(f"{n} : STRUCT {' '.join(tx)} END_STRUCT;")
            s.types.append(T(n, 'rec', (n, ms), dict(((a, c) for a, b, c in ms))))

    def typestart(s, t):
        for d in s.tdecl:
            nm = d.split(' ')[0]
            if nm.lower() == t.text.lower():
                b = d.split(' : ', 1)[1]
                if b.startswith('STRUCT'):
                    return False
                if b.startswith('('):
                    return ') := ' in b
                if ' := ' in b:
                    return True
                u = b.rstrip(';')
                return s.typestart(T(u, 0, 0, 0))
        return False

    def newconst(s, local):
        t = s.typ(local, 1)
        n = s.nm('C')
        if local and s.gc and (R.random() < 0.4):
            n = R.choice(s.gc).name
            if any((c.name == n for c in s.lc)) or any((n.lower() in d.lower() for _, d in s.ldecl)):
                n = s.nm('C')
        if s.typestart(t) and R.random() < 0.5:
            e, v = ('', t.start)
        else:
            keep = s.gc
            if local:
                s.gc = [c for c in s.gc if c.name != n]
            if local and any((n.lower() == w for w in t.text.lower().replace('[', ' ').replace(']', ' ').replace('(', ' ').replace(')', ' ').replace('.', ' ').split())):
                t = T('INT', 'int', 'INT', 0)
            x, v = s.start(t, local)
            e = f' := {x}'
            s.gc = keep
        (s.ldecl if local else s.gdecl).append(('CONSTANT', f'{n} : {t.text}{e};'))
        c = C(n, t, v)
        (s.lc if local else s.gc).append(c)


def leaves(p, t, v, out):
    if t.k == 'rec':
        for a, b, _ in t.d[1]:
            leaves(f'{p}.{a}', b, v[a], out)
    elif t.k == 'arr':
        bs, el = t.d
        idx = [()]
        for lo, hi in bs:
            idx = [i + (j,) for i in idx for j in range(lo, hi + 1)]
        for i, x in zip(idx, v):
            leaves(f"{p}[{','.join(map(str, i))}]", el, x, out)
    else:
        out.append(f'@then {p} = ' + {'int': lambda: str(v), 'bool': lambda: str(v).upper(), 'time': lambda: f'{v}ns', 'str': lambda: f"'{v}'", 'enum': lambda: f'#{v}'}[t.k]())


def make(seed):
    g = G(seed)
    for _ in range(R.randint(3, 12)):
        if R.random() < 0.5:
            g.newtype()
        else:
            g.newconst(False)
    gvars = []
    lvars = []
    checks = []
    st = []
    pous = []
    for _ in range(R.randint(0, 3)):
        t = g.typ(False)
        n = g.nm('G')
        e = ''
        v = t.start
        if R.random() < 0.5:
            x, v = g.start(t, False)
            e = f' := {x}'
        gvars.append(('', f'{n} : {t.text}{e};'))
        leaves(n, t, v, checks)
    for _ in range(R.randint(0, 4)):
        g.newconst(True)

    def cast(t, local):
        return t
    for _ in range(R.randint(1, 6)):
        k = R.randrange(7)
        t = g.typ(k in (0, 1, 2))
        n = g.nm('L')
        e = ''
        v = t.start
        if R.random() < 0.6 and k != 2:
            x, v = g.start(t, k in (0, 1))
            e = f' := {x}'
        if k == 0:
            lvars.append(('', f'{n} : {t.text}{e};'))
            leaves('Main.' + n, t, v, checks)
        elif k == 1:
            lvars.append(('TEMP', f'{n}t : {t.text}{e};'))
            lvars.append(('', f'{n} : {t.text};'))
            st.append(f'{n} := {n}t;')
            leaves('Main.' + n, t, v, checks)
        elif k == 2:
            cs = g.consts(True)
            if not cs:
                continue
            c = R.choice(cs)
            if c.t.k in ('arr', 'str') and '[' in c.t.text and (c not in g.lc) and any((l.name.lower() in c.t.text.lower() for l in g.lc)):
                continue
            lvars.append(('', f'{n} : {c.t.text};'))
            st.append(f'{n} := {c.name};')
            leaves('Main.' + n, c.t, c.v, checks)
        elif k == 3:
            f = g.nm('F')
            if R.random() < 0.5:
                pous.append(f'FUNCTION {f} : {t.text} END_FUNCTION')
                v = t.start
            else:
                pous.append(f'FUNCTION {f} : {t.text} VAR_INPUT x : {t.text}{e}; END_VAR {f} := x; END_FUNCTION')
            if '[' in t.text and any((l.name.lower() in t.text.lower() for l in g.lc)):
                pous.pop()
                continue
            lvars.append(('', f'{n} : {t.text};'))
            st.append(f'{n} := {f}();')
            leaves('Main.' + n, t, v, checks)
        elif k == 4:
            f = g.nm('B')
            t2 = g.typ(False)
            e2, v2 = g.start(t2, False)
            pous.append(f'FUNCTION_BLOCK {f} VAR_INPUT a : {t.text}{e}; END_VAR VAR z : {t2.text} := {e2}; END_VAR VAR_TEMP q : {t2.text} := {e2}; END_VAR VAR w : {t2.text}; END_VAR w := q; END_FUNCTION_BLOCK')
            i = ''
            if R.random() < 0.5:
                x, v = g.start(t, True)
                i = f' := (a := {x})'
            if R.random() < 0.3:
                lvars.append(('', f"{n} : ARRAY[0..1] OF {f}{(' := [(' + i[5:] + ']' if i else '')};"))
            if lvars and lvars[-1][1].startswith(f'{n} : ARRAY'):
                leaves(f'Main.{n}[0].a', t, v, checks)
                st.append(f'{n}[0]();')
                leaves(f'Main.{n}[0].z', t2, v2, checks)
                leaves(f'Main.{n}[0].w', t2, v2, checks)
                leaves(f'Main.{n}[1].z', t2, v2, checks)
            else:
                lvars.append(('', f'{n} : {f}{i};'))
                st.append(f'{n}();')
                leaves(f'Main.{n}.a', t, v, checks)
                leaves(f'Main.{n}.z', t2, v2, checks)
                leaves(f'Main.{n}.w', t2, v2, checks)
        elif k == 5:
            cs = [c for c in g.consts(True) if c.t.k in ('enum', 'int')]
            if not cs:
                continue
            c = R.choice(cs)
            lvars.append(('', f'{n} : INT;'))
            lvars.append(('', f'{n}s : {c.t.text};'))
            st.append(f'{n}s := {c.name}; CASE {n}s OF {c.name}: {n} := 1; ELSE {n} := 2; END_CASE')
            checks.append(f'@then Main.{n} = 1')
        else:
            cs = [c for c in g.consts(True) if c.t.k == 'arr' and len(c.t.d[0]) == 1 and (c.t.d[1].k in ('int', 'bool', 'time', 'enum'))]
            if not cs:
                continue
            c = R.choice(cs)
            lo, hi = c.t.d[0][0]
            i = R.randint(lo, hi)
            el = c.t.d[1]
            if '[' in el.text:
                continue
            lvars.append(('', f'{n}i : INT := {i};'))
            lvars.append(('', f'{n} : {el.text};'))
            st.append(f'{n} := {c.name}[{n}i];')
            leaves('Main.' + n, el, c.v[i - lo], checks)
    return (g, gvars, lvars, checks, st, pous)


def emit(seed, parts=None):
    g, gvars, lvars, checks, st, pous = make(seed)
    KW = {'': 'VAR', 'CONSTANT': 'VAR CONSTANT', 'TEMP': 'VAR_TEMP'}
    p = [f'TYPE {d} END_TYPE' for d in g.tdecl] + [('VAR_GLOBAL CONSTANT ' if k else 'VAR_GLOBAL ') + d + ' END_VAR' for k, d in g.gdecl + gvars] + pous
    l = [f'{KW[k]} {d} END_VAR' for k, d in g.ldecl + lvars]
    return (p, l, st, checks, g)


def text(p, l, st, checks, name, tail):
    p = list(p)
    l = list(l)
    R.shuffle(p)
    R.shuffle(l)
    p.insert(R.randint(0, len(p)), 'PROGRAM Main\n' + '\n'.join(l + st) + '\nEND_PROGRAM')
    k = R.randint(1, 3)
    fs = [[] for _ in range(k)]
    for x in p:
        fs[R.randrange(k)].append(x)
    o = [f'\n=== {name}']
    for i, f in enumerate(fs):
        o.append(f'@file src/f{i}.st')
        o += f
    return '\n'.join(o + tail(checks)) + '\n'


if __name__ == '__main__':
    mode, a, b, out = (sys.argv[1], int(sys.argv[2]), int(sys.argv[3]), sys.argv[4])
    with open(out, 'w', encoding='utf8', newline='\n') as f:
        for seed in range(a, b):
            p, l, st, c, g = emit(seed)
            if mode == 'good':
                f.write(text(p, l, st, c, f'good {seed}', lambda c: c or ['@accepted']))
            else:
                import mistakes
                r = mistakes.inject(R, p, l, st, g)
                if r:
                    f.write(text(*r[0], c, f'{r[1]} {seed}', lambda _: [f'@one_error {r[1]}']))
