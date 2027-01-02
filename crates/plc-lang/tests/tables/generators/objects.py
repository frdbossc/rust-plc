"""Random interfaces and blocks that extend/implement each other, with methods, properties, SUPER,
THIS, VAR_IN_OUT, Start::Link, NULL, widening, ?= casts, and = / <> comparisons. The simulation
makes a class of Python for each block, so Python itself decides which version runs.

    python objects.py FROM TO FILE

FROM and TO are seeds. Every value is an INT below 1,000. Each expression and statement is a text
and a function that does the same in Python.
"""
import random
import sys

R = random.Random()


class Cell:
    """A variable, so that a VAR_IN_OUT or interface variable can be mutated in place."""
    __slots__ = ('v',)

    def __init__(s, v=0):
        s.v = v


def rem(a, b):
    return abs(a) % b * (1 if a >= 0 else -1)


class Base:
    """What every block has."""


class Interface:
    def __init__(s, name, bases):
        s.name, s.bases = name, bases
        s.methods, s.props, s.text = {}, {}, ''

    def all_ifaces(s):
        seen = []
        def walk(x):
            if x not in seen:
                seen.append(x)
                for b in x.bases:
                    walk(b)
        walk(s)
        return seen

    def is_a(s, other):
        return isinstance(other, Interface) and other in s.all_ifaces()

    def all_methods(s):
        out = {}
        for x in s.all_ifaces():
            out.update(x.methods)
        return out

    def all_props(s):
        out = {}
        for x in s.all_ifaces():
            out.update(x.props)
        return out


class Block:
    def __init__(s, name, base, ifaces=()):
        s.name, s.base = name, base
        s.direct_ifaces = list(ifaces)
        s.vars, s.inputs, s.outputs, s.inner, s.ifvars = [], [], [], [], []
        s.methods, s.props, s.text = {}, {}, ''
        s.cls = None
        s.abstract = False

    def chain(s):
        b = s
        while b:
            yield b
            b = b.base

    def all_ifaces(s):
        seen = []
        for b in s.chain():
            for iface in b.direct_ifaces:
                for x in iface.all_ifaces():
                    if x not in seen:
                        seen.append(x)
        return seen

    def all(s, what):
        return [x for b in s.chain() for x in getattr(b, what)]

    def is_a(s, other):
        if isinstance(other, Interface):
            return other in s.all_ifaces()
        return other in s.chain()

    def find(s, what, name):
        return next((getattr(b, what)[name] for b in s.chain() if name in getattr(b, what)), None)

    def names(s, what):
        return sorted({n for b in s.chain() for n in getattr(b, what)})


class Sig:
    """Inputs with start values, outputs, INT/block VAR_IN_OUT, and optional interface VAR_INPUT."""

    def __init__(s, k, blocks, ifaces=()):
        s.k = k
        s.ins = [(f'p{i}', R.choice([None, R.randrange(9)])) for i in range(R.randrange(3))]
        s.iface_in = R.choice(ifaces) if ifaces and R.random() < .3 else None
        s.outs = [f'q{i}' for i in range(R.randrange(3))]
        s.refs = [f'r{i}' for i in range(R.randrange(2))]
        s.obj = R.choice(blocks) if blocks and R.random() < .5 else None
        s.head = ''
        if s.ins or s.iface_in:
            parts = [f'{n} : INT{"" if v is None else f" := {v}"};' for n, v in s.ins]
            if s.iface_in:
                parts.append(f'di : {s.iface_in.name};')
            s.head += 'VAR_INPUT ' + ' '.join(parts) + ' END_VAR '
        if s.outs:
            s.head += 'VAR_OUTPUT ' + ' '.join(f'{n} : INT := {i};' for i, n in enumerate(s.outs)) + ' END_VAR '
        if s.refs or s.obj:
            s.head += 'VAR_IN_OUT ' + ' '.join(f'{n} : INT;' for n in s.refs) + (f' ob : {s.obj.name};' if s.obj else '') + ' END_VAR '


class Env:
    """What a statement sees when it runs: the instance, the local variables and the globals."""
    __slots__ = ('me', 'loc', 'objs', 'ifvars', 'g')

    def __init__(s, me, g):
        s.me, s.loc, s.objs, s.ifvars, s.g = me, {}, {}, {}, g


