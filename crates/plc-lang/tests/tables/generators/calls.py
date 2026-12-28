"""Random functions and blocks that change what others read: copies, references, outputs and the
order of evaluation, with a simulation of its own.

    python calls.py FROM TO FILE MOST

FROM and TO are seeds, and a program has at most MOST characters. Each expression is a text and a function that does the same in Python.
"""
import random
import sys
R = random.Random()


class Cell:
    __slots__ = ('v',)

    def __init__(s, v):
        s.v = v
TX = {'I': 'INT', 'S': 'STRING[12]', 'T': 'STRING[5]', 'A': 'ARRAY[0..2] OF INT', 'P': 'Pt', 'Q': 'ARRAY[0..1] OF Pt'}


def mk(t):
    return {'I': lambda: Cell(0), 'S': lambda: Cell(''), 'T': lambda: Cell(''), 'A': lambda: [Cell(0) for _ in range(3)], 'P': lambda: {'x': mk('I'), 'y': mk('I'), 's': mk('T'), 'a': mk('A')}, 'Q': lambda: [mk('P'), mk('P')]}[t]()


def get(m):
    return m.v if isinstance(m, Cell) else [get(x) for x in m] if isinstance(m, list) else {k: get(x) for k, x in m.items()}
CUT = {'S': 12, 'T': 5}


def put(m, v, t):
    if t in CUT:
        m.v = v[:CUT[t]]
    elif t == 'I':
        m.v = v
    elif t == 'A':
        [put(a, b, 'I') for a, b in zip(m, v)]
    elif t == 'P':
        put(m['x'], v['x'], 'I')
        put(m['y'], v['y'], 'I')
        put(m['s'], v['s'], 'T')
        put(m['a'], v['a'], 'A')
    else:
        [put(a, b, 'P') for a, b in zip(m, v)]


def rem(a, b):
    return abs(a) % b * (1 if a >= 0 else -1)


class F:
    pass


