"""Random multi-task programs with an independent Python simulation (section 18 of
docs/design/language.md).

    python tasks.py [FROM TO FILE]

Defaults to `1 121 ../generated/tasks.txt`.

Three kinds of generated cases:
  - disjoint: tasks share no mutable state; emitted with @all_slices so every slice in
    [1, 2, 5, 17, 100, 100000] must produce the exact same variables and outputs, while
    tasks concurrently call shared FUNCTIONs (proving frame isolation) and slow-task TON
    timers use unsaturated PT > every * 10 ms (verifying R-16.5.1 run-start timestamps).
  - shared_sync: tasks share single-writer global structs/scalars, cross-program read-only
    variables (R-16.1.5), and cross-task output reads (R-16.4.3) in priority order
    (R-16.2.2) with @slice 100000 and @warnings ok.
  - shared_multiscan: slow tasks preempted at statement and loop-pass boundaries (@slice 1)
    across five randomized patterns (FOR loops, IF/CASE branches, shared helper FUNCTIONs,
    multi-PROGRAM slow tasks, and two slow tasks competing for the shared slice) with
    mid-run @input_at changes, verifying R-16.2.2, R-16.3.1-R-16.3.2, R-16.4.1-R-16.4.3,
    and R-16.5.1 against an independent Python simulation.
"""
import os
import random
import sys

SCAN_MS = 10
SCAN_NS = SCAN_MS * 1_000_000


def rem(a, b):
    """IEC 61131-3 MOD: sign of the left operand (R-6.4.4)."""
    return (abs(a) % abs(b)) * (1 if a >= 0 else -1)


def wrap_dint(x):
    """32-bit signed wrap-around (R-6.4.2)."""
    x &= 0xFFFFFFFF
    return x - 0x100000000 if x >= 0x80000000 else x


def wrap_int(x):
    """16-bit signed wrap-around (R-6.4.2)."""
    x &= 0xFFFF
    return x - 0x10000 if x >= 0x8000 else x


class TonSim:
    """Independent TON timer model (constant PT > 0, milliseconds)."""

    def __init__(self, pt_ms):
        self.pt = pt_ms
        self.running = False
        self.start_ms = 0
        self.et = 0
        self.q = False

    def call(self, inp, now_ms):
        if not inp:
            self.running = False
            self.et = 0
            self.q = False
        elif not self.running:
            self.running = True
            self.start_ms = now_ms
            self.et = 0
            self.q = self.pt <= 0
        else:
            elapsed = max(0, now_ms - self.start_ms)
            self.et = min(elapsed, self.pt)
            self.q = elapsed >= self.pt


class RTrigSim:
    """Independent R_TRIG model."""

    def __init__(self):
        self.prev = False
        self.q = False

    def call(self, clk):
        self.q = bool(clk) and not self.prev
        self.prev = bool(clk)


class CtuSim:
    """Independent CTU model."""

    def __init__(self, pv):
        self.pv = pv
        self.prev_cu = False
        self.cv = 0
        self.q = False

    def call(self, cu, reset):
        if reset:
            self.cv = 0
        elif cu and not self.prev_cu and self.cv < 32767:
            self.cv += 1
        self.prev_cu = bool(cu)
        self.q = self.cv >= self.pv


class StepperSim:
    """Independent model of user FUNCTION_BLOCK Stepper."""

    def __init__(self):
        self.prev = 0
        self.total = 0

    def call(self, step):
        self.total = wrap_dint(self.total + step + self.prev)
        self.prev = step


def helper_mix(a, b, k1, k2):
    t1 = wrap_dint(a * k1 + 3)
    t2 = wrap_dint(b * k2 - 1)
    return wrap_dint(rem(t1 + t2, 997))


def helper_fold(acc, x, k3):
    tmp = wrap_dint(rem(x * k3 + 5, 251))
    return wrap_dint(rem(acc + tmp, 100003))


def worst_case_slice1_fits(slow_tasks, scans):
    """Conservatively verifies that with 1 mark per scan shared among all slow tasks,
    no slow task ever misses a start (left_out == 0) and every slow task finishes
    strictly before `scans` ends."""
    ordered = sorted(range(len(slow_tasks)), key=lambda i: (slow_tasks[i][0], i))
    rem_marks = [0] * len(slow_tasks)
    for tick in range(scans):
        for i in ordered:
            every, marks = slow_tasks[i]
            if tick % every == 0:
                if rem_marks[i] > 0:
                    return False
                rem_marks[i] = marks
        for i in ordered:
            if rem_marks[i] > 0:
                rem_marks[i] -= 1
                break
    return all(m == 0 for m in rem_marks)


# ----------------------------------------------------------------------------
# Mode 1: Disjoint tasks (@all_slices)
# ----------------------------------------------------------------------------

