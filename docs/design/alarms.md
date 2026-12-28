# Alarms

The PLC watches the alarms of a project itself. Every screen, `plcctl` and every agent see the same list, and one acknowledgement counts for all of them.

An alarm informs people. It never stops anything: what must stop a machine belongs in the program, and what protects people belongs in hardware.

Each rule has a number, and a test names it.

## 1. The file `alarms.toml`

It stands next to `machine.toml`. A project without it has no alarms.

```toml
[[classes]]
id = "error"
name = "Errors"
severity = "FAULT"
ack_required = true

[[classes]]
id = "warning"
name = "Warnings"
severity = "WARN"
ack_required = false

# A BOOL
[[alarms]]
id = 1001
class = "error"
trigger = "%IX0.0"
when = false
area = "Safety"
text = "The safety relay is off. Release the emergency stop and reset the relay"

# A value of an enumeration
[[alarms]]
id = 1002
class = "error"
trigger = "Main.Alarm"
when = "PartLate"
area = "Diverter"
text = "A part never came to the diverter. Check the belt and its encoder"

# A number
[[alarms]]
id = 2001
class = "warning"
trigger = "Main.Temperature"
operator = ">"
limit = 90.0
deadband = 2.0
delay_ms = 1000
area = "Heater"
text = "The water is almost too hot"
```

| Key | Meaning |
|---|---|
| `classes.id` | 1 to 50 characters, unique |
| `classes.name` | for people; `id` when it is left out |
| `classes.severity` | `INFO`, `WARN` or `FAULT`, as in the event log |
| `classes.ack_required` | whether somebody has to acknowledge it; `true` when it is left out |
| `alarms.id` | 1 to 4294967295, unique. People and other systems know the alarm by it, so keep it |
| `alarms.class` | the `id` of a class |
| `alarms.trigger` | an address, or the full path of a variable, such as `Main.pumps[2].Fault` |
| `alarms.when` | for a BOOL `true` or `false`, `true` when it is left out; for an enumeration the name of a value |
| `alarms.operator`, `limit` | for a number: `>`, `>=`, `<` or `<=`, and the limit |
| `alarms.deadband` | for a number: how far it must come back before the alarm goes; 0 when it is left out |
| `alarms.delay_ms` | how long the condition must be there before the alarm comes; 0 when it is left out, 86400000 at most |
| `alarms.area` | a part of the machine, up to 100 characters; may be left out |
| `alarms.text` | 1 to 500 characters |

- **A-1.1** An unknown key, a missing one, a wrong value, a double `id`, and a class that isn't there are errors with file and line. So are more than 100 classes or 5,000 alarms.
- **A-1.2** `plcctl check` also refuses a trigger that isn't in the program, with the nearest name, and an address that can't exist. File and line are those of `alarms.toml`.
- **A-1.3** The type of the trigger decides which keys are allowed. `when` with a number, or `limit` with a BOOL, is an error that says what to write.
- **A-1.4** BYTE to LWORD, TIME, STRING, structures and arrays can't be a trigger. The error says to compare them in the program, and to use a BOOL.
- **A-1.5** The limit must fit the type of the trigger, and be a whole number for an integer. `limit` plus or minus `deadband` must fit too: otherwise the alarm could never go. For REAL and LREAL both must be finite. `deadband` is never negative.

## 2. When an alarm comes and goes

- **A-2.1** The PLC looks at all alarms at the end of each scan in which the program ran to its end. So an alarm sees the variables and outputs as the program left them, and the inputs that the program saw, with forces. A condition of one scan is enough when `delay_ms` is 0.
- **A-2.2** An alarm **comes** when its condition is there, and has been there without a break for `delay_ms` of program time. It **goes** in the first scan in which the condition isn't there any more. There is no delay for going.
- **A-2.3** A number with a deadband goes when it is beyond `limit` minus `deadband` (for `>` and `>=`) or `limit` plus `deadband` (for `<` and `<=`). With `> 90` and a deadband of 2 it comes above 90, and goes at 88 or below. With `>= 90` it comes at 90, and goes below 88. Integers don't overflow in this.
- **A-2.4** A REAL or LREAL that is not a number (NaN) counts as a condition that is there. A broken calculation must not hide an alarm.
- **A-2.5** In STOP, STARTING and FAULT no alarm comes or goes, because the program doesn't run. What was there stays, and can be acknowledged. The next scan looks again.
- **A-2.6** The delay counts program time, so it stands still outside RUN.