class Gen:

    def __init__(s, seed):
        R.seed(seed)
        s.fs = []
        s.k = 0
        s.gl = [('g0', 'I'), ('g1', 'I'), ('ga', 'A'), ('gs', 'S'), ('gt', 'T'), ('gp', 'P'), ('gq', 'Q')]
        s.inst = []

    def place(s, sc, t, d, rw=True):
        c = []
        for n, ty, ro in sc:
            if ro and rw:
                continue
            c.append((n, ty))
        o = []
        for n, ty in c:
            if ty == t:
                o.append((n, lambda e, n=n: e[n]))
            if ty == 'A' and t == 'I':
                o.append((n, 'idx', None))
            if ty == 'P' and t in ('I', 'T', 'A'):
                o.append((n, 'mem', None))
            if ty == 'Q' and t in ('P', 'I', 'T', 'A'):
                o.append((n, 'el', None))
        x = R.choice(o)
        if len(x) == 2:
            return x
        n, k, _ = x

        def index(m):
            if R.random() < 0.4:
                i = R.randrange(m)
                return (str(i), lambda e: i)
            t2, f = s.expr(sc, 'I', max(0, d - 1))
            return (f'ABS({t2}) MOD {m}', lambda e: rem(abs(f(e)), m))

        def member(tx, f, t):
            if t == 'P':
                return (tx, f)
            if t == 'I':
                r = R.randrange(3)
                if r < 2:
                    m = 'xy'[r]
                    return (f'{tx}.{m}', lambda e: f(e)[m])
                it, i = index(3)
                return (f'{tx}.a[{it}]', lambda e: (lambda b: b['a'][i(e)])(f(e)))
            m = {'T': 's', 'A': 'a'}[t]
            return (f'{tx}.{m}', lambda e: f(e)[m])
        if k == 'idx':
            it, i = index(3)
            return (f'{n}[{it}]', lambda e: e[n][i(e)])
        if k == 'mem':
            return member(n, lambda e: e[n], t)
        it, i = index(2)
        return member(f'{n}[{it}]', lambda e: e[n][i(e)], t)

    def has(s, sc, t, rw):
        return any(((ty == t or (ty, t) in (('A', 'I'), ('P', 'I'), ('P', 'T'), ('P', 'A'), ('Q', 'P'), ('Q', 'I'), ('Q', 'T'), ('Q', 'A'))) and (not (ro and rw)) for _, ty, ro in sc))

    def call(s, sc, f, d):
        ar = [p for p in f.par if p[2] == 'io' or (p[2] == 'in' and R.random() < 0.8)]
        named = len(ar) < len([p for p in f.par if p[2] != 'out']) or R.random() < 0.6 or f.fb
        outs = [p for p in f.par if p[2] == 'out' and R.random() < 0.6] if named else []
        if named:
            R.shuffle(ar)
        tx = []
        ev = []
        for n, t, k in ar:
            if k == 'io':
                if not s.has(sc, t, True):
                    return None
                x, g = s.place(sc, t, d)
            else:
                x, g = s.expr(sc, t, d - 1)
            tx.append(f'{n} := {x}' if named else x)
            ev.append((n, t, k, g))
        ou = []
        for n, t, _ in outs:
            x, g = s.place(sc, t, d)
            tx.append(f'{n} => {x}')
            ou.append((n, t, g))

        def run(e, inst=None):
            vals = [(n, t, k, g(e)) for n, t, k, g in ev]
            m = inst if inst is not None else {n: mk(t) for n, t, k in f.par if k != 'io'}
            env = dict(e['%g'])
            env['%g'] = e['%g']
            env.update({n: mk(t) for n, t in f.loc})
            if f.fb:
                env.update(inst)
            else:
                env.update(m)
                env[f.name] = mk(f.ret)
            for n, t, k, v in vals:
                if k == 'io':
                    env[n] = v
                else:
                    put(env[n], v, t)
            f.body(env)
            keep = {n: get(env[n]) for n, t, _ in ou}
            res = None if f.fb else get(env[f.name])
            for n, t, g in ou:
                put(g(e), keep[n], t)
            return res
        if not f.fb:
            return (f"{f.name}({', '.join(tx)})", run)
        return (', '.join(tx), run)

    def expr(s, sc, t, d):
        c = ['lit', 'var', 'var']
        if d > 0:
            c += ['op', 'op', 'call', 'call', 'call']
        k = R.choice(c)
        if k == 'call':
            fs = [f for f in s.fs if not f.fb and (f.ret == t or (f.ret, t) in (('S', 'T'), ('T', 'S')))]
            if fs:
                f = R.choice(fs)
                x = s.call(sc, f, d - 1)
                if x:
                    return (x[0], lambda e: x[1](e))
            k = 'var'
        if k == 'op' and t == 'I':
            a, fa = s.expr(sc, 'I', d - 1)
            r = R.randrange(5)
            if r == 4:
                b, fb = s.expr(sc, 'S', d - 1)
                return (f'LEN({b})', lambda e: len(fb(e)))
            b, fb = s.expr(sc, 'I', d - 1)
            o = '+-*'[r % 3]
            g = {'+': lambda x, y: x + y, '-': lambda x, y: x - y, '*': lambda x, y: x * y}[o]
            if r == 3:
                return (f'SEL({a} > {b}, {b}, {a})', lambda e: (lambda p, q, r, z: z if p > q else r)(fa(e), fb(e), fb(e), fa(e)))
            return (f'(({a} {o} {b}) MOD 97)', lambda e: (lambda x: rem(g(x, fb(e)), 97))(fa(e)))
        if k == 'op' and t in 'ST':
            a, fa = s.expr(sc, R.choice('ST'), d - 1)
            b, fb = s.expr(sc, R.choice('ST'), d - 1)
            r = R.randrange(3)
            if r == 0:
                c1, fc = s.expr(sc, 'I', d - 1)
                c2, fd = s.expr(sc, 'I', d - 1)

                def g(e):
                    i = fc(e)
                    j = fd(e)
                    x = fa(e)
                    y = fb(e)
                    return y if i > j else x
                return (f'SEL({c1} > {c2}, {a}, {b})', g)
            if r == 1:
                i = R.randint(0, 4)
                return (f'INSERT({a}, {b}, {i})', lambda e: (lambda x: (lambda y: x[:i] + y + x[i:])(fb(e)))(fa(e)))
            return (f'CONCAT({a}, {b})', lambda e: (lambda x: x + fb(e))(fa(e)))
        if k == 'lit' and t == 'I':
            v = R.randint(-9, 9)
            return (f'INT#{v}', lambda e: v)
        if k == 'lit' and t in 'ST':
            v = ''.join((R.choice('abcd') for _ in range(R.randint(0, 4))))
            return (f"'{v}'", lambda e: v)
        tt = t if t not in 'ST' else R.choice('ST')
        if not s.has(sc, tt, False):
            tt = t
        x, g = s.place(sc, tt, d, False)
        return (x, lambda e: get(g(e)))

    def fixsel(s):
        pass

    def stmts(s, sc, n, d):
        tx = []
        rs = []
        for _ in range(n):
            r = R.random()
            if r < 0.25 and s.fs:
                f = R.choice(s.fs)
                if f.fb:
                    if not s.inst or R.random() < 0:
                        continue
                    i = [x for x in s.inst if x[1] is f]
                    if not i:
                        continue
                    n0, _ = R.choice(i)
                    x = s.call(sc, f, d)
                    if not x:
                        continue
                    it, ix = s.expr(sc, 'I', 1)

                    def g(e, x=x, n0=n0, ix=ix):
                        j = rem(abs(ix(e)), 2)
                        x[1](e, e[n0][j])
                    tx.append(f'{n0}[ABS({it}) MOD 2]({x[0]});')
                    rs.append(g)
                    continue
                x = s.call(sc, f, d)
                if x:
                    tx.append(x[0] + ';')
                    rs.append(x[1])
                continue
            t = R.choice('IIIISTAPPQ')
            if not s.has(sc, t, True) or not s.has(sc, t, False):
                continue
            v, fv = s.expr(sc, t, d)
            p, fp = s.place(sc, t, d)

            def g(e, fv=fv, fp=fp, t=t):
                x = fv(e)
                put(fp(e), x, t)
            tx.append(f'{p} := {v};')
            rs.append(g)

        def run(e):
            for r in rs:
                r(e)
        return ('\n'.join(tx), run)

    def func(s):
        f = F()
        s.k += 1
        f.fb = R.random() < 0.3
        f.name = f'F{s.k}'
        f.ret = R.choice('IIISTAP')
        f.par = []
        f.loc = []
        for i in range(R.randint(0, 4)):
            f.par.append((f'p{i}', R.choice('IIISTAPQ'), R.choice(['in', 'in', 'io', 'out'])))
        for i in range(R.randint(0, 2)):
            f.loc.append((f'l{i}', R.choice('ISTAP')))
        sc = [(n, t, False) for n, t in s.gl] + [(n, t, k == 'in') for n, t, k in f.par] + [(n, t, False) for n, t in f.loc]
        if not f.fb:
            sc += [(f.name, f.ret, False)] * 2
        b, f.body = s.stmts(sc, R.randint(1, 4), 2)
        KW = {'in': 'VAR_INPUT', 'io': 'VAR_IN_OUT', 'out': 'VAR_OUTPUT'}
        f.text = (f'FUNCTION_BLOCK {f.name}' if f.fb else f'FUNCTION {f.name} : {TX[f.ret]}') + ''.join((f'\n{KW[k]} {n} : {TX[t]}; END_VAR' for n, t, k in f.par)) + ''.join((f'\nVAR_TEMP {n} : {TX[t]}; END_VAR' for n, t in f.loc)) + f"\n{b}\nEND_FUNCTION{('_BLOCK' if f.fb else '')}"
        s.fs.append(f)
        if f.fb:
            s.inst.append((f'b{s.k}', f))


