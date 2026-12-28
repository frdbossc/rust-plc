# Alarms

An alarm is a block in the program, like a timer. The PLC keeps one list of them. Every screen, `plcctl` and every agent see the same list, and one acknowledgement counts for all of them.

An alarm informs people. It stops nothing by itself: what must stop a machine is a statement in the program, and what protects people belongs in hardware.

Each rule here has a number, and a test names it. The rules of the block itself are in `docs/language.md`.

## 1. The block `ALARM`

```iecst
FUNCTION_BLOCK Valve
VAR_INPUT
    Open : BOOL;
END_VAR
VAR
    IsOpen  : BOOL;
    Timeout : ALARM := (Class := AlarmClass#Error, Text := 'The valve did not open in time');
END_VAR
    Timeout(Signal := Open AND NOT IsOpen, Delay := T#2s);
END_FUNCTION_BLOCK
```

With `Valves : ARRAY[1..50] OF Valve;` in `Main` there are 50 alarms: `Main.Valves[1].Timeout` to `Main.Valves[50].Timeout`. The path is the name of an alarm everywhere.

Chapter 9.10 of [language.md](../language.md) has the inputs, outputs and properties, what a call does (R-9.10.6), and where an `ALARM` can be declared. R-12.1.11 has the limit of 5,000 alarms. What the rest of this design needs:

- `Active` is TRUE while it is wrong. `Waiting` is TRUE from the moment it comes until somebody acknowledges it, when the alarm needs that.
- The class, the text and `NeedsAck` are properties of the declaration and no values. After an online change the new ones count at once, and `Active`, `Waiting` and the delay go on.
- In a RETAIN variable they are also kept over a new start of the process.

## 2. What the PLC does with them

- **A-2.1** The PLC looks at all alarms after each scan. An alarm **comes** when `Active` becomes TRUE, **goes** when it becomes FALSE, and is **acknowledged** when `Waiting` becomes FALSE, no matter who did it. So an alarm of one scan is never missed. The PLC compares the ends of two scans, so what is undone in the same scan is not seen: an acknowledgement when the alarm comes again in that scan (only `came`), or `Active` that goes and comes again by two calls while the alarm waits. When `Waiting` becomes TRUE the alarm did come, so then the PLC tells `came` also when a second call has made `Active` FALSE again. The list is right in every case.
- **A-2.2** The list has each alarm that is active or waiting. One that came and went is still there until somebody has seen it.
- **A-2.3** Each alarm has the time of day and the scan in which it came the last time, and when it went. After an online change an alarm with the same path keeps them, when the change also keeps its values (chapter 14 of [language.md](../language.md)). With another type of block around it, the same path is a new alarm: its `Active` starts at FALSE, so the old times would be wrong. The old one is then `removed`.
- **A-2.4** Acknowledging from outside makes `Waiting` FALSE between two scans. It works in every state of the PLC. When the alarm isn't waiting, nothing changes and it is no error, because two people may press at the same time. It counts for what is waiting at that moment. When an alarm goes and comes again after somebody looked and before they press, the PLC can't know that they saw the older one: it is acknowledged, and the history has both. When it comes after that, also in the next scan, it waits again.
- **A-2.5** In STOP, STARTING and FAULT the program doesn't run, so no alarm comes or goes. What was there stays in the list. Only somebody who writes `Active` or `Waiting` as a variable changes it, and the PLC tells that like every other change.
- **A-2.6** An alarm that an online change removes leaves the list, and the history tells it.
- **A-2.7** After a new start of the process the list is empty, except for alarms in RETAIN variables. Those have the time of the start.

## 3. History