def gen_disjoint(seed):
    r = random.Random(seed * 1009 + 17)
    k1 = r.randint(2, 7)
    k2 = r.randint(2, 7)
    k3 = r.randint(2, 6)
    in0 = r.randint(1, 50)
    in1 = r.randint(1, 50)

    compact = (seed % 3 == 0)
    num_tasks = r.randint(2, 3) if compact else r.randint(2, 4)
    num_fast = 1 if num_tasks == 2 else r.randint(1, 2)

    avail_bits = list(range(8))
    r.shuffle(avail_bits)
    avail_words = [64, 66, 68, 70]
    r.shuffle(avail_words)

    tasks = []
    prog_counter = 0

    for t_idx in range(num_tasks):
        is_fast = t_idx < num_fast
        num_progs = 1 if (compact and not is_fast) else r.randint(1, 2)
        t_name = f"t{t_idx}"
        out_bit = avail_bits.pop()
        out_word = avail_words.pop() if (not compact and r.random() < 0.6) else None

        progs = []
        task_marks = 0
        for p_slot in range(num_progs):
            prog_counter += 1
            p_name = f"P{prog_counter}"
            base = r.randint(1, 9)
            use_mix = True if (p_slot == 0) else (r.random() < 0.5)
            use_fold = (not compact or is_fast) and r.random() < 0.6
            use_struct = (not compact or is_fast) and r.random() < 0.6
            use_array = (not compact or is_fast) and r.random() < 0.6
            fb_kind = "none"
            if not compact or is_fast:
                fb_kind = r.choice(["ton", "ctu", "rtrig", "stepper", "none"])
            elif p_slot == 0 and r.random() < 0.5:
                fb_kind = r.choice(["rtrig", "ctu"])
            ctu_pv = r.randint(2, 3)

            marks = 1
            if use_mix:
                marks += 4
            if use_fold:
                marks += 3
            if use_struct:
                marks += 2
            if use_array:
                marks += 2
            if fb_kind == "stepper":
                marks += 3
            elif fb_kind in ("ton", "ctu", "rtrig"):
                marks += 2
            if p_slot == 0:
                marks += 1
                if out_word is not None:
                    marks += 1
            if p_slot > 0:
                marks += 1
            task_marks += marks

            progs.append({
                "name": p_name,
                "base": base,
                "use_mix": use_mix,
                "use_fold": use_fold,
                "use_struct": use_struct,
                "use_array": use_array,
                "fb_kind": fb_kind,
                "pt_ms": 20,  # finalized below once task `every` is chosen
                "ctu_pv": ctu_pv,
                "out_bit": out_bit if p_slot == 0 else None,
                "out_word": out_word if p_slot == 0 else None,
            })

        tasks.append({
            "name": t_name,
            "is_fast": is_fast,
            "every": 1,
            "marks": task_marks + 1,
            "progs": progs,
        })

    slow_list = [t for t in tasks if not t["is_fast"]]
    total_slow_marks = sum(t["marks"] for t in slow_list)
    if compact and total_slow_marks <= 5:
        for i, t in enumerate(slow_list):
            t["every"] = min(6, total_slow_marks + 1 + i)
        max_every = max(t["every"] for t in slow_list)
        scans = max(8, max_every + total_slow_marks + 2)
    else:
        base_every = max(6, total_slow_marks + 2)
        for i, t in enumerate(slow_list):
            t["every"] = base_every + i * r.randint(2, 4)
        max_every = max(t["every"] for t in slow_list)
        scans = max_every + total_slow_marks + 3

    slow_spec = [(t["every"], t["marks"]) for t in slow_list]
    while not worst_case_slice1_fits(slow_spec, scans):
        for t in slow_list:
            t["every"] += 2
        slow_spec = [(t["every"], t["marks"]) for t in slow_list]
        scans = max(t["every"] for t in slow_list) + total_slow_marks + 3

    # Choose TON PT AFTER task periods are fixed: for slow tasks, pick PT > every * 10 ms
    # so run 2 has unsaturated ET = every * 10 ms (proving R-16.5.1 run-start timestamps!).
    for t in tasks:
        for p in t["progs"]:
            if t["every"] == 1:
                p["pt_ms"] = r.choice([20, 30, 40])
            else:
                p["pt_ms"] = t["every"] * SCAN_MS + r.choice([10, 20, 30, 50])

    r.shuffle(tasks)

    parts = [
        "TYPE Sample : STRUCT a : DINT; b : DINT; END_STRUCT; END_TYPE",
        (
            "FUNCTION Mix : DINT\n"
            "VAR_INPUT a, b : DINT; END_VAR\n"
            "VAR t1, t2 : DINT; END_VAR\n"
            f"t1 := a * {k1} + 3;\n"
            f"t2 := b * {k2} - 1;\n"
            "Mix := (t1 + t2) MOD 997;\n"
            "END_FUNCTION"
        ),
        (
            "FUNCTION Fold\n"
            "VAR_IN_OUT acc : DINT; END_VAR\n"
            "VAR_INPUT x : DINT; END_VAR\n"
            "VAR tmp : DINT; END_VAR\n"
            f"tmp := (x * {k3} + 5) MOD 251;\n"
            "acc := (acc + tmp) MOD 100003;\n"
            "END_FUNCTION"
        ),
        (
            "FUNCTION_BLOCK Stepper\n"
            "VAR_INPUT step : DINT; END_VAR\n"
            "VAR_OUTPUT total : DINT; END_VAR\n"
            "VAR prev : DINT; END_VAR\n"
            "total := total + step + prev;\n"
            "prev := step;\n"
            "END_FUNCTION_BLOCK"
        ),
    ]

    for t in tasks:
        for p in t["progs"]:
            decls = ["n, acc, last : DINT;"]
            stmts = ["n := n + 1;"]
            if p["use_mix"]:
                stmts.append(f"last := Mix(n + {p['base']}, BYTE_TO_DINT(%IB0) + {in1 % 7});")
            else:
                stmts.append(f"last := n * {p['base']} + BYTE_TO_DINT(%IB1);")
            if p["use_fold"]:
                stmts.append("Fold(acc, last);")
            else:
                stmts.append("acc := (acc + last) MOD 100003;")
            if p["use_struct"]:
                decls.append("s : Sample;")
                stmts.append("s.a := last;")
                stmts.append("s.b := (s.b + s.a) MOD 100003;")
            if p["use_array"]:
                decls.append("arr : ARRAY[0..3] OF DINT;")
                stmts.append("arr[n MOD 4] := last;")
                stmts.append("acc := (acc + arr[(n + 1) MOD 4]) MOD 100003;")
            if p["fb_kind"] == "ton":
                decls.append("tm : TON; tq : DINT;")
                stmts.append(f"tm(IN := n >= 1, PT := T#{p['pt_ms']}ms);")
                stmts.append("IF tm.Q THEN tq := tq + 1; END_IF;")
            elif p["fb_kind"] == "ctu":
                decls.append("ct : CTU; cq : DINT;")
                stmts.append(f"ct(CU := n MOD 2 = 1, R := FALSE, PV := {p['ctu_pv']});")
                stmts.append("IF ct.Q THEN cq := cq + 1; END_IF;")
            elif p["fb_kind"] == "rtrig":
                decls.append("rt : R_TRIG; rq : DINT;")
                stmts.append("rt(CLK := n MOD 2 = 1);")
                stmts.append("IF rt.Q THEN rq := rq + 1; END_IF;")
            elif p["fb_kind"] == "stepper":
                decls.append("st : Stepper;")
                stmts.append("st(step := last MOD 50);")
            if p["out_bit"] is not None:
                stmts.append(f"%QX0.{p['out_bit']} := (acc MOD 2) <> 0;")
            if p["out_word"] is not None:
                decls.append(f"aw AT %QW{p['out_word']} : INT;")
                stmts.append("aw := DINT_TO_INT(acc MOD 30000);")

            parts.append(
                f"PROGRAM {p['name']}\nVAR\n"
                + "\n".join(decls)
                + "\nEND_VAR\n"
                + "\n".join(stmts)
                + "\nEND_PROGRAM"
            )

    state = {}
    for t in tasks:
        for p in t["progs"]:
            state[p["name"]] = {
                "n": 0,
                "acc": 0,
                "last": 0,
                "sa": 0,
                "sb": 0,
                "arr": [0, 0, 0, 0],
                "ton": TonSim(p["pt_ms"]) if p["fb_kind"] == "ton" else None,
                "tq": 0,
                "ctu": CtuSim(p["ctu_pv"]) if p["fb_kind"] == "ctu" else None,
                "cq": 0,
                "rtrig": RTrigSim() if p["fb_kind"] == "rtrig" else None,
                "rq": 0,
                "stepper": StepperSim() if p["fb_kind"] == "stepper" else None,
            }

    out_bytes = [0] * 80
    ordered = sorted(range(len(tasks)), key=lambda i: (tasks[i]["every"], i))
    for tick in range(scans):
        now_ms = tick * SCAN_MS
        for i in ordered:
            t = tasks[i]
            if tick % t["every"] != 0:
                continue
            for p in t["progs"]:
                st = state[p["name"]]
                st["n"] += 1
                n = st["n"]
                if p["use_mix"]:
                    st["last"] = helper_mix(n + p["base"], in0 + (in1 % 7), k1, k2)
                else:
                    st["last"] = wrap_dint(n * p["base"] + in1)
                if p["use_fold"]:
                    st["acc"] = helper_fold(st["acc"], st["last"], k3)
                else:
                    st["acc"] = rem(wrap_dint(st["acc"] + st["last"]), 100003)
                if p["use_struct"]:
                    st["sa"] = st["last"]
                    st["sb"] = rem(wrap_dint(st["sb"] + st["sa"]), 100003)
                if p["use_array"]:
                    st["arr"][rem(n, 4)] = st["last"]
                    st["acc"] = rem(wrap_dint(st["acc"] + st["arr"][rem(n + 1, 4)]), 100003)
                if p["fb_kind"] == "ton":
                    st["ton"].call(n >= 1, now_ms)
                    if st["ton"].q:
                        st["tq"] += 1
                elif p["fb_kind"] == "ctu":
                    st["ctu"].call(rem(n, 2) == 1, False)
                    if st["ctu"].q:
                        st["cq"] += 1
                elif p["fb_kind"] == "rtrig":
                    st["rtrig"].call(rem(n, 2) == 1)
                    if st["rtrig"].q:
                        st["rq"] += 1
                elif p["fb_kind"] == "stepper":
                    st["stepper"].call(rem(st["last"], 50))
                if p["out_bit"] is not None:
                    bit = p["out_bit"]
                    if rem(st["acc"], 2) != 0:
                        out_bytes[0] |= 1 << bit
                    else:
                        out_bytes[0] &= ~(1 << bit)
                if p["out_word"] is not None:
                    w = wrap_int(rem(st["acc"], 30000)) & 0xFFFF
                    out_bytes[p["out_word"]] = w & 0xFF
                    out_bytes[p["out_word"] + 1] = (w >> 8) & 0xFF

    lines = [f"\n=== tasks disjoint {seed}", *parts]
    for t in tasks:
        progs_str = " ".join(p["name"] for p in t["progs"])
        lines.append(f"@task {t['name']} {t['every']} {progs_str}")
    lines.append(f"@input 0 {in0}")
    lines.append(f"@input 1 {in1}")
    lines.append(f"@scans {scans}")
    lines.append("@all_slices")
    lines.append("@warnings ok")
    for t in tasks:
        for p in t["progs"]:
            pn = p["name"]
            st = state[pn]
            lines.append(f"@then {pn}.n = {st['n']}")
            lines.append(f"@then {pn}.acc = {st['acc']}")
            lines.append(f"@then {pn}.last = {st['last']}")
            if p["use_struct"]:
                lines.append(f"@then {pn}.s.a = {st['sa']}")
                lines.append(f"@then {pn}.s.b = {st['sb']}")
            if p["use_array"]:
                for idx in range(4):
                    lines.append(f"@then {pn}.arr[{idx}] = {st['arr'][idx]}")
            if p["fb_kind"] == "ton":
                lines.append(f"@then {pn}.tq = {st['tq']}")
                lines.append(f"@then {pn}.tm.ET = {st['ton'].et * 1_000_000}ns")
            elif p["fb_kind"] == "ctu":
                lines.append(f"@then {pn}.ct.CV = {st['ctu'].cv}")
                lines.append(f"@then {pn}.cq = {st['cq']}")
            elif p["fb_kind"] == "rtrig":
                lines.append(f"@then {pn}.rq = {st['rq']}")
            elif p["fb_kind"] == "stepper":
                lines.append(f"@then {pn}.st.total = {st['stepper'].total}")
            if p["out_word"] is not None:
                val = wrap_int(out_bytes[p["out_word"]] | (out_bytes[p["out_word"] + 1] << 8))
                lines.append(f"@then {pn}.aw = {val}")
    lines.append(f"@output 0 {out_bytes[0]}")
    for w in sorted(set(p["out_word"] for t in tasks for p in t["progs"] if p["out_word"] is not None)):
        lines.append(f"@output {w} {out_bytes[w]}")
        lines.append(f"@output {w + 1} {out_bytes[w + 1]}")
    return "\n".join(lines) + "\n"


