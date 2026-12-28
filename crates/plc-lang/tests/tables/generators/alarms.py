"""Random alarms in every place where they can stand, with a simulation of its own.

    python alarms.py FROM TO FILE

FROM and TO are seeds. Each scan adds what each alarm shows to a number, so that one wrong scan
makes the number wrong. The simulation reads chapter 9.10 of docs/language.md in its own words: an
alarm remembers since when its signal is there.
"""
import random
import sys

R = random.Random()
SCAN_MS = 10
MODULO = 1000003
WORDS = ['No water', 'It isn$\'t open', 'Too hot', '100 %', 'caf\u00e9', 'x' * 60, 'a, b; c := (d)']


class Declaration:
    """An ALARM in the source: its properties, and the conditions of its call."""

    def __init__(self, number):
        self.name = f'a{number}'
        self.text = R.choice(WORDS)
        self.kind = R.choice([None, 'Error', 'Warning', 'Info'])
        self.asks = R.choice([None, None, True, False])
        self.delay = R.choice([0, 0, 5, 10, 15, 30, -20])
        # Whether the delay stands in the declaration, in the call, or changes.
        self.delay_place = R.choice(['start', 'call', 'both'])
        self.signal = (R.randint(1, 4), R.randint(2, 6), R.randint(0, 3))
        self.ack = (R.randint(1, 3), R.randint(2, 7))
        self.calls = R.choice([1, 1, 1, 2])
        self.pause = R.choice([0, 0, 5])

    def class_name(self):
        return self.kind or 'Error'

    def needs_ack(self):
        return self.class_name() == 'Error' if self.asks is None else self.asks

    def declared(self):
        parts = []
        if R.random() < 0.3:
            parts.append(f"Text := Say{WORDS.index(self.text)}")
        else:
            parts.append(f"Text := '{self.text}'")
        if self.kind:
            parts.append(f"Class := {R.choice(['AlarmClass#', 'AlarmClass.', 'Is'])}{self.kind}")
        if self.asks is not None:
            true = R.choice(['TRUE', 'Two > 1'])
            parts.append(f"NeedsAck := {true if self.asks else 'NOT (' + true + ')'}")
        if self.delay_place != 'call':
            parts.append(f'Delay := T#{self.delay}ms')
        R.shuffle(parts)
        return f"{self.name} : {R.choice(['ALARM', 'alarm', 'Fault'])} := ({', '.join(parts)});"

    def statements(self):
        every, period, above = self.signal
        signal = f'(n + id) / {every} MOD {period} > {above}'
        ack = f'(n + id) / {self.ack[0]} MOD {self.ack[1]} = 0'
        delay = f', Delay := T#{self.delay}ms' if self.delay_place != 'start' else ''
        call = f'{self.name}(Signal := {signal}, Ack := {ack}{delay});'
        # The second call has no parameters, so everything stays as it was.
        text = call + f' {self.name}();' * (self.calls - 1)
        if self.pause:
            text = f'IF n MOD {self.pause} <> 0 THEN {text} END_IF;'
        shows = f'IF {self.name}.Active THEN h := h + 1; END_IF; IF {self.name}.Waiting THEN h := h + 2; END_IF;'
        return f'{text}\nh := h * 5 MOD {MODULO}; {shows}'


class Alarm:
    """One instance."""

    def __init__(self, declaration):
        self.of = declaration
        self.since = None
        self.active = self.waiting = self.pressed = False

    def scan(self, n, number, now):
        of = self.of
        if of.pause and n % of.pause == 0:
            return
        every, period, above = of.signal
        signal = (n + number) // every % period > above
        ack = (n + number) // of.ack[0] % of.ack[1] == 0
        for _ in range(of.calls):
            if ack and not self.pressed:
                self.waiting = False
            self.pressed = ack
            if not signal:
                self.since = None
            elif self.since is None:
                self.since = now
            comes = signal and now - self.since >= of.delay
            if comes and not self.active and of.needs_ack():
                self.waiting = True
            self.active = comes


