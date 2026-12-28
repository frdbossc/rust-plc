# plcctl serve

`plcctl serve PROJECT` opens a project folder for the Workbench and for agents. It runs on the engineering PC, next to the files and git. It checks, tests, builds and deploys with the same code as the commands of `plcctl`, and gives the same answers.

The PLC itself still takes only compiled programs. So a wrong source, or a fault in this service, can't touch a running machine.

```text
plcctl serve examples/conveyor-sorter --url http://192.168.1.10:8080
the Workbench for Conveyor_Sorter_1 is on http://127.0.0.1:8090, the PLC is http://192.168.1.10:8080
```

Each rule has a number, and a test names it.

## 1. What it serves

- **S-1.1** It listens on `127.0.0.1` only, port 8090, or another one with `--port`. There is no option to listen elsewhere, because it writes files and nobody has to log in.
- **S-1.2** `/` gives the Workbench page, the same one as that of the PLC. It also works when the PLC is off.
- **S-1.3** Every path under `/api/project` is about the folder, see below. Every other path under `/api` goes to the PLC and comes back unchanged, with its status code. When the PLC can't be reached, the answer is 502 with the reason.
- **S-1.4** A page can see that it has a project by `GET /api/project`. The PLC itself gives 404 there.
- **S-1.5** Requests are refused by the same rules as in the PLC (`Origin` and `Host`), so another web page in the same browser can't write files or deploy. The limits for bodies and connections are fixed, and in the tests.

## 2. Files

- **S-2.1** The service reads and writes only these, below the project folder: `machine.toml`, `tags.toml`, `.st` files under `src/`, and `.toml` files under `tests/`. Every other path is refused, also `..`, absolute paths, other drives, names that Windows keeps for itself, and hidden files. A link that leads outside the folder is not followed.
- **S-2.2** A file is read with its `hash`, and written with the hash that the writer has seen. When the file has changed since, by an editor, git or an agent, the answer is 409 with the new hash, and nothing is written. A new file needs `"hash": null`, and gives 409 when it is there already.
- **S-2.3** Writing replaces a file as a whole or not at all, also when the power fails. Line endings and text are written as they came.
- **S-2.4** Wrong contents may be saved: people save half a program. `check` tells what is wrong.
- **S-2.5** The service keeps nothing: each request reads the folder again. So git, an editor and an agent can work in it at the same time.

## 3. API

| Request | Answer |
|---|---|
| `GET /api/project` | `{name, root, url, files: [{path, hash, size}]}`. `name` is null when `machine.toml` is wrong |
| `GET /api/project/files/{path}` | `{path, text, hash}` |
| `PUT /api/project/files/{path}` | body `{text, hash}`; the answer is `{path, hash}` |
| `DELETE /api/project/files/{path}?hash=` | removes the file |
| `POST /api/project/rename` | body `{from, to, hash}`; 409 when `to` is there already |
| `POST /api/project/check`, `/build`, `/test` | what `plcctl check`, `build` and `test` give with `--json` |
| `POST /api/project/plan` | what `plcctl deploy --plan` gives |
| `POST /api/project/deploy` | body `{skip_tests: false, other_machine: false}`, both may be left out; what `plcctl deploy` gives |
| `GET /api/project/online` | whether the PLC runs these files, see below |

- **S-3.1** A command that ran gives 200, also when it found mistakes: `ok` in the answer tells it, as the exit code does for `plcctl`. Other codes are for requests that didn't lead to a run.
- **S-3.2** One command runs at a time, because two builds would write the same file. Another one gets 409 at once.
- **S-3.3** A deploy goes on when the browser goes away. Its result is then in the log of the service and in the events of the PLC.

## 4. Does the PLC run these files?

`GET /api/project/online` compiles the files as they are on disk and compares the result with the program in the PLC. It writes nothing.

```json
{"state": "same", "crc": 1782806805, "plc_crc": 1782806805, "reason": null}
```

- **S-4.1** `same`: the PLC runs exactly this program. Only then may a page show live values next to the code.
- **S-4.2** `different`: it runs another one. Nobody can tell from here which files that came from.
- **S-4.3** `unknown`: the files have mistakes, or the PLC can't be reached. `reason` says which.
- A change that doesn't change the compiled program, such as a comment, still counts as `different`: the hash of the sources is a part of the program.

## 5. Not in the first version

Checking text that isn't saved yet, more than one project, messages from the server, git commands, a login.