# ----------------------------------------------------------------------------
# Mode 2: Shared state, synchronous priority order (@slice 100000, @warnings ok)
# ----------------------------------------------------------------------------

def gen_shared_sync(seed):
    r = random.Random(seed * 2027 + 53)
    num_tasks = r.randint(2, 3)
    everys = [1] + [r.randint(1, 6) for _ in range(num_tasks - 1)]
    r.shuffle(everys)
    scans = r.randint(8, 16)
    in0 = r.randint(1, 40)

    tasks = []
    prog_counter = 0
    for t_idx in range(num_tasks):
        num_progs = r.randint(1, 2)
        progs = []
        for _ in range(num_progs):
            prog_counter += 1
            progs.append({
                "name": f"P{prog_counter}",
                "mult": r.randint(2, 7),
                "bias": r.randint(1, 13),
            })
        tasks.append({
            "name": f"t{t_idx}",
            "every": everys[t_idx],
            "out_byte": t_idx,
            "progs": progs,
        })

    parts = [
        "TYPE Packet : STRUCT seq : DINT; val : DINT; tag : DINT; END_STRUCT; END_TYPE",
        "VAR_GLOBAL\n"
        + "\n".join(
            f"    G_Pkt{i} : Packet;\n    G_Val{i} : DINT;"
            for i in range(num_tasks)
        )
        + "\nEND_VAR",
    ]

    all_progs = [(t_idx, p) for t_idx, t in enumerate(tasks) for p in t["progs"]]
    prog_reads_prog = {}
    for idx, (t_idx, p) in enumerate(all_progs):
        _, other_p = all_progs[(idx + 1) % len(all_progs)]
        prog_reads_prog[p["name"]] = other_p["name"]

    for t_idx, t in enumerate(tasks):
        peer_task = (t_idx + 1) % num_tasks
        for p_slot, p in enumerate(t["progs"]):
            other_prog = prog_reads_prog[p["name"]]
            decls = [
                "count, acc, seen_out, seen_prog : DINT;",
                "snap : Packet;",
            ]
            stmts = [
                "count := count + 1;",
                f"snap := G_Pkt{peer_task};",
                f"seen_out := BYTE_TO_DINT(%QB{peer_task});",
                f"seen_prog := {other_prog}.count;",
                f"acc := (acc + snap.seq * 3 + snap.val + snap.tag + G_Val{peer_task} + seen_out + seen_prog + BYTE_TO_DINT(%IB0)) MOD 100003;",
            ]
            if p_slot == 0:
                decls.append("local_pkt : Packet;")
                stmts.extend([
                    "local_pkt.seq := count;",
                    f"local_pkt.val := (count * {p['mult']} + {p['bias']}) MOD 503;",
                    "local_pkt.tag := (acc + local_pkt.val) MOD 251;",
                    f"G_Pkt{t_idx} := local_pkt;",
                    f"G_Val{t_idx} := (G_Val{t_idx} + count + {p['bias']}) MOD 997;",
                    f"%QB{t['out_byte']} := DINT_TO_BYTE((acc + count) MOD 251);",
                ])
            parts.append(
                f"PROGRAM {p['name']}\nVAR\n"
                + "\n".join(decls)
                + "\nEND_VAR\n"
                + "\n".join(stmts)
                + "\nEND_PROGRAM"
            )

    g_pkt = [{"seq": 0, "val": 0, "tag": 0} for _ in range(num_tasks)]
    g_val = [0] * num_tasks
    io_out = [0] * 80
    p_state = {
        p["name"]: {"count": 0, "acc": 0, "seen_out": 0, "seen_prog": 0}
        for _, p in all_progs
    }

    ordered = sorted(range(num_tasks), key=lambda i: (tasks[i]["every"], i))
    for tick in range(scans):
        for t_idx in ordered:
            t = tasks[t_idx]
            if tick % t["every"] != 0:
                continue
            task_out = list(io_out)
            peer_task = (t_idx + 1) % num_tasks
            for p_slot, p in enumerate(t["progs"]):
                st = p_state[p["name"]]
                other_prog = prog_reads_prog[p["name"]]
                st["count"] += 1
                snap = dict(g_pkt[peer_task])
                st["seen_out"] = task_out[peer_task]
                st["seen_prog"] = p_state[other_prog]["count"]
                st["acc"] = rem(
                    st["acc"]
                    + snap["seq"] * 3
                    + snap["val"]
                    + snap["tag"]
                    + g_val[peer_task]
                    + st["seen_out"]
                    + st["seen_prog"]
                    + in0,
                    100003,
                )
                if p_slot == 0:
                    loc_seq = st["count"]
                    loc_val = rem(st["count"] * p["mult"] + p["bias"], 503)
                    loc_tag = rem(st["acc"] + loc_val, 251)
                    g_pkt[t_idx] = {"seq": loc_seq, "val": loc_val, "tag": loc_tag}
                    g_val[t_idx] = rem(g_val[t_idx] + st["count"] + p["bias"], 997)
                    task_out[t["out_byte"]] = rem(st["acc"] + st["count"], 251) & 0xFF
            io_out[t["out_byte"]] = task_out[t["out_byte"]]

    lines = [f"\n=== tasks shared sync {seed}", *parts]
    for t in tasks:
        progs_str = " ".join(p["name"] for p in t["progs"])
        lines.append(f"@task {t['name']} {t['every']} {progs_str}")
    lines.append(f"@input 0 {in0}")
    lines.append("@slice 100000")
    lines.append(f"@scans {scans}")
    lines.append("@warnings ok")
    for i in range(num_tasks):
        lines.append(f"@then G_Pkt{i}.seq = {g_pkt[i]['seq']}")
        lines.append(f"@then G_Pkt{i}.val = {g_pkt[i]['val']}")
        lines.append(f"@then G_Pkt{i}.tag = {g_pkt[i]['tag']}")
        lines.append(f"@then G_Val{i} = {g_val[i]}")
    for _, p in all_progs:
        pn = p["name"]
        st = p_state[pn]
        lines.append(f"@then {pn}.count = {st['count']}")
        lines.append(f"@then {pn}.acc = {st['acc']}")
        lines.append(f"@then {pn}.seen_out = {st['seen_out']}")
        lines.append(f"@then {pn}.seen_prog = {st['seen_prog']}")
    for t in tasks:
        b = t["out_byte"]
        lines.append(f"@output {b} {io_out[b]}")
    return "\n".join(lines) + "\n"