class Owner:
    """A block or the PROGRAM with alarms: its instances have a number each."""

    def __init__(self, declarations):
        self.declarations = declarations

    def new(self, number):
        return Instance(self, number)


class Instance:
    def __init__(self, owner, number):
        self.number = number
        self.hash = 0
        self.alarms = [Alarm(declaration) for declaration in owner.declarations]

    def scan(self, n, now):
        for alarm in self.alarms:
            alarm.scan(n, self.number, now)
            self.hash = self.hash * 5 % MODULO + alarm.active + 2 * alarm.waiting


def case(seed):
    R.seed(seed)
    count = R.randint(2, 6)
    declarations = [Declaration(number) for number in range(count)]
    cut = R.randint(0, count)
    block, main = Owner(declarations[:cut]), Owner(declarations[cut:])
    scans = R.randint(5, 40)
    low, high = R.choice([(1, 1), (-1, 1), (3, 5)])

    parts = [f"VAR_GLOBAL CONSTANT Say{i} : STRING := '{word}'; END_VAR" for i, word in enumerate(WORDS)]
    parts += [f'VAR_GLOBAL CONSTANT Is{k} : AlarmClass := AlarmClass#{k}; END_VAR' for k in ('Error', 'Warning', 'Info')]
    parts += ['VAR_GLOBAL CONSTANT Two : INT := 2; END_VAR', 'TYPE Fault : ALARM; END_TYPE']
    body = '\n'.join(declaration.statements() for declaration in block.declarations)
    variables = ''.join(f'\nVAR {declaration.declared()} END_VAR' for declaration in block.declarations)
    parts.append(f'FUNCTION_BLOCK B\nVAR_INPUT n, id : DINT; END_VAR VAR h : DINT; END_VAR{variables}\n{body}\nEND_FUNCTION_BLOCK')
    # The own alarms of the PROGRAM can also be global.
    paths = {}
    own = []
    for declaration in main.declarations:
        is_global = R.random() < 0.3
        paths[declaration.name] = declaration.name if is_global else f'Main.{declaration.name}'
        (parts if is_global else own).append(f"VAR{'_GLOBAL' if is_global else ''} {declaration.declared()} END_VAR")
    own += ['VAR n, h : DINT; id : DINT := 7; i : INT; END_VAR', f'VAR one : B; row : ARRAY[{low}..{high}] OF B; END_VAR']
    R.shuffle(own)
    body = '\n'.join(declaration.statements() for declaration in main.declarations)
    calls = f'one(n := n, id := 0); FOR i := {low} TO {high} DO row[i](n := n, id := INT_TO_DINT(i) + 10); END_FOR;'
    parts.append('PROGRAM Main\n' + '\n'.join(own) + f'\nn := n + 1;\n{calls}\n{body}\nEND_PROGRAM')
    R.shuffle(parts)

    instances = {'Main.one': block.new(0)}
    instances.update({f'Main.row[{i}]': block.new(i + 10) for i in range(low, high + 1)})
    program = main.new(7)
    for scan in range(scans):
        for instance in [*instances.values(), program]:
            instance.scan(scan + 1, scan * SCAN_MS)

    lines = [f'\n=== alarms {seed}', *parts, f'@scans {scans}']
    lines += [f'@then {path}.h = {instance.hash}' for path, instance in instances.items()]
    lines.append(f'@then Main.h = {program.hash}')
    alarms = [(f'{path}.{alarm.of.name}', alarm) for path, instance in instances.items() for alarm in instance.alarms]
    alarms += [(paths[alarm.of.name], alarm) for alarm in program.alarms]
    lines.append(f'@alarms {len(alarms)}')
    for path, alarm in alarms:
        text = alarm.of.text.replace("$'", "'")
        lines.append(f'@alarm {path} {alarm.of.class_name()} {text}')
    return '\n'.join(lines) + '\n'


with open(sys.argv[3], 'w', encoding='utf8', newline='\n') as f:
    for seed in range(int(sys.argv[1]), int(sys.argv[2])):
        f.write(case(seed))
