"""Random control flow, also code that can't be reached, with a simulation of its own.

    python flow.py FROM TO FILE MOST

FROM and TO are seeds, and a program has at most MOST characters. Each statement is a text and a function that does the same in Python.
"""
import random
import sys
R = random.Random()


class Exit(Exception):
    pass


class Cont(Exception):
    pass


class Ret(Exception):
    pass


class Big(Exception):
    pass


class S:

    def __init__(s, seed):
        R.seed(seed)
        s.k = 0
        s.loops = 0
        s.f = 0
        s.steps = 0

    def cond(s):
        v = R.choice('abc')
        k = R.randint(-1, 4)
        op = R.choice(['<', '>', '=', '<>'])
        f = {'<': lambda e: e[v] < k, '>': lambda e: e[v] > k, '=': lambda e: e[v] == k, '<>': lambda e: e[v] != k}[op]
        if R.random() < 0.2:
            t2, f2 = s.cond()
            o = R.choice(['AND', 'OR'])
            return (f'({v} {op} {k} {o} {t2})', (lambda e: f(e) and f2(e)) if o == 'AND' else lambda e: f(e) or f2(e))
        if R.random() < 0.2:
            s.k += 1
            n = s.k

            def g(e, f=f, n=n):
                e['log'] = (e['log'] * 7 + n) % 1000003
                return f(e)
            return (f'Tr({n}, {v} {op} {k})', g)
        return (f'{v} {op} {k}', f)

    def block(s, d, n=None, loop=False):
        l = [s.stmt(d, loop) for _ in range(R.randint(0, 4) if n is None else n)]

        def run(e):
            for _, r in l:
                r(e)
        return (' '.join((t for t, _ in l)), run)

    def stmt(s, d, loop):
        o = ['log', 'log', 'set', 'if', 'if', 'exit', 'cont', 'ret'] + (['case', 'for', 'while', 'rep'] if d > 0 else [])
        k = R.choice(o)
        if d <= 0 and k == 'if':
            k = 'log'
        if k in ('exit', 'cont') and (not loop):
            k = 'log'
        if k == 'ret' and R.random() < 0.6:
            k = 'log'
        if k == 'log':
            s.k += 1
            n = s.k

            def r(e):
                e['steps'] += 1
                if e['steps'] > 3000:
                    raise Big
                e['log'] = (e['log'] * 7 + n) % 1000003
            return (f'log := (log * 7 + {n}) MOD 1000003;', r)
        if k == 'set':
            v = R.choice('abc')
            w = R.choice('abc')
            i = R.randint(-2, 2)

            def r(e):
                e[v] = max(-9, min(9, e[w] + i))
            return (f'{v} := LIMIT(-9, {w} + {i}, 9);', r)
        if k == 'exit':

            def r(e):
                raise Exit
            return ('EXIT;', r)
        if k == 'cont':

            def r(e):
                raise Cont
            return ('CONTINUE;', r)
        if k == 'ret':

            def r(e):
                raise Ret
            return ('RETURN;', r)
        if k == 'if':
            br = [(s.cond(), s.block(d - 1, loop=loop)) for _ in range(R.randint(1, 3))]
            el = s.block(d - 1, loop=loop) if R.random() < 0.5 else None
            t = ''.join((f"{('IF' if i == 0 else 'ELSIF')} {c[0]} THEN {b[0]} " for i, (c, b) in enumerate(br))) + (f'ELSE {el[0]} ' if el else '') + 'END_IF;'

            def r(e):
                for c, b in br:
                    if c[1](e):
                        return b[1](e)
                if el:
                    el[1](e)
            return (t, r)
        if k == 'case':
            v = R.choice('abc')
            ls = list(range(-3, 6))
            R.shuffle(ls)
            br = []
            for _ in range(R.randint(1, 3)):
                br.append(([ls.pop() for _ in range(R.randint(1, 2))], s.block(d - 1, loop=loop)))
            el = s.block(d - 1, loop=loop) if R.random() < 0.5 else None
            t = f'CASE {v} OF ' + ' '.join((f"{', '.join(map(str, l))}: {b[0]}" for l, b in br)) + (f' ELSE {el[0]}' if el else '') + ' END_CASE;'

            def r(e):
                for l, b in br:
                    if e[v] in l:
                        return b[1](e)
                if el:
                    el[1](e)
            return (t, r)
        s.f += 1
        i = f'i{s.f}'
        b = s.block(d - 1, loop=True)

        def body(e):
            e['steps'] += 1
            if e['steps'] > 3000:
                raise Big
            try:
                b[1](e)
            except Cont:
                pass
        if k == 'for':
            lo, hi, st = (R.randint(-3, 3), R.randint(-3, 5), R.choice([1, 1, 2, -1, -2]))
            useb = R.random() < 0.3
            v = R.choice('abc')

            def r(e):
                x = lo
                h = e[v] if useb else hi
                try:
                    while x <= h if st > 0 else x >= h:
                        e[i] = x
                        body(e)
                        x += st
                    e[i] = x
                except Exit:
                    pass
            return (f"FOR {i} := {lo} TO {(v if useb else hi)}{('' if st == 1 else f' BY {st}')} DO {b[0]} END_FOR;", r)
        c = s.cond()
        s.k += 1
        n = R.randint(1, 4)
        if k == 'while':

            def r(e):
                e[i] = 0
                try:
                    while e[i] < n and c[1](e):
                        e[i] += 1
                        body(e)
                except Exit:
                    pass
            return (f'{i} := 0; WHILE {i} < {n} AND {c[0]} DO {i} := {i} + 1; {b[0]} END_WHILE;', r)

        def r(e):
            e[i] = 0
            try:
                while True:
                    e[i] += 1
                    body(e)
                    if e[i] >= n or c[1](e):
                        break
            except Exit:
                pass
        return (f'{i} := 0; REPEAT {i} := {i} + 1; {b[0]} UNTIL {i} >= {n} OR {c[0]} END_REPEAT;', r)