# ----------------------------------------------------------------------------
# Mode 3: Multi-scan slow-task preemption (@slice 1, @warnings ok)
# Five randomized patterns: FOR loops, IF/CASE branches, shared helper FUNCTIONs,
# multi-PROGRAM slow tasks, and two slow tasks competing for the same slice.
# ----------------------------------------------------------------------------

def _multiscan_for_loop(seed, r):
    c1, c2 = r.randint(2, 8), r.randint(1, 15)
    m1, b1 = r.randint(3, 9), r.randint(1, 20)
    in0, in1 = r.randint(10, 80), r.randint(90, 180)
    loop_k = r.randint(2, 4)
    # Slow has: 3 setup stmts + FOR (1 header + loop_k * 2 body stmts) + 4 finish stmts.
    slow_marks = 3 + 1 + loop_k * 2 + 4
    slow_every = slow_marks + r.randint(3, 6)
    scans = slow_every + slow_marks + r.randint(2, 4)
    slow_first = r.random() < 0.5

    st_src = f"""TYPE Packet : STRUCT seq : DINT; val : DINT; chk : DINT; END_STRUCT; END_TYPE
VAR_GLOBAL
    G_Tick : DINT;
    G_Pkt : Packet;
END_VAR
PROGRAM Fast
VAR
    step, seen_changes : DINT;
    prev_out, cur_out : BYTE;
    loc : Packet;
END_VAR
step := step + 1;
G_Tick := step * {c1} + {c2};
loc.seq := step;
loc.val := step * {m1} + {b1};
loc.chk := loc.seq * {m1} + {b1};
G_Pkt := loc;
%QB0 := DINT_TO_BYTE((step * 3 + BYTE_TO_DINT(%IB0)) MOD 251);
cur_out := %QB1;
IF cur_out <> prev_out THEN
    seen_changes := seen_changes + 1;
    prev_out := cur_out;
END_IF;
END_PROGRAM
PROGRAM Slow
VAR
    i : INT;
    snap : Packet;
    in_start, in_end, out_start, out_end : BYTE;
    t_start, t_end : TIME;
    torn : BOOL;
    iters, g_after : DINT;
    pass_ticks : ARRAY[1..{loop_k}] OF DINT;
END_VAR
in_start := %IB0;
out_start := %QB0;
t_start := TIME();
FOR i := 1 TO {loop_k} DO
    snap := G_Pkt;
    pass_ticks[i] := G_Tick;
END_FOR;
IF snap.val <> snap.seq * {m1} + {b1} OR snap.val <> snap.chk THEN torn := TRUE; END_IF;
iters := iters + {loop_k};
in_end := %IB0;
out_end := %QB0;
t_end := TIME();
%QB1 := DINT_TO_BYTE((BYTE_TO_DINT(in_end) + BYTE_TO_DINT(out_end) + iters) MOD 251);
g_after := G_Tick;
END_PROGRAM"""

    # Independent Python simulation: Slow runs 1 mark per scan at @slice 1.
    # Mark sequence of Slow:
    #   0: in_start := %IB0
    #   1: out_start := %QB0
    #   2: t_start := TIME()
    #   3: FOR header
    #   For each p in 0..loop_k-1:
    #     4 + 2*p:     snap := G_Pkt
    #     4 + 2*p + 1: pass_ticks[p+1] := G_Tick
    #   after = 4 + 2*loop_k:
    #     after + 0: IF ... (false)
    #     after + 1: iters := iters + loop_k
    #     after + 2: in_end := %IB0
    #     after + 3: out_end := %QB0
    #     after + 4: t_end := TIME()
    #     after + 5: %QB1 := ...
    #     after + 6: g_after := G_Tick  (final stmt -> commits %QB1!)
    total_marks = 4 + 2 * loop_k + 7
    slow_every = total_marks + r.randint(3, 6)
    scans = slow_every + total_marks + r.randint(2, 4)

    g_tick = 0
    g_pkt = {"seq": 0, "val": 0, "chk": 0}
    io_in = in0
    io_out = [0, 0]

    fast_step = 0
    fast_seen = 0
    fast_prev = 0

    slow_open = False
    slow_pc = 0
    slow_in = 0
    slow_out = [0, 0]
    slow_now = 0
    in_start = in_end = out_start = out_end = 0
    t_start = t_end = 0
    iters = g_after = 0
    pass_ticks = [0] * loop_k
    snap = {"seq": 0, "val": 0, "chk": 0}

    for tick in range(scans):
        if tick == 0:
            io_in = in0
        elif tick == 1:
            io_in = in1
        now_ns = tick * SCAN_NS

        fast_step += 1
        g_tick = fast_step * c1 + c2
        g_pkt = {"seq": fast_step, "val": fast_step * m1 + b1, "chk": fast_step * m1 + b1}
        io_out[0] = ((fast_step * 3 + io_in) % 251) & 0xFF
        if io_out[1] != fast_prev:
            fast_seen += 1
            fast_prev = io_out[1]

        if tick % slow_every == 0 and not slow_open:
            slow_open = True
            slow_pc = 0
            slow_in = io_in
            slow_out = list(io_out)
            slow_now = now_ns

        if slow_open:
            after = 4 + 2 * loop_k
            if slow_pc == 0:
                in_start = slow_in
            elif slow_pc == 1:
                out_start = slow_out[0]
            elif slow_pc == 2:
                t_start = slow_now
            elif slow_pc == 3:
                pass  # FOR setup
            elif 4 <= slow_pc < after:
                off = slow_pc - 4
                idx = off // 2
                if off % 2 == 0:
                    snap = dict(g_pkt)
                else:
                    pass_ticks[idx] = g_tick
            elif slow_pc == after:
                pass  # IF check (always false)
            elif slow_pc == after + 1:
                iters += loop_k
            elif slow_pc == after + 2:
                in_end = slow_in
            elif slow_pc == after + 3:
                out_end = slow_out[0]
            elif slow_pc == after + 4:
                t_end = slow_now
            elif slow_pc == after + 5:
                slow_out[1] = ((in_end + out_end + iters) % 251) & 0xFF
            elif slow_pc == after + 6:
                g_after = g_tick
            slow_pc += 1
            if slow_pc == total_marks:
                io_out[1] = slow_out[1]
                slow_open = False

    lines = [f"\n=== tasks shared multiscan for {seed}", st_src]
    if slow_first:
        lines.append(f"@task slow {slow_every} Slow")
        lines.append("@task fast 1 Fast")
    else:
        lines.append("@task fast 1 Fast")
        lines.append(f"@task slow {slow_every} Slow")
    lines.append(f"@input_at 1 0 {in0}")
    lines.append(f"@input_at 2 0 {in1}")
    lines.append("@slice 1")
    lines.append(f"@scans {scans}")
    lines.append("@warnings ok")
    lines.append(f"@then Fast.step = {fast_step}")
    lines.append(f"@then Fast.seen_changes = {fast_seen}")
    lines.append(f"@then Slow.in_start = {in_start}")
    lines.append(f"@then Slow.in_end = {in_end}")
    lines.append(f"@then Slow.out_start = {out_start}")
    lines.append(f"@then Slow.out_end = {out_end}")
    lines.append(f"@then Slow.t_start = {t_start}ns")
    lines.append(f"@then Slow.t_end = {t_end}ns")
    lines.append("@then Slow.torn = FALSE")
    lines.append(f"@then Slow.iters = {iters}")
    lines.append(f"@then Slow.g_after = {g_after}")
    for i in range(loop_k):
        lines.append(f"@then Slow.pass_ticks[{i + 1}] = {pass_ticks[i]}")
    lines.append(f"@output 0 {io_out[0]}")
    lines.append(f"@output 1 {io_out[1]}")
    return "\n".join(lines) + "\n"


