"""Puts one mistake into a program of values.py. Gives the parts, and the code of the error.
"""
import re
MAX = {'SINT': 127, 'USINT': 255, 'INT': 32767, 'UINT': 65535, 'DINT': 2 ** 31 - 1, 'UDINT': 2 ** 32 - 1, 'LINT': 2 ** 63 - 1}
CONST = re.compile('^(VAR(?:_GLOBAL)? CONSTANT )(\\w+) : (SINT|USINT|INT|UINT|DINT|UDINT|LINT)( := )(.*)(; END_VAR)$')
ANY = re.compile('^(VAR(?:_GLOBAL)?(?: CONSTANT)?) (\\w+) : (.*); END_VAR$')


def inject(R, p, l, st, g):
    p = list(p)
    l = list(l)
    st = list(st)

    def pick(rx):
        c = [(L, i, m) for L in (p, l) for i, x in enumerate(L) for m in [rx.match(x)] if m]
        return R.choice(c) if c else None
    k = R.choice(['over', 'name', 'type', 'none', 'bounds', 'length', 'circle', 'kind', 'stmt', 'syntax', 'dup', 'var', 'enumstart', 'member', 'retain', 'zero', 'long', 'enumdup', 'label'])
    if k in ('over', 'name', 'none', 'kind', 'var', 'zero'):
        c = pick(CONST)
        if not c:
            return None
        L, i, m = c
        a, n, t, b, v, z = m.groups()
        if k == 'over':
            L[i] = f'{a}{n} : {t}{b}{t}#{MAX[t]} + {t}#1{z}'
            code = 'E0404'
        if k == 'name':
            L[i] = f'{a}{n} : {t}{b}Nope{z}'
            code = 'E0301'
        if k == 'none':
            L[i] = f'{a}{n} : {t}{z}'
            code = 'E0403'
        if k == 'kind':
            L[i] = f"{a}{n} : {t}{b}'abc'{z}"
            code = 'E0401'
        if k == 'zero':
            L[i] = f'{a}{n} : {t}{b}({v}) / 0{z}'
            code = 'E0410'
        if k == 'var':
            p.append('VAR_GLOBAL changes : INT; END_VAR')
            L[i] = f'{a}{n} : {t}{b}changes{z}'
            code = 'E0403'
        return ((p, l, st), code)
    if k == 'type':
        c = pick(ANY)
        if not c:
            return None
        L, i, m = c
        h, n, t = m.groups()
        s = t.split(' := ', 1)
        L[i] = f"{h} {n} : Nope{(' := ' + s[1] if len(s) > 1 else '')}; END_VAR"
        return ((p, l, st), 'E0305')
    allx = [(L, i) for L in (p, l) for i, x in enumerate(L)]

    def sub(a, b, code, rx=None):
        c = [(L, i) for L, i in allx if a in L[i]]
        if not c:
            return None
        L, i = R.choice(c)
        L[i] = L[i].replace(a, b, 1)
        return ((p, l, st), code)
    if k == 'bounds':
        return sub('ARRAY[', 'ARRAY[5..4, ', 'E0405')
    if k == 'length':
        c = [(L, i) for L, i in allx if re.search('STRING\\[[^\\]]*\\]', L[i])]
        if not c:
            return None
        L, i = R.choice(c)
        L[i] = re.sub('STRING\\[[^\\]]*\\]', 'STRING[300]', L[i], count=1)
        return ((p, l, st), 'E0405')
    if k == 'circle':
        cs = {m.group(2): (i, m) for i, x in enumerate(p) for m in [CONST.match(x)] if m}
        pairs = [(a, b) for a, (i, m) in cs.items() for b in cs if a != b and re.search(f'\\b{b}\\b', m.group(5), re.I)]
        if not pairs:
            return None
        a, b = R.choice(pairs)
        i, m = cs[b]
        p[i] = f'{m.group(1)}{b} : {m.group(3)} := {a}{m.group(6)}'
        return ((p, l, st), 'E0308')
    if k == 'stmt':
        st.insert(R.randint(0, len(st)), 'Nope := 1;')
        return ((p, l, st), 'E0301')
    if k == 'syntax':
        st.insert(R.randint(0, len(st)), 'Main := := 1;')
        return ((p, l, st), 'E0201')
    if k == 'dup':
        c = pick(ANY)
        if not c:
            return None
        L, i, m = c
        L.append(f"{m.group(1).split(' ')[0]} {m.group(2)} : BOOL; END_VAR")
        return ((p, l, st), 'E0302')
    if k == 'enumstart':
        c = [i for i, x in enumerate(p) if re.match('^TYPE \\w+ : \\(', x)]
        if not c:
            return None
        i = R.choice(c)
        p[i] = re.sub('\\)( := \\w+)?; END_TYPE$', ') := nope; END_TYPE', p[i])
        return ((p, l, st), 'E0301')
    # The number is one that no other value has.
    if k == 'enumdup':
        c = [i for i, x in enumerate(p) if re.match('^TYPE \\w+ : \\(', x)]
        if not c:
            return None
        i = R.choice(c)
        p[i] = p[i].replace(' : (', ' : (v0a := -9999, v0A, ', 1)
        return ((p, l, st), 'E0302')
    if k == 'member':
        return sub(' := (m', ' := (nope := 1, m', 'E0412')
    if k == 'retain':
        return sub('CONSTANT ', 'CONSTANT RETAIN ', 'E0309')
    if k == 'long':
        return sub(':= [', ':= [9999(0), ', 'E0406') if False else None
    if k == 'label':
        st.append('CASE 1 OF 1: ; 1: ; END_CASE')
        return ((p, l, st), 'E0409')