## 3. Acknowledging

- **A-3.1** An alarm of a class with `ack_required` is **waiting** from the moment that it comes until somebody acknowledges it.
- **A-3.2** The list has every alarm that is active, waiting, or both. So an alarm that came and went is still there until somebody has seen it.
- **A-3.3** When an alarm comes again, it is waiting again, and its times are those of the last time.
- **A-3.4** Acknowledging never makes an alarm go, and changes nothing in the program.
- **A-3.5** Acknowledging what isn't waiting changes nothing and is no error, because two people may press at the same time. An `id` that the program doesn't have is an error.
- **A-3.6** Acknowledging works in every state of the PLC.

## 4. Online change and restart

- **A-4.1** Alarms are a part of the compiled program: `plcctl build` puts them into `program.plcb`. So a deploy changes the program and its alarms in the same scan. A change of `alarms.toml` needs a build, like a change of the program.
- **A-4.2** In an online change an alarm with the same `id` stays as it is: active, waiting, its times and its delay. Then the new condition counts.
- **A-4.3** An alarm whose `id` is gone leaves the list. The history tells it.
- **A-4.4** Nothing is kept over a new start of the process. What is still wrong comes again in the first scan.

## 5. History

- **A-5.1** The PLC keeps the last 1,000 changes in memory: `came`, `gone`, `acknowledged` and `removed`, in the order in which they happened, each with the scan and the time of day.
- **A-5.2** Each change is also a line in the log of the process, at most 50 in a second. When there are more, one line has their number.
- **A-5.3** When changes come faster than the PLC can store them, the list of alarms is still right, and an entry of the history tells how many are missing.
- **A-5.4** Alarms are not in `/api/events`. A nervous alarm would push everything else out.

## 6. API

| Request | Answer |
|---|---|
| `GET /api/alarms` | `{total, alarms: [...]}`: those that are active or waiting, the newest first, 1,000 at most |
| `POST /api/alarms/{id}/ack` | acknowledges one; 404 when the program has no such alarm |
| `POST /api/alarms/ack` | acknowledges all |
| `GET /api/alarms/history?limit=100` | `[{seq, id, change, severity, class, area, text, cycle, unix_ms}]`, the newest first |
| `GET /api/alarms/config?offset=0&limit=1000` | `{total, classes, alarms}` as they are in the running program, with the keys of `alarms.toml` |
| `GET /api/status` | also `alarms: {active, waiting}` with two numbers |

```json
{"id": 1002, "active": true, "waiting": true, "severity": "FAULT", "class": "error",
 "class_name": "Errors", "area": "Diverter", "trigger": "Main.Alarm",
 "text": "A part never came to the diverter. Check the belt and its encoder",
 "came_ms": 1798478000000, "came_cycle": 48210, "gone_ms": null}
```

The limits for bodies, answers and memory, and the 503 when the scan doesn't answer, are those of [phase-1.md](phase-1.md).

- MCP: `plc_alarms` (with `history`) and `plc_acknowledge` (with `id`, or everything).
- `plcctl alarms`, `plcctl alarms --history`, `plcctl ack 1002` and `plcctl ack --all`, all with `--json`.

## 7. Tests of a project

A step of a file in `tests/` can have:

```toml
[[step]]
set = { "%IX0.0" = false }
run_ms = 10
alarms_active = [1001]      # exactly these are active
alarms_waiting = [1001]     # exactly these wait for somebody

[[step]]
acknowledge = [1001]        # before the inputs are set; or "all"
alarms_waiting = []
```

Both lists count as a check. An `id` that the program doesn't have is an error in the file.

## 8. In the scan

- Nothing is allocated, locked or logged in the scan. 5,000 alarms take less than 50 microseconds.
- The conditions are checked when the file is loaded, as the program is: each place lies in the memory of the program and has the type of its condition. So a damaged or made-up `.plcb` can't make the PLC read somewhere else.
- The states belong to the copy of the variables that readers share. So `/api/alarms` and `/api/variables` tell about the same scan.

## 9. Not in the first version

Values in texts, texts in several languages, acknowledging with a button through the program, history on disk, OPC UA alarms and conditions, shelving.