def _multiscan_if_case(seed, r):
    m1, b1 = r.randint(2, 8), r.randint(1, 15)
    in0, in1 = r.randint(5, 70), r.randint(100, 190)
    thresh = r.randint(20, 60)
    slow_every = r.randint(17, 21)
    scans = slow_every * 2 + 18

    st_src = f"""TYPE Packet : STRUCT seq : DINT; val : DINT; chk : DINT; END_STRUCT; END_TYPE
VAR_GLOBAL
    G_Pkt : Packet;
END_VAR
PROGRAM Fast
VAR
    step, seen_changes : DINT;
    prev_out, cur_out : BYTE;
    loc : Packet;
END_VAR
step := step + 1;
loc.seq := step;
loc.val := step * {m1} + {b1};
loc.chk := loc.seq * {m1} + {b1};
G_Pkt := loc;
%QB0 := DINT_TO_BYTE((step * 5 + BYTE_TO_DINT(%IB0)) MOD 251);
cur_out := %QB1;
IF cur_out <> prev_out THEN
    seen_changes := seen_changes + 1;
    prev_out := cur_out;
END_IF;
END_PROGRAM
PROGRAM Slow
VAR
    runs, branch_acc : DINT;
    snap : Packet;
    in_start, in_end, out_start, out_end : BYTE;
    t_start, t_end : TIME;
    torn : BOOL;
END_VAR
runs := runs + 1;
in_start := %IB0;
out_start := %QB0;
t_start := TIME();
IF BYTE_TO_DINT(in_start) < {thresh} THEN
    snap := G_Pkt;
    branch_acc := branch_acc + 10;
ELSIF BYTE_TO_DINT(in_start) < 120 THEN
    snap := G_Pkt;
    branch_acc := branch_acc + 20;
ELSE
    snap := G_Pkt;
    branch_acc := branch_acc + 30;
END_IF;
IF snap.val <> snap.seq * {m1} + {b1} OR snap.val <> snap.chk THEN torn := TRUE; END_IF;
CASE runs MOD 3 OF
    1: branch_acc := branch_acc + 1;
    2: branch_acc := branch_acc + 2;
ELSE
    branch_acc := branch_acc + 3;
END_CASE;
in_end := %IB0;
out_end := %QB0;
t_end := TIME();
%QB1 := DINT_TO_BYTE((branch_acc + BYTE_TO_DINT(in_end) + BYTE_TO_DINT(out_end)) MOD 251);
END_PROGRAM"""

    # Every run of Slow finishes well before slow_every (at most ~12 marks < 14..18) and
    # before `scans`. All checked quantities depend only on run-start snapshots and branch logic!
    io_in = in0
    io_out = [0, 0]
    fast_step = 0
    fast_seen = 0
    fast_prev = 0
    slow_runs = 0
    branch_acc = 0
    in_start = in_end = out_start = out_end = 0
    t_start = t_end = 0
    pending_out1 = None
    commit_at = -1

    for tick in range(scans):
        if tick == 0:
            io_in = in0
        elif tick == 1:
            io_in = in1
        now_ns = tick * SCAN_NS

        fast_step += 1
        io_out[0] = ((fast_step * 5 + io_in) % 251) & 0xFF
        if pending_out1 is not None and tick >= commit_at:
            io_out[1] = pending_out1
            pending_out1 = None
        if io_out[1] != fast_prev:
            fast_seen += 1
            fast_prev = io_out[1]

        if tick % slow_every == 0:
            slow_runs += 1
            in_start = in_end = io_in
            out_start = out_end = io_out[0]
            t_start = t_end = now_ns
            if in_start < thresh:
                branch_acc += 10
            elif in_start < 120:
                branch_acc += 20
            else:
                branch_acc += 30
            m = slow_runs % 3
            branch_acc += 1 if m == 1 else (2 if m == 2 else 3)
            pending_out1 = ((branch_acc + in_end + out_end) % 251) & 0xFF
            # Commits strictly after at least 1 scan (well before slow_every).
            commit_at = tick + 1

    if pending_out1 is not None:
        io_out[1] = pending_out1

    lines = [
        f"\n=== tasks shared multiscan if_case {seed}",
        st_src,
        "@task fast 1 Fast",
        f"@task slow {slow_every} Slow",
        f"@input_at 1 0 {in0}",
        f"@input_at 2 0 {in1}",
        "@slice 1",
        f"@scans {scans}",
        "@warnings ok",
        f"@then Fast.step = {fast_step}",
        f"@then Fast.seen_changes = {fast_seen}",
        f"@then Slow.runs = {slow_runs}",
        f"@then Slow.branch_acc = {branch_acc}",
        f"@then Slow.in_start = {in_start}",
        f"@then Slow.in_end = {in_end}",
        f"@then Slow.out_start = {out_start}",
        f"@then Slow.out_end = {out_end}",
        f"@then Slow.t_start = {t_start}ns",
        f"@then Slow.t_end = {t_end}ns",
        "@then Slow.torn = FALSE",
        f"@output 0 {io_out[0]}",
        f"@output 1 {io_out[1]}",
    ]
    return "\n".join(lines) + "\n"