class Scope:
    def __init__(s):
        s.ints = []      # (text, Env -> Cell, can be written)
        s.objs = []      # (text, Env -> object, Block, count)
        s.ifvars = []    # (text, Env -> Cell | list[Cell], Interface, count, can_write)
        s.block = None   # the block of THIS
        s.below = 99     # only methods/properties with a lower number
        s.depth = 0


class Gen:
    def __init__(s, seed):
        R.seed(seed)
        s.ifaces, s.blocks = [], []
        s.k = -1

    def next_k(s):
        s.k += 1
        return s.k

    # Interface expressions

    def ifexpr(s, sc, target_iface):
        """An expression of type compatible with target_iface (widening, block, THIS, or NULL)."""
        choices = [('NULL', lambda e: None)]
        for text, f, iface, count, _ in sc.ifvars:
            if iface.is_a(target_iface):
                if count:
                    idx = R.randrange(count)
                    choices.append((f'{text}[{idx}]', lambda e, f=f, idx=idx: f(e)[idx].v))
                else:
                    choices.append((text, lambda e, f=f: f(e).v))
        for text, fo, blk, count in sc.objs:
            if blk.is_a(target_iface):
                if count:
                    idx = R.randrange(count)
                    choices.append((f'{text}[{idx}]', lambda e, fo=fo, idx=idx: fo(e)[idx]))
                else:
                    choices.append((text, lambda e, fo=fo: fo(e)))
        if sc.block and sc.block.is_a(target_iface):
            choices.append(('THIS', lambda e: e.me))
        # Prefer non-NULL most of the time so calls and casts do real work.
        if len(choices) > 1 and R.random() < .82:
            return R.choice(choices[1:])
        return R.choice(choices)

    # Expressions

    def build_call_args(s, sc, d, sig):
        args = []
        for n, _ in sig.ins:
            if R.random() < .25:
                continue
            t, f = s.expr(sc, d - 1)
            args.append((n, ':=', t, f))
        if sig.iface_in:
            if R.random() >= .2:
                t, f = s.ifexpr(sc, sig.iface_in)
                args.append(('di', ':=', t, f))
        for n in sig.refs:
            w = [x for x in sc.ints if x[2]]
            if not w:
                return None
            t, f, _ = R.choice(w)
            args.append((n, ':=', t, f))
        if sig.obj:
            fits = [o for o in sc.objs if o[2].is_a(sig.obj) and not o[3]]
            if sc.block and sc.block.is_a(sig.obj):
                fits.append(('THIS', lambda e: e.me, None, 0))
            if not fits:
                return None
            t, f = R.choice(fits)[:2]
            args.append(('ob', ':=', t, f))
        for n in sig.outs:
            w = [x for x in sc.ints if x[2]]
            if w and R.random() < .5:
                t, f, _ = R.choice(w)
                args.append((n, '=>', t, f))
        R.shuffle(args)
        return args

    def call(s, sc, d, want_result):
        """A call of a method, on SUPER, THIS or an instance."""
        c = []
        if sc.block:
            for name in sc.block.names('methods'):
                c.append(('this', R.choice(['', 'THIS.', 'THIS^.']), name))
            if sc.block.base:
                for name in sc.block.base.names('methods'):
                    sig, abstract, _ = sc.block.base.find('methods', name)
                    if not abstract:
                        c.append(('super', R.choice(['SUPER.', 'SUPER^.']), name))
        for o in sc.objs:
            for name in o[2].names('methods'):
                c.append((o, None, name))

        def sig_of(x):
            who, _, name = x
            b = sc.block if who == 'this' else sc.block.base if who == 'super' else who[2]
            return b.find('methods', name)[0]
        c = [x for x in c if sig_of(x).k < sc.below]
        if not c:
            return None
        who, pre, name = R.choice(c)
        sig = sig_of((who, pre, name))
        if who == 'this':
            target = lambda e: getattr(e.me, name)
        elif who == 'super':
            cls = sc.block
            target = lambda e: getattr(super(cls.cls, e.me), name)
        else:
            text, fo, _, count = who
            if count:
                index, fi = s.index(sc, d, count)
                pre = f'{text}[{index}].'
                target = lambda e: getattr(fo(e)[fi(e)], name)
            else:
                pre = text + '.'
                target = lambda e: getattr(fo(e), name)
        args = s.build_call_args(sc, d, sig)
        if args is None:
            return None
        text = f'{pre}{name}(' + ', '.join(f'{n} {a} {t}' for n, a, t, _ in args) + ')'

        def run(e):
            fn = target(e)
            given = {n: f(e) for n, a, _, f in args if a == ':='}
            result, out = fn(e.g, given)
            for n, a, _, f in args:
                if a == '=>':
                    f(e).v = out[n]
            return result
        return text, run

    def index(s, sc, d, count):
        if R.random() < .4:
            i = R.randrange(count)
            return str(i), lambda e: i
        t, f = s.expr(sc, max(0, d - 1))
        return f'ABS({t}) MOD {count}', lambda e: rem(abs(f(e)), count)

    def prop(s, sc, d):
        """A property: the text, and how Python finds the instance or SUPER."""
        c = []
        if sc.block:
            c += [('this', R.choice(['', 'THIS.']), n) for n in sc.block.names('props')]
            if sc.block.base:
                c += [('super', 'SUPER.', n) for n in sc.block.base.names('props')]
        for o in sc.objs:
            c += [(o, None, n) for n in o[2].names('props')]

        def number(x):
            return int(x[2][4:])
        c = [x for x in c if number(x) < sc.below]
        if not c:
            return None
        who, pre, name = R.choice(c)
        if who == 'this':
            return pre + name, name, lambda e: e.me
        if who == 'super':
            b = sc.block
            return pre + name, name, lambda e: super(b.cls, e.me)
        text, f, _, count = who
        if count:
            i, fi = s.index(sc, d, count)
            return f'{text}[{i}].{name}', name, lambda e: f(e)[fi(e)]
        return f'{text}.{name}', name, f

    def expr(s, sc, d):
        k = R.random()
        if d <= 0 or k < .3:
            if sc.ints and R.random() < .75:
                t, f, _ = R.choice(sc.ints)
                return t, lambda e: f(e).v
            i = R.randrange(20)
            return str(i), lambda e: i
        if k < .55:
            c = s.call(sc, d - 1, True)
            if c:
                return c
        if k < .7:
            p = s.prop(sc, d - 1)
            if p:
                t, n, f = p
                return t, lambda e: getattr(f(e), 'get_' + n)(e.g)
        a, fa = s.expr(sc, d - 1)
        b, fb = s.expr(sc, d - 1)
        op = R.choice('+-*')
        do = {'+': lambda x, y: x + y, '-': lambda x, y: x - y, '*': lambda x, y: x * y}[op]
        if op == '*':
            return f'(({a}) MOD 30 * (({b}) MOD 30))', lambda e: rem(fa(e), 30) * rem(fb(e), 30)
        return f'((({a}) {op} ({b})) MOD 1000)', lambda e: rem(do(fa(e), fb(e)), 1000)

    # Statements

    def ifvar_ref(s, item):
        text, f, iface, count, _ = item
        if count:
            idx = R.randrange(count)
            return f'{text}[{idx}]', (lambda e, f=f, idx=idx: f(e)[idx]), iface
        return text, f, iface

    def iface_stmt(s, sc, d):
        """An interface statement: assignment, ?= cast, guarded method/property call, or = / <> IF."""
        if not sc.ifvars:
            return None
        kind = R.random()
        writable = [x for x in sc.ifvars if x[4]]
        # 1. Interface assignment (widening / block / THIS / NULL)
        if kind < .25 and writable:
            lt, lf, liface = s.ifvar_ref(R.choice(writable))
            rt, rf = s.ifexpr(sc, liface)

            def run(e):
                lf(e).v = rf(e)
            return f'{lt} := {rt};', run
        # 2. ?= cast from one interface variable to another
        if kind < .48 and writable:
            lt, lf, liface = s.ifvar_ref(R.choice(writable))
            rt, rf, _ = s.ifvar_ref(R.choice(sc.ifvars))

            def run(e):
                val = rf(e).v
                lf(e).v = val if (val is not None and val._block.is_a(liface)) else None
            return f'{lt} ?= {rt};', run
        # 3. Guarded method or property call through an interface variable
        if kind < .82:
            dt, df, diface = s.ifvar_ref(R.choice(sc.ifvars))
            meths = [(n, sig) for n, sig in diface.all_methods().items() if sig.k < sc.below]
            props = [n for n in diface.all_props() if int(n[4:]) < sc.below]
            w = [x for x in sc.ints if x[2]]
            if meths and (not props or R.random() < .6):
                name, sig = R.choice(meths)
                args = s.build_call_args(sc, max(0, d - 1), sig)
                if args is not None:
                    call_text = f'{dt}.{name}(' + ', '.join(f'{n} {a} {t}' for n, a, t, _ in args) + ')'
                    assign_to = R.choice(w) if (w and R.random() < .5) else None
                    stmt_text = f'{assign_to[0]} := {call_text};' if assign_to else f'{call_text};'

                    def run(e):
                        obj = df(e).v
                        if obj is not None:
                            fn = getattr(obj, name)
                            given = {n: f(e) for n, a, _, f in args if a == ':='}
                            res, out = fn(e.g, given)
                            for n, a, _, f in args:
                                if a == '=>':
                                    f(e).v = out[n]
                            if assign_to:
                                assign_to[1](e).v = res
                    return f'IF {dt} <> NULL THEN {stmt_text} END_IF;', run
            if props and w:
                pname = R.choice(props)
                if R.random() < .5:
                    # Property GET through interface
                    wt, wf, _ = R.choice(w)

                    def run(e):
                        obj = df(e).v
                        if obj is not None:
                            wf(e).v = getattr(obj, 'get_' + pname)(e.g)
                    return f'IF {dt} <> NULL THEN {wt} := {dt}.{pname}; END_IF;', run
                else:
                    # Property SET through interface (use simple value expression so dt stays non-NULL)
                    vt, vf = s.expr(sc, 0)

                    def run(e):
                        if df(e).v is not None:
                            val = vf(e)
                            obj = df(e).v
                            if obj is not None:
                                getattr(obj, 'set_' + pname)(e.g, val)
                    return f'IF {dt} <> NULL THEN {dt}.{pname} := {vt}; END_IF;', run
        # 4. Comparison = or <> between interface variable and NULL / compatible interface / instance
        if sc.depth < 2:
            dt, df, diface = s.ifvar_ref(R.choice(sc.ifvars))
            rhs_choices = [('NULL', lambda e: None)]
            for item in sc.ifvars:
                rt, rf, riface = s.ifvar_ref(item)
                if riface.is_a(diface) or diface.is_a(riface):
                    rhs_choices.append((rt, lambda e, rf=rf: rf(e).v))
            for text, fo, blk, count in sc.objs:
                if blk.is_a(diface):
                    if count:
                        idx = R.randrange(count)
                        rhs_choices.append((f'{text}[{idx}]', lambda e, fo=fo, idx=idx: fo(e)[idx]))
                    else:
                        rhs_choices.append((text, lambda e, fo=fo: fo(e)))
            if sc.block and sc.block.is_a(diface):
                rhs_choices.append(('THIS', lambda e: e.me))
            rt, rf = R.choice(rhs_choices)
            op = R.choice(['=', '<>'])
            sc.depth += 1
            x, y = s.body(sc, 1), s.body(sc, 1)
            sc.depth -= 1

            def run(e):
                same = df(e).v is rf(e)
                cond = same if op == '=' else not same
                (x if cond else y)[1](e)
            return f'IF {dt} {op} {rt} THEN {x[0]} ELSE {y[0]} END_IF;', run
        return None

    def stmt(s, sc, d=2):
        k = R.random()
        w = [x for x in sc.ints if x[2]]
        if sc.ifvars and k < .32:
            ist = s.iface_stmt(sc, d)
            if ist:
                return ist
        if k < .48:
            c = s.call(sc, d, False)
            if c:
                t, f = c
                return t + ';', f
        if k < .60:
            # The value first, and then the instance.
            v, fv = s.expr(sc, d)
            p = s.prop(sc, d)
            if p:
                t, n, f = p

                def run(e):
                    value = fv(e)
                    getattr(f(e), 'set_' + n)(e.g, value)
                return f'{t} := {v};', run
        if k < .72 and sc.depth < 2:
            sc.depth += 1
            a, fa = s.expr(sc, d - 1)
            x, y = s.body(sc, 1), s.body(sc, 1)
            sc.depth -= 1
            i = R.randrange(10)

            def run(e):
                (x if fa(e) > i else y)[1](e)
            return f'IF {a} > {i} THEN {x[0]} ELSE {y[0]} END_IF;', run
        t, f, _ = R.choice(w)
        v, fv = s.expr(sc, d)

        def run(e):
            value = fv(e)
            f(e).v = value
        return f'{t} := {v};', run

    def body(s, sc, n):
        all_ = [s.stmt(sc) for _ in range(n)]

        def run(e):
            for _, f in all_:
                f(e)
        return ' '.join(t for t, _ in all_), run

    # Interfaces

    def make_interfaces(s):
        count = 2 + R.randrange(3)  # 2 to 4 interfaces
        for i in range(count):
            bases = []
            if i == 1 and R.random() < .85:
                bases = [s.ifaces[0]]
            elif i == 2 and R.random() < .85:
                bases = [s.ifaces[0]]
            elif i == 3:
                # Frequently form a diamond: I3 EXTENDS I1, I2 (both extending I0)
                if R.random() < .8:
                    bases = [s.ifaces[1], s.ifaces[2]]
                else:
                    bases = R.sample(s.ifaces, 1 + R.randrange(len(s.ifaces)))
            iface = Interface(f'I{i}', bases)
            members = []
            n_members = 1 if bases else 1 + R.randrange(2)
            for _ in range(n_members):
                k = s.next_k()
                if R.random() < .35:
                    pname = f'prop{k}'
                    iface.props[pname] = True
                    members.append(f'PROPERTY {pname} : INT GET END_GET SET END_SET END_PROPERTY')
                else:
                    mname = f'meth{k}'
                    sig = Sig(k, [], s.ifaces)
                    iface.methods[mname] = sig
                    members.append(f'METHOD {mname} : INT {sig.head}END_METHOD')
            ext = (' EXTENDS ' + ', '.join(b.name for b in bases)) if bases else ''
            iface.text = f'INTERFACE {iface.name}{ext}\n' + '\n'.join(members) + '\nEND_INTERFACE\n'
            s.ifaces.append(iface)

    # Blocks

    def scope(s, b, k, in_body):
        sc = Scope()
        sc.block, sc.below = b, k
        sc.ints = [(f'g{i}', lambda e, i=i: e.g[i], True) for i in range(2)]
        for x in b.all('vars') + b.all('outputs'):
            pre = '' if in_body or R.random() < .7 else 'THIS.'
            sc.ints.append((pre + x, lambda e, x=x: e.me.__dict__[x], True))
        for x in b.all('inputs'):
            sc.ints.append((x, lambda e, x=x: e.me.__dict__[x], False))
        for x, of, count in b.all('inner'):
            sc.objs.append((x, lambda e, x=x: e.me.__dict__[x], of, count))
        for x, iface in b.all('ifvars'):
            sc.ifvars.append((x, lambda e, x=x: e.me.__dict__[x], iface, 0, True))
        return sc

    def method(s, b, name, sig, abstract, word):
        if abstract:
            b.methods[name] = (sig, True, None)
            b.text += f'METHOD {word}ABSTRACT {name} : INT {sig.head}END_METHOD\n'
            return
        sc = s.scope(b, sig.k, False)
        for n, _ in sig.ins:
            sc.ints.append((n, lambda e, n=n: e.loc[n], False))
        if sig.iface_in:
            sc.ifvars.append(('di', lambda e: e.ifvars['di'], sig.iface_in, 0, False))
        for n in sig.outs + sig.refs + [name, 'own']:
            sc.ints.append((n, lambda e, n=n: e.loc[n], True))
        if sig.obj:
            sc.objs.append(('ob', lambda e: e.objs['ob'], sig.obj, 0))
        start = R.randrange(9)
        text, run = s.body(sc, 1 + R.randrange(2))

        def fn(me, g, given):
            e = Env(me, g)
            for n, v in sig.ins:
                e.loc[n] = Cell(given.get(n, v or 0))
            if sig.iface_in:
                e.ifvars['di'] = Cell(given.get('di', None))
            for i, n in enumerate(sig.outs):
                e.loc[n] = Cell(i)
            for n in sig.refs:
                e.loc[n] = given[n]
            if sig.obj:
                e.objs['ob'] = given['ob']
            e.loc[name], e.loc['own'] = Cell(), Cell(start)
            run(e)
            return e.loc[name].v, {n: e.loc[n].v for n in sig.outs}
        b.methods[name] = (sig, False, fn)
        b.text += f'METHOD {word}{name} : INT {sig.head}VAR own : INT := {start}; END_VAR\n{text}\nEND_METHOD\n'

    def property(s, b, name, word):
        k = int(name[4:])
        parts = []
        for part in ('get', 'set'):
            sc = s.scope(b, k, False)
            sc.ints.append((name, lambda e: e.loc[name], part == 'get'))
            parts.append(s.body(sc, 1 + R.randrange(2)))

        def get(me, g):
            e = Env(me, g)
            e.loc[name] = Cell()
            parts[0][1](e)
            return e.loc[name].v

        def set_(me, g, value):
            e = Env(me, g)
            e.loc[name] = Cell(value)
            parts[1][1](e)
        b.props[name] = (get, set_)
        b.text += f'PROPERTY {word}{name} : INT GET {parts[0][0]} END_GET SET {parts[1][0]} END_SET END_PROPERTY\n'

    def block(s, i):
        base = R.choice(s.blocks) if s.blocks and R.random() < .7 else None
        # Choose 0..2 direct interfaces not already implemented by base.
        already = set(base.all_ifaces()) if base else set()
        avail = [x for x in s.ifaces if x not in already]
        direct = []
        if avail and (not already or R.random() < .65):
            k_imp = 1 if len(avail) == 1 else R.choice([1, 1, 2])
            direct = R.sample(avail, min(k_imp, len(avail)))
        b = Block(f'B{i}', base, direct)
        b.abstract = R.random() < .25
        b.vars = [f'v{i}_{j}' for j in range(1 + R.randrange(2))]
        b.inputs = [f'i{i}_{j}' for j in range(R.randrange(2))]
        b.outputs = [f'o{i}_{j}' for j in range(1)]
        if s.ifaces and R.random() < .5:
            b.ifvars = [(f'd{i}', R.choice(s.ifaces))]
        made = [x for x in s.blocks if not x.abstract]
        if made and R.random() < .4:
            b.inner = [(f'n{i}', R.choice(made), R.choice([0, 0, 2]))]
        b.cls = type(b.name, (base.cls if base else Base,), {})
        # 1. Override base methods & properties
        if base:
            for name in base.names('methods'):
                sig, abstract, _ = base.find('methods', name)
                if (abstract and not b.abstract) or R.random() < .45:
                    s.method(b, name, sig, False, 'OVERRIDE ')
            for name in base.names('props'):
                if R.random() < .45:
                    s.property(b, name, 'OVERRIDE ')
        # 2. Satisfy required interface methods & properties not yet on base or b
        req_methods = {}
        req_props = {}
        for iface in b.all_ifaces():
            req_methods.update(iface.all_methods())
            req_props.update(iface.all_props())
        for name, sig in sorted(req_methods.items()):
            if b.find('methods', name) is None:
                if b.abstract and R.random() < .5:
                    continue
                # New in this block (only asked for by an interface): NO OVERRIDE!
                s.method(b, name, sig, False, '')
        for name in sorted(req_props):
            if b.find('props', name) is None:
                if b.abstract and R.random() < .5:
                    continue
                s.property(b, name, '')
        # 3. Own new method or property
        if R.random() < .7:
            k = s.next_k()
            if R.random() < .3:
                s.property(b, f'prop{k}', '')
            else:
                s.method(b, f'meth{k}', Sig(k, s.blocks, s.ifaces), b.abstract and R.random() < .5, '')
        # The body.
        sc = s.scope(b, 99, True)
        sc.ints.append(('t', lambda e: e.loc['t'], True))
        before, after = s.body(sc, 1), s.body(sc, 1)
        up = base is not None and R.random() < .8

        def run(me, g):
            e = Env(me, g)
            e.loc['t'] = Cell(5)
            before[1](e)
            if up:
                super(b.cls, me).body(g)
            after[1](e)
        b.cls.body = run
        for name, (_, abstract, fn) in b.methods.items():
            if not abstract:
                setattr(b.cls, name, fn)
        for name, (get, set_) in b.props.items():
            setattr(b.cls, 'get_' + name, get)
            setattr(b.cls, 'set_' + name, set_)
        ext = f' EXTENDS {base.name}' if base else ''
        imp = (' IMPLEMENTS ' + ', '.join(x.name for x in b.direct_ifaces)) if b.direct_ifaces else ''
        head = f'FUNCTION_BLOCK {"ABSTRACT " if b.abstract else ""}{b.name}{ext}{imp}\n'
        for word, names in (('_INPUT', b.inputs), ('_OUTPUT', b.outputs), ('', b.vars)):
            if names:
                head += f'VAR{word} ' + ' '.join(f'{n} : INT := {s.start(n)};' for n in names) + ' END_VAR '
        for n, iface in b.ifvars:
            head += f'VAR {n} : {iface.name}; END_VAR '
        for n, of, count in b.inner:
            kind = f'ARRAY[0..{count - 1}] OF {of.name}' if count else of.name
            head += f'VAR {n} : {kind}; END_VAR '
        b.text = f'{head}VAR_TEMP t : INT := 5; END_VAR\n{b.text}{before[0]} {"SUPER();" if up else ""} {after[0]}\nEND_FUNCTION_BLOCK\n'
        s.blocks.append(b)

    def start(s, name):
        """The start value of a variable of a block, from its name."""
        return sum(map(ord, name)) % 17

    def make(s, b, path):
        o = object.__new__(b.cls)
        o._block = b
        o._path = path
        for n in b.all('vars') + b.all('inputs') + b.all('outputs'):
            o.__dict__[n] = Cell(s.start(n))
        for n, _ in b.all('ifvars'):
            o.__dict__[n] = Cell(None)
        for n, of, count in b.all('inner'):
            if count:
                o.__dict__[n] = [s.make(of, f'{path}.{n}[{i}]') for i in range(count)]
            else:
                o.__dict__[n] = s.make(of, f'{path}.{n}')
        return o

    def leaves(s, path, b, o):
        for n in b.all('vars') + b.all('inputs') + b.all('outputs'):
            yield f'{path}.{n}', o.__dict__[n].v
        for n, _ in b.all('ifvars'):
            v = o.__dict__[n].v
            yield f'{path}.{n}', v._path if v is not None else 'NULL'
        for n, of, count in b.all('inner'):
            for i in range(count):
                yield from s.leaves(f'{path}.{n}[{i}]', of, o.__dict__[n][i])
            if not count:
                yield from s.leaves(f'{path}.{n}', of, o.__dict__[n])

    def program(s):
        s.make_interfaces()
        for i in range(2 + R.randrange(3)):
            s.block(i)
        made = [b for b in s.blocks if not b.abstract]
        if not made:
            return None
        sc = Scope()
        sc.ints = [(f'g{i}', lambda e, i=i: e.g[i], True) for i in range(2)]
        sc.ints.append(('x', lambda e: e.loc['x'], True))
        objs = []
        for i, b in enumerate(made):
            count = R.choice([0, 0, 2])
            if count:
                o = [s.make(b, f'Main.a{i}[{j}]') for j in range(count)]
            else:
                o = s.make(b, f'Main.a{i}')
            objs.append((f'a{i}', b, count, o))
            sc.objs.append((f'a{i}', lambda e, o=o: o, b, count))

        # Interface variables in Main (scalars + an array), with Start::Link and NULL start values.
        main_ifvars = []  # (name, iface, count, start_text, init_cells)
        def pick_start(iface):
            fits = []
            for n, b, count, o in objs:
                if b.is_a(iface):
                    if count:
                        j = R.randrange(count)
                        fits.append((f'Main.{n}[{j}]', o[j]))
                    else:
                        fits.append((f'Main.{n}', o))
            r = R.random()
            if fits and r < .6:
                return R.choice(fits)
            if r < .8:
                return ('NULL', None)
            return (None, None)

        for idx, iface in enumerate(s.ifaces[:3]):
            st_text, st_val = pick_start(iface)
            cell = Cell(st_val)
            main_ifvars.append((f'if{idx}', iface, 0, st_text, cell))
            sc.ifvars.append((f'if{idx}', lambda e, idx=idx: e.ifvars[f'if{idx}'], iface, 0, True))
        arr_iface = s.ifaces[0]
        arr_starts = [pick_start(arr_iface) for _ in range(2)]
        arr_cells = [Cell(v) for _, v in arr_starts]
        arr_st_text = '[' + ', '.join(t or 'NULL' for t, _ in arr_starts) + ']'
        main_ifvars.append(('ifa', arr_iface, 2, arr_st_text, arr_cells))
        sc.ifvars.append(('ifa', lambda e: e.ifvars['ifa'], arr_iface, 2, True))

        # A FUNCTION with a VAR_IN_OUT of each block, and a FUNCTION taking/returning an interface.
        functions, calls = '', []
        for b in s.blocks:
            heirs = [(n, o) for n, h, count, o in objs if h.is_a(b) and not count]
            fs = Scope()
            fs.ints = [(f'g{i}', lambda e, i=i: e.g[i], True) for i in range(2)]
            fs.objs = [('ob', lambda e: e.objs['ob'], b, 0)]
            text, run = s.body(fs, 2)
            body = R.random() < .5
            functions += f'FUNCTION F{b.name} VAR_IN_OUT ob : {b.name}; END_VAR {text} {"ob();" if body else ""} END_FUNCTION\n'

            def call(e, o, run=run, body=body):
                inner = Env(None, e.g)
                inner.objs['ob'] = o
                run(inner)
                if body:
                    o.body(e.g)
            for n, o in heirs:
                calls.append((f'F{b.name}({n});', lambda e, o=o, call=call: call(e, o)))

        # Interface helper function: takes an interface VAR_INPUT and returns an interface
        i0 = s.ifaces[0]
        fs = Scope()
        fs.ints = [(f'g{i}', lambda e, i=i: e.g[i], True) for i in range(2)]
        fs.ifvars = [('d', lambda e: e.ifvars['d'], i0, 0, False)]
        ftext, frun = s.body(fs, 1)
        functions += f'FUNCTION FI0 : {i0.name} VAR_INPUT d : {i0.name}; END_VAR {ftext} FI0 := d; END_FUNCTION\n'

        def call_fi0(e, get_val):
            inner = Env(None, e.g)
            val = get_val(e)
            inner.ifvars['d'] = Cell(val)
            frun(inner)
            return val
        arg_t, arg_f = s.ifexpr(sc, i0)
        calls.append((f'if0 := FI0({arg_t});', lambda e, arg_f=arg_f: setattr(e.ifvars['if0'], 'v', call_fi0(e, arg_f))))

        for n, b, count, o in objs:
            if count:
                calls += [(f'{n}[{i}]();', lambda e, o=o, i=i: o[i].body(e.g)) for i in range(count)]
            else:
                calls.append((f'{n}();', lambda e, o=o: o.body(e.g)))
        lines = [s.stmt(sc) for _ in range(7)] + R.sample(calls, min(len(calls), 6))
        R.shuffle(lines)
        parts = [x.text for x in s.ifaces] + [b.text for b in s.blocks] + [functions, 'VAR_GLOBAL g0, g1 : INT; END_VAR\n']
        names = ' '.join(f'{n} : {f"ARRAY[0..{c - 1}] OF {b.name}" if c else b.name};' for n, b, c, _ in objs)
        if_decls = []
        for n, iface, count, st_text, _ in main_ifvars:
            ty = f'ARRAY[0..{count - 1}] OF {iface.name}' if count else iface.name
            init = f' := {st_text}' if st_text is not None else ''
            if_decls.append(f'{n} : {ty}{init};')
        body = '\n'.join(t for t, _ in lines)
        parts.append(f'PROGRAM Main VAR x : INT; {names} {" ".join(if_decls)} END_VAR\n{body}\nEND_PROGRAM\n')
        R.shuffle(parts)
        env = Env(None, [Cell(), Cell()])
        env.loc['x'] = Cell()
        for n, _, _, _, cells in main_ifvars:
            env.ifvars[n] = cells
        for _ in range(2):
            for _, f in lines:
                f(env)
        out = ''.join(parts) + '@scans 2\n'
        found = [('g0', env.g[0].v), ('g1', env.g[1].v), ('Main.x', env.loc['x'].v)]
        for n, _, count, _, cells in main_ifvars:
            if count:
                for i in range(count):
                    v = cells[i].v
                    found.append((f'Main.{n}[{i}]', v._path if v is not None else 'NULL'))
            else:
                v = cells.v
                found.append((f'Main.{n}', v._path if v is not None else 'NULL'))
        for n, b, count, o in objs:
            for i in range(count):
                found += s.leaves(f'Main.{n}[{i}]', b, o[i])
            if not count:
                found += s.leaves(f'Main.{n}', b, o)
        return out + ''.join(f'@then {n} = {v}\n' for n, v in found)


def main():
    first, last, path = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
    sys.setrecursionlimit(10000)
    with open(path, 'w', encoding='utf8', newline='\n') as f:
        f.write('# Made by objects.py\n')
        for seed in range(first, last):
            try:
                text = Gen(seed).program()
            except RecursionError:
                continue
            # A case as long as this says no more than a short one.
            if text and len(text) < 6000:
                f.write(f'\n=== objects {seed}\n{text}')


main()
