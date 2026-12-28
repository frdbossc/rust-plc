# Alarms

An alarm is a block in the program, like a timer. The PLC keeps one list of them. Every screen, `plcctl` and every agent see the same list, and one acknowledgement counts for all of them.

An alarm informs people. It stops nothing by itself: what must stop a machine is a statement in the program, and what protects people belongs in hardware.

Each rule has a number, and a test names it. The rules of section 1 move to `docs/language.md` (chapters 9, 12 and 13) with numbers of their own.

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

| | Name | Type | |
|---|---|---|---|
| in | `Signal` | BOOL | something is wrong |
| in | `Delay` | TIME | how long it must be wrong before the alarm comes; 0 when it is never given |
| in | `Ack` | BOOL | a rising edge acknowledges, such as a reset button |
| out | `Active` | BOOL | it is wrong now, and has been for `Delay` |
| out | `Waiting` | BOOL | it came, and nobody has acknowledged it yet |

Three properties stand in the declaration, and only there:

| Name | Value | Without it |
|---|---|---|
| `Text` | a string literal of 1 to 254 characters | an error |
| `Class` | `AlarmClass#Error`, `#Warning` or `#Info` | `Error` |
| `NeedsAck` | `TRUE` or `FALSE` | `TRUE` for `Error`, `FALSE` for the others |

- **A-1.1 Properties are no variables.** They are constant expressions, they can't be read or written in a statement or a call, and they have no path. So they belong to the program and not to its values: after an online change the new text counts at once. A start value wouldn't be used then (R-14.2.1).
- **A-1.2** `Text` is required. A property can only be given where the `ALARM` itself is declared, not in the start value of a block or structure around it. `Signal`, `Delay` and `Ack` may stand there too, as for each block.
- **A-1.3** An `ALARM` is declared in a PROGRAM, a FUNCTION_BLOCK or VAR_GLOBAL. `ARRAY OF ALARM` is refused, because all of them would have the same text; an array of blocks with an `ALARM` inside is the way. As `VAR_IN_OUT` it is refused, because the block would not know its properties.
- **A-1.4** Each call works in this order, with the program time of the scan:
  1. A rising edge of `Ack` makes `Waiting` FALSE.
  2. When `Signal` is TRUE, and has been in each call since `Delay` ago, `Active` is TRUE. Otherwise it is FALSE. The time counts as in `TON` (R-9.2.1, R-9.2.2, R-9.2.6, R-9.2.7).
  3. When `Active` goes from FALSE to TRUE and `NeedsAck` is TRUE, `Waiting` becomes TRUE.

  So a button that is held down acknowledges nothing that comes later, and an edge in the scan in which the alarm comes doesn't either.
- **A-1.5** An alarm goes as soon as `Signal` is FALSE. For a number that wavers around a limit, write the hysteresis in the condition.
- **A-1.6** Without a call nothing changes, as with a timer. An `ALARM` that no statement calls gives a warning: it can never come.
- **A-1.7** An online change keeps `Active`, `Waiting` and the delay, like the state of each block (R-14.2.4). In a RETAIN variable they are also kept over a new start of the process.
- **A-1.8** A program has at most 5,000 alarms, counted with all elements of arrays.
- **A-1.9** `ALARM` and `AlarmClass` are names of the language, so nothing in a project can have them.

## 2. What the PLC does with them

- **A-2.1** The PLC looks at all alarms after each scan. An alarm **comes** when `Active` becomes TRUE, **goes** when it becomes FALSE, and is **acknowledged** when `Waiting` becomes FALSE, no matter who did it. So an alarm of one scan is never missed.
- **A-2.2** The list has each alarm that is active or waiting. One that came and went is still there until somebody has seen it.
- **A-2.3** Each alarm has the time of day and the scan in which it came the last time, and when it went. After an online change an alarm with the same path keeps them.
- **A-2.4** Acknowledging from outside makes `Waiting` FALSE between two scans. It works in every state of the PLC. When the alarm isn't waiting, nothing changes and it is no error, because two people may press at the same time.
- **A-2.5** In STOP, STARTING and FAULT the program doesn't run, so no alarm comes or goes. What was there stays in the list.
- **A-2.6** An alarm that an online change removes leaves the list, and the history tells it.
- **A-2.7** After a new start of the process the list is empty, except for alarms in RETAIN variables. Those have the time of the start.

## 3. History

- **A-3.1** The PLC keeps the last 1,000 changes in memory: `came`, `gone`, `acknowledged` and `removed`, in the order in which they happened, each with the scan and the time of day.
- **A-3.2** Each change is also a line in the log of the process, at most 50 in a second. When there are more, one line has their number.
- **A-3.3** When changes come faster than the PLC can store them, the list is still right, and an entry of the history tells how many are missing.
- **A-3.4** Alarms are not in `/api/events`. A nervous alarm would push everything else out.

## 4. API

| Request | Answer |
|---|---|
| `GET /api/alarms` | `{total, alarms: [...]}`: those that are active or waiting, the newest first, 1,000 at most |
| `GET /api/alarms?all=true&offset=0&limit=1000` | all alarms of the program, in the order of the variables |
| `POST /api/alarms/{path}/ack` | acknowledges one; 404 when there is no such alarm |
| `POST /api/alarms/ack` | acknowledges all that are waiting |
| `GET /api/alarms/history?limit=100` | `[{seq, name, change, class, text, cycle, unix_ms}]`, the newest first |
| `GET /api/status` | also `alarms: {active, waiting}` with two numbers |

```json
{"name": "Main.Valves[12].Timeout", "active": true, "waiting": true, "class": "Error",
 "text": "The valve did not open in time",
 "came_ms": 1798478000000, "came_cycle": 48210, "gone_ms": null}
```

The limits for bodies, answers and memory, and the 503 when the scan doesn't answer, are those of [phase-1.md](phase-1.md).

- MCP: `plc_alarms` (with `history` and `all`) and `plc_acknowledge` (with `name`, or everything).
- `plcctl alarms`, `plcctl alarms --all`, `plcctl alarms --history`, `plcctl ack Main.Valves[12].Timeout` and `plcctl ack --all`, all with `--json`.
- Tests of a project need nothing new: `expect = { "Main.Valves[12].Timeout.Active" = true }`.

## 5. How it is built

- **Compiler:** `ALARM` is one more standard block with hidden members. `NeedsAck` goes with each call as a constant. The text and the class of each declaration are in the `.plcb` file, next to the symbols, and the symbols say which variables are alarms.
- **Decode** checks all of it, as for the rest of the file. So a damaged or made-up file can't make the PLC read somewhere else.
- **Scan:** the places of `Active` and `Waiting` of all alarms are worked out before the program goes to the scan. After each scan the PLC compares them with those of the scan before. Changes go through a queue of fixed size. Nothing is allocated, locked or logged. 5,000 alarms take less than 50 microseconds, calls not counted.
- **Readers:** the times are part of the copy of the variables that all readers share. So `/api/alarms` and `/api/variables` tell about the same scan.
- **Acknowledging** is the write of a variable that is there already, with its check of the generation. For all alarms there is one request, so that they are acknowledged in the same scan.

## 6. Not in the first version

One lamp or button for all alarms of the program, values in texts, texts in several languages, an own text for one instance, history on disk, OPC UA alarms and conditions, shelving.