- **A-3.1** The PLC keeps the last 1,000 changes in memory: `came`, `gone`, `acknowledged` and `removed`, in the order in which they happened, each with the scan and the time of day. It has what A-2.1 sees, so two changes of an alarm that undo each other in one scan are not in it.
- **A-3.2** Each change is also a line in the log of the process, at most 50 in a second. When there are more, one line has the number of those that were left out.
- **A-3.3** When changes come faster than the PLC can store them, the list is still right, and an entry of the history tells how many are missing. Its `change` is `missing`, and its `name` and `class` are `null`. The PLC has room for 16,384 changes until it has stored them, which it does about 20 times in a second.
- **A-3.4** Alarms are not in `/api/events`. A nervous alarm would push everything else out.

## 4. API

| Request | Answer |
|---|---|
| `GET /api/alarms` | `{total, alarms: [...]}`: those that are active or waiting, the newest first. Those of one scan are in the order of the variables. `offset` and `limit` as below |
| `GET /api/alarms?all=true&offset=0&limit=1000` | all alarms of the program, in the order of the variables. `limit` is at most 10,000 |
| `POST /api/alarms/{path}/ack` | acknowledges one, and answers with `{count, acknowledged: [{name, class, text, active}]}`. `count` is 0 when it wasn't waiting. `active` is true when it is still wrong. The path ignores case; 404 when there is no such alarm |
| `POST /api/alarms/ack` | acknowledges all that are waiting, with the same answer |
| `GET /api/alarms/history?limit=100` | `[{seq, name, change, class, text, cycle, unix_ms}]`, the newest first. `limit` is at most 1,000 |
| `GET /api/status` | also `alarms: {active, waiting}` with two numbers. `GET /metrics` has them as `plc_alarms_active` and `plc_alarms_waiting` |

```json
{"name": "Main.Valves[12].Timeout", "active": true, "waiting": true, "class": "Error",
 "text": "The valve did not open in time",
 "came_ms": 1798478000000, "came_cycle": 48210, "gone_ms": null}
```

`came_ms` and `came_cycle` are `null` when it never came, and `gone_ms` is `null` while it is active. A list has at most about 2 MiB of names and texts, as for variables: go on at `offset` plus the number of alarms in the answer. When the list `acknowledged` is cut like that, or when changes are missing (A-3.3), it has fewer than `count`.

The limits for bodies, answers and memory, and the 503 when the scan doesn't answer, are those of [phase-1.md](phase-1.md).

- MCP: `plc_alarms` (with `history` and `all`) and `plc_acknowledge` (with `name`, or with `all` as true, so that a forgotten name doesn't acknowledge everything).
- `plcctl alarms`, `plcctl alarms --all`, `plcctl alarms --history`, `plcctl ack Main.Valves[12].Timeout` and `plcctl ack --all`, all with `--json`.
- Tests of a project need nothing new: `expect = { "Main.Valves[12].Timeout.Active" = true }`.

## 5. How it is built

- **Compiler and `.plcb` file:** see "Alarms" in section 5 of [language.md](language.md). `Artifact::alarms` has the texts, and `Alarms::list` gives every alarm with its path, class, text and the places of `Active` and `Waiting`.
- **Scan:** the places of `Active` and `Waiting` of all alarms are worked out before the program goes to the scan. After each scan the PLC compares them with those of the scan before. Changes go through a queue of fixed size. Nothing is allocated, locked or logged. `cargo bench -p plc-runtime` measures 5,000 alarms, their calls not counted: 5 microseconds when nothing changes, 40 to 60 when all of them change, 70 to 90 when all are acknowledged and go in one scan, and 10 to 30 for an online change.
- **Readers:** the times are part of the copy of the variables that all readers share. So `/api/alarms` and `/api/variables` tell about the same scan.
- **Acknowledging** is one request to the scan, for one alarm or for all, with the check of the generation that writing a variable has. So all alarms are acknowledged in the same scan, and the answer has exactly those that this request acknowledged. When the program is exchanged again and again at the same time, the answer is 409, and nothing is acknowledged.

## 6. Not in the first version

One lamp or button for all alarms of the program, values in texts, texts in several languages, an own text for one instance, history on disk, OPC UA alarms and conditions, shelving.