def case(seed):
    s = S(seed)
    b = s.block(4, R.randint(2, 6))
    where = R.choice(['main', 'fb', 'fn'])
    e = dict(a=1, b=0, c=2, log=0, steps=0)
    for j in range(1, s.f + 1):
        e[f'i{j}'] = 0
    n = 2
    try:
        for _ in range(n):
            if where == 'fn':
                for j in range(1, s.f + 1):
                    e[f'i{j}'] = 0
            try:
                b[1](e)
            except Ret:
                pass
    except Big:
        return None
    vs = [f'i{j}' for j in range(1, s.f + 1)]
    decl = f"VAR {' '.join((v + ' : INT;' for v in vs))} END_VAR" if vs else ''
    g = 'VAR_GLOBAL a : INT := 1; b : INT; c : INT := 2; log : DINT; END_VAR\nFUNCTION Tr : BOOL VAR_INPUT n : DINT; r : BOOL; END_VAR log := (log * 7 + n) MOD 1000003; Tr := r; END_FUNCTION\n'
    body = b[0]
    if where == 'main':
        t = g + f'PROGRAM Main {decl} {body} END_PROGRAM'
        p = 'Main.'
    elif where == 'fb':
        t = g + f'FUNCTION_BLOCK Blk {decl} {body} END_FUNCTION_BLOCK PROGRAM Main VAR x : Blk; END_VAR x(); END_PROGRAM'
        p = 'Main.x.'
    else:
        t = g + f'FUNCTION F {decl} {body} END_FUNCTION PROGRAM Main F(); END_PROGRAM'
        p = None
    o = [f'\n=== flow {seed}', t.replace('; ', ';\n'), '@scans 2'] + [f'@then {v} = {e[v]}' for v in ('a', 'b', 'c', 'log')]
    if p:
        o += [f'@then {p}{v} = {e[v]}' for v in vs]
    return '\n'.join(o) + '\n'


with open(sys.argv[3], 'w', encoding='utf8', newline='\n') as f:
    for seed in range(int(sys.argv[1]), int(sys.argv[2])):
        # Without a result it would run too long.
        text = case(seed)
        if text and len(text) <= int(sys.argv[4]):
            f.write(text)