def leaves(p, m, o):
    if isinstance(m, Cell):
        o.append(f'@then {p} = ' + (str(m.v) if isinstance(m.v, int) else f"'{m.v}'"))
    elif isinstance(m, list):
        [leaves(f'{p}[{i}]', x, o) for i, x in enumerate(m)]
    else:
        [leaves(f'{p}.{k}', x, o) for k, x in m.items()]


def case(seed):
    g = Gen(seed)
    for _ in range(R.randint(2, 6)):
        g.func()
    sc = [(n, t, False) for n, t in g.gl]
    b, run = g.stmts(sc, R.randint(3, 8), 3)
    e = {n: mk(t) for n, t in g.gl}
    for n, f in g.inst:
        e[n] = [{p: mk(t) for p, t, k in f.par if k != 'io'} for _ in range(2)]
    e['%g'] = e
    for _ in range(3):
        run(e)
    o = [f'\n=== calls {seed}', 'TYPE Pt : STRUCT x : INT; y : INT; s : STRING[5]; a : ARRAY[0..2] OF INT; END_STRUCT; END_TYPE', 'VAR_GLOBAL ' + ' '.join((f'{n} : {TX[t]};' for n, t in g.gl)) + ' '.join((f' {n} : ARRAY[0..1] OF {f.name};' for n, f in g.inst)) + ' END_VAR'] + [f.text for f in g.fs] + [f'PROGRAM Main\n{b}\nEND_PROGRAM', '@scans 3']
    for n in [x for x, _ in g.gl] + [x for x, _ in g.inst]:
        leaves(n, e[n], o)
    return '\n'.join(o) + '\n'


with open(sys.argv[3], 'w', encoding='utf8', newline='\n') as f:
    for seed in range(int(sys.argv[1]), int(sys.argv[2])):
        text = case(seed)
        if text and len(text) <= int(sys.argv[4]):
            f.write(text)