def _multiscan_shared_fn(seed, r):
    k1, k2, k3 = r.randint(2, 6), r.randint(2, 6), r.randint(2, 5)
    m1, b1 = r.randint(2, 7), r.randint(1, 15)
    in0, in1 = r.randint(10, 75), r.randint(85, 160)
    # Slow calls Mix (4 marks) + Fold (3 marks) + 8 stmts = ~15 marks -> every >= 18.
    slow_every = r.randint(18, 22)
    scans = slow_every + 18

    st_src = f"""TYPE Packet : STRUCT seq : DINT; val : DINT; chk : DINT; END_STRUCT; END_TYPE
VAR_GLOBAL
    G_Pkt : Packet;
END_VAR
FUNCTION Mix : DINT
VAR_INPUT a, b : DINT; END_VAR
VAR t1, t2 : DINT; END_VAR
t1 := a * {k1} + 3;
t2 := b * {k2} - 1;
Mix := (t1 + t2) MOD 997;
END_FUNCTION
FUNCTION Fold
VAR_IN_OUT acc : DINT; END_VAR
VAR_INPUT x : DINT; END_VAR
VAR tmp : DINT; END_VAR
tmp := (x * {k3} + 5) MOD 251;
acc := (acc + tmp) MOD 100003;
END_FUNCTION
PROGRAM Fast
VAR
    step, acc : DINT;
    loc : Packet;
END_VAR
step := step + 1;
loc.seq := step;
loc.val := step * {m1} + {b1};
loc.chk := loc.seq * {m1} + {b1};
G_Pkt := loc;
Fold(acc, Mix(step, BYTE_TO_DINT(%IB0)));
%QB0 := DINT_TO_BYTE((step * 7 + BYTE_TO_DINT(%IB0)) MOD 251);
END_PROGRAM
PROGRAM Slow
VAR
    runs, acc, last_mix : DINT;
    snap : Packet;
    in_start, in_end, out_start, out_end : BYTE;
    t_start, t_end : TIME;
    torn : BOOL;
END_VAR
runs := runs + 1;
in_start := %IB0;
out_start := %QB0;
t_start := TIME();
last_mix := Mix(runs * 10, BYTE_TO_DINT(in_start));
Fold(acc, last_mix);
snap := G_Pkt;
IF snap.val <> snap.seq * {m1} + {b1} OR snap.val <> snap.chk THEN torn := TRUE; END_IF;
in_end := %IB0;
out_end := %QB0;
t_end := TIME();
%QB1 := DINT_TO_BYTE((acc + BYTE_TO_DINT(out_end)) MOD 251);
END_PROGRAM"""

    io_in = in0
    io_out = [0, 0]
    fast_step = 0
    fast_acc = 0
    slow_runs = 0
    slow_acc = 0
    slow_mix = 0
    in_start = in_end = out_start = out_end = 0
    t_start = t_end = 0

    for tick in range(scans):
        if tick == 0:
            io_in = in0
        elif tick == 1:
            io_in = in1
        now_ns = tick * SCAN_NS

        fast_step += 1
        fast_acc = helper_fold(fast_acc, helper_mix(fast_step, io_in, k1, k2), k3)
        io_out[0] = ((fast_step * 7 + io_in) % 251) & 0xFF

        if tick % slow_every == 0:
            slow_runs += 1
            in_start = in_end = io_in
            out_start = out_end = io_out[0]
            t_start = t_end = now_ns
            slow_mix = helper_mix(slow_runs * 10, in_start, k1, k2)
            slow_acc = helper_fold(slow_acc, slow_mix, k3)
            io_out[1] = ((slow_acc + out_end) % 251) & 0xFF

    lines = [
        f"\n=== tasks shared multiscan shared_fn {seed}",
        st_src,
        "@task fast 1 Fast",
        f"@task slow {slow_every} Slow",
        f"@input_at 1 0 {in0}",
        f"@input_at 2 0 {in1}",
        "@slice 1",
        f"@scans {scans}",
        "@warnings ok",
        f"@then Fast.step = {fast_step}",
        f"@then Fast.acc = {fast_acc}",
        f"@then Slow.runs = {slow_runs}",
        f"@then Slow.last_mix = {slow_mix}",
        f"@then Slow.acc = {slow_acc}",
        f"@then Slow.in_start = {in_start}",
        f"@then Slow.in_end = {in_end}",
        f"@then Slow.out_start = {out_start}",
        f"@then Slow.out_end = {out_end}",
        f"@then Slow.t_start = {t_start}ns",
        f"@then Slow.t_end = {t_end}ns",
        "@then Slow.torn = FALSE",
        f"@output 0 {io_out[0]}",
        f"@output 1 {io_out[1]}",
    ]
    return "\n".join(lines) + "\n"


def _multiscan_multi_prog(seed, r):
    c1, c2 = r.randint(2, 7), r.randint(1, 12)
    m1, b1 = r.randint(3, 8), r.randint(1, 15)
    in0, in1 = r.randint(10, 80), r.randint(95, 175)
    # SlowA has 6 stmts (6 scans at @slice 1), SlowB has 6 stmts (6 scans) -> 12 scans total.
    slow_every = r.randint(15, 19)
    scans = slow_every + 15

    st_src = f"""TYPE Packet : STRUCT seq : DINT; val : DINT; chk : DINT; END_STRUCT; END_TYPE
VAR_GLOBAL
    G_Tick : DINT;
    G_Pkt : Packet;
END_VAR
PROGRAM Fast
VAR
    step, first_change_step : DINT;
    loc : Packet;
END_VAR
step := step + 1;
G_Tick := step * {c1} + {c2};
loc.seq := step;
loc.val := step * {m1} + {b1};
loc.chk := loc.seq * {m1} + {b1};
G_Pkt := loc;
%QB0 := DINT_TO_BYTE((step * 3 + BYTE_TO_DINT(%IB0)) MOD 251);
IF %QB1 <> 0 AND first_change_step = 0 THEN
    first_change_step := step;
END_IF;
END_PROGRAM
PROGRAM SlowA
VAR
    token, g_a : DINT;
    in_a, out_a : BYTE;
    t_a : TIME;
    snap : Packet;
    torn : BOOL;
END_VAR
in_a := %IB0;
out_a := %QB0;
t_a := TIME();
g_a := G_Tick;
snap := G_Pkt;
IF snap.val <> snap.seq * {m1} + {b1} OR snap.val <> snap.chk THEN torn := TRUE; END_IF;
token := token + BYTE_TO_DINT(in_a) + BYTE_TO_DINT(out_a) + 1;
%QB1 := DINT_TO_BYTE(token MOD 251);
END_PROGRAM
PROGRAM SlowB
VAR
    seen_token, g_b, done : DINT;
    in_b, out_b : BYTE;
    t_b : TIME;
    snap : Packet;
    torn : BOOL;
END_VAR
seen_token := SlowA.token;
in_b := %IB0;
out_b := %QB0;
t_b := TIME();
g_b := G_Tick;
snap := G_Pkt;
IF snap.val <> snap.seq * {m1} + {b1} OR snap.val <> snap.chk THEN torn := TRUE; END_IF;
done := done + 1;
END_PROGRAM"""

    # Exact 1-mark-per-scan simulation: SlowA has 8 non-taken-IF stmts, SlowB has 8 stmts -> 16 scans.
    slow_every = r.randint(19, 23)
    scans = slow_every + 19

    io_in = in0
    io_out = [0, 0]
    g_tick = 0
    g_pkt = {"seq": 0, "val": 0, "chk": 0}
    fast_step = 0
    first_change = 0

    slow_open = False
    slow_pc = 0
    slow_in = 0
    slow_out = [0, 0]
    slow_now = 0

    a_in = a_out = a_t = a_g = a_token = 0
    b_in = b_out = b_t = b_g = b_seen = b_done = 0

    for tick in range(scans):
        if tick == 0:
            io_in = in0
        elif tick == 1:
            io_in = in1
        now_ns = tick * SCAN_NS

        fast_step += 1
        g_tick = fast_step * c1 + c2
        g_pkt = {"seq": fast_step, "val": fast_step * m1 + b1, "chk": fast_step * m1 + b1}
        io_out[0] = ((fast_step * 3 + io_in) % 251) & 0xFF
        if io_out[1] != 0 and first_change == 0:
            first_change = fast_step

        if tick % slow_every == 0 and not slow_open:
            slow_open = True
            slow_pc = 0
            slow_in = io_in
            slow_out = list(io_out)
            slow_now = now_ns

        if slow_open:
            # SlowA: pcs 0..7; SlowB: pcs 8..15 (16 scans total!).
            if slow_pc == 0:
                a_in = slow_in
            elif slow_pc == 1:
                a_out = slow_out[0]
            elif slow_pc == 2:
                a_t = slow_now
            elif slow_pc == 3:
                a_g = g_tick
            elif slow_pc == 4:
                pass  # snap := G_Pkt
            elif slow_pc == 5:
                pass  # IF check false
            elif slow_pc == 6:
                a_token += a_in + a_out + 1
            elif slow_pc == 7:
                slow_out[1] = (a_token % 251) & 0xFF
            elif slow_pc == 8:
                b_seen = a_token
            elif slow_pc == 9:
                b_in = slow_in
            elif slow_pc == 10:
                b_out = slow_out[0]
            elif slow_pc == 11:
                b_t = slow_now
            elif slow_pc == 12:
                b_g = g_tick
            elif slow_pc == 13:
                pass  # snap := G_Pkt
            elif slow_pc == 14:
                pass  # IF check false
            elif slow_pc == 15:
                b_done += 1
            slow_pc += 1
            if slow_pc == 16:
                # Output %QB1 commits ONLY when SlowB finishes (R-16.4.2)!
                io_out[1] = slow_out[1]
                slow_open = False

    lines = [
        f"\n=== tasks shared multiscan multi_prog {seed}",
        st_src,
        "@task fast 1 Fast",
        f"@task slow {slow_every} SlowA SlowB",
        f"@input_at 1 0 {in0}",
        f"@input_at 2 0 {in1}",
        "@slice 1",
        f"@scans {scans}",
        "@warnings ok",
        f"@then Fast.step = {fast_step}",
        f"@then Fast.first_change_step = {first_change}",
        f"@then SlowA.in_a = {a_in}",
        f"@then SlowA.out_a = {a_out}",
        f"@then SlowA.t_a = {a_t}ns",
        f"@then SlowA.g_a = {a_g}",
        f"@then SlowA.token = {a_token}",
        "@then SlowA.torn = FALSE",
        f"@then SlowB.seen_token = {b_seen}",
        f"@then SlowB.in_b = {b_in}",
        f"@then SlowB.out_b = {b_out}",
        f"@then SlowB.t_b = {b_t}ns",
        f"@then SlowB.g_b = {b_g}",
        f"@then SlowB.done = {b_done}",
        "@then SlowB.torn = FALSE",
        f"@output 0 {io_out[0]}",
        f"@output 1 {io_out[1]}",
    ]
    return "\n".join(lines) + "\n"


def _multiscan_two_slow_compete(seed, r):
    c1, c2 = r.randint(2, 7), r.randint(1, 10)
    m1, b1 = r.randint(2, 7), r.randint(1, 15)
    in0, in1 = r.randint(10, 80), r.randint(100, 190)
    # Slow1 has 5 stmts (5 scans at @slice 1), Slow2 has 7 stmts (7 scans at @slice 1) -> 12 scans combined.
    same_every = r.random() < 0.5
    e1 = r.randint(15, 18)
    e2 = e1 if same_every else e1 + r.randint(2, 5)
    scans = e2 + 15

    # Shuffle @task order while preserving Slow1 higher priority than Slow2:
    # if e1 == e2, Slow1 must appear before Slow2; if e1 < e2, Slow2 may appear before Slow1!
    task_lines = [("@task fast 1 Fast", 0), (f"@task slow1 {e1} Slow1", 1), (f"@task slow2 {e2} Slow2", 2)]
    if e1 < e2:
        r.shuffle(task_lines)
    else:
        # Keep slow1 before slow2, place fast anywhere.
        pos = r.randint(0, 2)
        ordered_pair = [task_lines[1], task_lines[2]]
        ordered_pair.insert(pos, task_lines[0])
        task_lines = ordered_pair

    st_src = f"""TYPE Packet : STRUCT seq : DINT; val : DINT; chk : DINT; END_STRUCT; END_TYPE
VAR_GLOBAL
    G_Tick : DINT;
    G_Pkt : Packet;
    G_FromSlow1 : DINT;
END_VAR
PROGRAM Fast
VAR
    step : DINT;
    loc : Packet;
END_VAR
step := step + 1;
G_Tick := step * {c1} + {c2};
loc.seq := step;
loc.val := step * {m1} + {b1};
loc.chk := loc.seq * {m1} + {b1};
G_Pkt := loc;
%QB0 := DINT_TO_BYTE((step * 3 + BYTE_TO_DINT(%IB0)) MOD 251);
END_PROGRAM
PROGRAM Slow1
VAR
    runs, val : DINT;
    in_s, out_s : BYTE;
    t_s : TIME;
END_VAR
runs := runs + 1;
in_s := %IB0;
out_s := %QB0;
t_s := TIME();
val := runs * 100 + BYTE_TO_DINT(in_s) + BYTE_TO_DINT(out_s);
G_FromSlow1 := val;
%QB1 := DINT_TO_BYTE((val + 7) MOD 251);
END_PROGRAM
PROGRAM Slow2
VAR
    runs, seen_g1, g_at_run : DINT;
    in_s, out0_s, out1_s : BYTE;
    t_s : TIME;
    snap : Packet;
    torn : BOOL;
END_VAR
runs := runs + 1;
seen_g1 := G_FromSlow1;
in_s := %IB0;
out0_s := %QB0;
out1_s := %QB1;
t_s := TIME();
snap := G_Pkt;
IF snap.val <> snap.seq * {m1} + {b1} OR snap.val <> snap.chk THEN torn := TRUE; END_IF;
g_at_run := G_Tick;
%QB2 := DINT_TO_BYTE((seen_g1 + BYTE_TO_DINT(out1_s) + 1) MOD 251);
END_PROGRAM"""

    # Exact simulation of Fast + competing Slow1 (7 marks) and Slow2 (10 marks) on shared @slice 1!
    s1_marks = 7
    s2_marks = 10
    e1 = max(e1, s1_marks + s2_marks + 2)
    e2 = e1 if same_every else e1 + r.randint(2, 5)
    scans = e2 + s1_marks + s2_marks + 3
    task_lines = [("@task fast 1 Fast", 0), (f"@task slow1 {e1} Slow1", 1), (f"@task slow2 {e2} Slow2", 2)]
    if e1 < e2:
        r.shuffle(task_lines)
    else:
        pos = r.randint(0, 2)
        ordered_pair = [task_lines[1], task_lines[2]]
        ordered_pair.insert(pos, task_lines[0])
        task_lines = ordered_pair

    io_in = in0
    io_out = [0, 0, 0]
    g_tick = 0
    g_from_s1 = 0
    fast_step = 0

    s1_open = False
    s1_pc = 0
    s1_in = 0
    s1_out = [0, 0, 0]
    s1_now = 0
    s1_runs = s1_val = s1_in_v = s1_out_v = s1_t_v = 0

    s2_open = False
    s2_pc = 0
    s2_in = 0
    s2_out = [0, 0, 0]
    s2_now = 0
    s2_runs = s2_seen_g1 = s2_g_at_run = 0
    s2_in_v = s2_out0_v = s2_out1_v = s2_t_v = 0

    for tick in range(scans):
        if tick == 0:
            io_in = in0
        elif tick == 1:
            io_in = in1
        now_ns = tick * SCAN_NS

        # 1. Fast runs first.
        fast_step += 1
        g_tick = fast_step * c1 + c2
        io_out[0] = ((fast_step * 3 + io_in) % 251) & 0xFF

        # 2. Scheduler walks priority order: slow1 then slow2.
        #    Note: each due task starts (snapping io_out!) BEFORE running on slice_budget.
        slice_left = 1

        if tick % e1 == 0 and not s1_open:
            s1_open = True
            s1_pc = 0
            s1_in = io_in
            s1_out = list(io_out)
            s1_now = now_ns

        if s1_open and slice_left > 0:
            slice_left = 0
            if s1_pc == 0:
                s1_runs += 1
            elif s1_pc == 1:
                s1_in_v = s1_in
            elif s1_pc == 2:
                s1_out_v = s1_out[0]
            elif s1_pc == 3:
                s1_t_v = s1_now
            elif s1_pc == 4:
                s1_val = s1_runs * 100 + s1_in_v + s1_out_v
            elif s1_pc == 5:
                g_from_s1 = s1_val
            elif s1_pc == 6:
                s1_out[1] = ((s1_val + 7) % 251) & 0xFF
            s1_pc += 1
            if s1_pc == s1_marks:
                io_out[1] = s1_out[1]
                s1_open = False

        if tick % e2 == 0 and not s2_open:
            s2_open = True
            s2_pc = 0
            s2_in = io_in
            s2_out = list(io_out)
            s2_now = now_ns

        if s2_open and slice_left > 0:
            slice_left = 0
            if s2_pc == 0:
                s2_runs += 1
            elif s2_pc == 1:
                s2_seen_g1 = g_from_s1
            elif s2_pc == 2:
                s2_in_v = s2_in
            elif s2_pc == 3:
                s2_out0_v = s2_out[0]
            elif s2_pc == 4:
                s2_out1_v = s2_out[1]
            elif s2_pc == 5:
                s2_t_v = s2_now
            elif s2_pc == 6:
                pass  # snap := G_Pkt
            elif s2_pc == 7:
                pass  # IF check false
            elif s2_pc == 8:
                s2_g_at_run = g_tick
            elif s2_pc == 9:
                s2_out[2] = ((s2_seen_g1 + s2_out1_v + 1) % 251) & 0xFF
            s2_pc += 1
            if s2_pc == s2_marks:
                io_out[2] = s2_out[2]
                s2_open = False

    lines = [f"\n=== tasks shared multiscan compete {seed}", st_src]
    for line, _ in task_lines:
        lines.append(line)
    lines.extend([
        f"@input_at 1 0 {in0}",
        f"@input_at 2 0 {in1}",
        "@slice 1",
        f"@scans {scans}",
        "@warnings ok",
        f"@then Fast.step = {fast_step}",
        f"@then G_FromSlow1 = {g_from_s1}",
        f"@then Slow1.runs = {s1_runs}",
        f"@then Slow1.in_s = {s1_in_v}",
        f"@then Slow1.out_s = {s1_out_v}",
        f"@then Slow1.t_s = {s1_t_v}ns",
        f"@then Slow2.runs = {s2_runs}",
        f"@then Slow2.seen_g1 = {s2_seen_g1}",
        f"@then Slow2.in_s = {s2_in_v}",
        f"@then Slow2.out0_s = {s2_out0_v}",
        f"@then Slow2.out1_s = {s2_out1_v}",
        f"@then Slow2.t_s = {s2_t_v}ns",
        f"@then Slow2.g_at_run = {s2_g_at_run}",
        "@then Slow2.torn = FALSE",
        f"@output 0 {io_out[0]}",
        f"@output 1 {io_out[1]}",
        f"@output 2 {io_out[2]}",
    ])
    return "\n".join(lines) + "\n"


def gen_shared_multiscan(seed):
    r = random.Random(seed * 3037 + 91)
    variants = [
        _multiscan_for_loop,
        _multiscan_if_case,
        _multiscan_shared_fn,
        _multiscan_multi_prog,
        _multiscan_two_slow_compete,
    ]
    return variants[(seed // 12 + seed % 2) % len(variants)](seed, r)


def case(seed):
    bucket = seed % 12
    if bucket < 6:
        return gen_disjoint(seed)
    if bucket < 10:
        return gen_shared_sync(seed)
    return gen_shared_multiscan(seed)


def main():
    if len(sys.argv) == 4:
        start, end, out_path = int(sys.argv[1]), int(sys.argv[2]), sys.argv[3]
    elif len(sys.argv) == 1:
        here = os.path.dirname(os.path.abspath(__file__))
        start, end = 1, 121
        out_path = os.path.join(here, "..", "generated", "tasks.txt")
    else:
        sys.exit("usage: python tasks.py [FROM TO FILE]")

    with open(out_path, "w", encoding="utf8", newline="\n") as f:
        for seed in range(start, end):
            f.write(case(seed))


if __name__ == "__main__":
    main()
