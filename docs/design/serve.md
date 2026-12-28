# plcctl serve

`plcctl serve PROJECT` opens a project folder for the Workbench and for agents. It runs on the engineering PC, next to the files and git. It checks, tests, builds and deploys with the same code as the commands of `plcctl`, and gives the same answers.

The PLC itself still takes only compiled programs. So a source with mistakes never reaches a running machine. A deploy, and what the page sends to the PLC, does: everybody who can use this PC can do that, as with `plcctl`.

```text
plcctl serve examples/conveyor-sorter --url http://192.168.1.10:8080
the Workbench for Conveyor_Sorter_1 is on http://127.0.0.1:8090, the PLC is http://192.168.1.10:8080
```

Each rule has a number, and a test names it.

## 1. What it serves

- **S-1.1** It listens on `127.0.0.1` only, port 8090, or another one with `--port`. There is no option to listen elsewhere, because it writes files and nobody has to log in.
- **S-1.2** `/` gives the Workbench page, the same one as that of the PLC. It also works when the PLC is off.
- **S-1.3** Every path under `/api/project` is about the folder, see below. Every other path under `/api` goes to the PLC and comes back unchanged, with its status code. When the PLC can't be reached, or doesn't answer in time, the answer is 502 with the reason. The part about the folder doesn't wait for that.
- **S-1.4** A page can see that it has a project by `GET /api/project`. The PLC itself gives 404 there.
- **S-1.5** Requests are refused by the same code as in the PLC (`Origin` and `Host`), so another web page in the same browser can't write files or deploy. It can't show this page in a frame either, because a click in it would count as one of the user; the same goes for the page of the PLC. The limits are fixed, see below.
- **S-1.6** To the PLC go the method, the path, the query and the body as they came, and of the headers only `Accept` and `Content-Type`. So the PLC sees no `Origin` and no cookies of this PC, and itself as `Host`. Back come the status, the body, `Content-Type` and `Allow`. A redirect isn't followed. A page that the PLC would send can't run a script, because here it could write files.
- **S-1.7** A folder has one service. A second one, also by another path to the folder, says so and ends. The lock is a file in the folder for temporary files of the user; the system releases it when the process ends, also after a crash.
- **S-1.8** `POST /api/command` with `stop` waits for no other request, as in the PLC.
- **S-1.9** A 502 for a change says that the PLC may have done it all the same, unless there was no connection.

| Limit | |
|---|---|
| body of a file | 4 MiB as JSON, 1 MiB as text |
| body for the PLC | 40 MiB in 30 s; only one above 16 KiB at a time, otherwise 503 |
| other bodies | 16 KiB; these and files must arrive within 5 s |
| connections | 64. A new one gets in, and closes the one that has kept the service waiting for the longest time |
| requests at the same time | 4 about files, 32 to the PLC, 1 `online`. More wait, and get 503 after 5 s |
| the PLC | 2 s to connect, 10 s to answer, 16 MiB in an answer |

## 2. Files

- **S-2.1** The service reads and writes only these, below the project folder: `machine.toml`, `tags.toml`, `.st` files under `src/`, and `.toml` files under `tests/`. Every other path is refused, by its text and so in the same way on every system: `..`, absolute paths, other drives, names that Windows keeps for itself or changes, hidden files, and names with a character that Windows or a second decoding would read in another way (`\ : * ? " < > | %`). The name must be exactly that of the file, also in case. Links are not followed, wherever they lead: `src/x.st` could lead to `.git/config`. This is looked at before the file is opened, so a program on this PC that swaps a folder for a link just then isn't stopped; it could write the file itself.
- **S-2.2** A file is read with its `hash`, the SHA-256 of its bytes, and written with the hash that the writer has seen. When the file has changed since, by an editor, git or an agent, the answer is 409 with the new hash (`null` when the file is gone), and nothing is written. A new file needs `"hash": null`, and gives 409 when it is there already. Folders are made when they are needed. The last look at the file is just before it is replaced; somebody who saves exactly in between isn't seen, because no system can lock out an editor. A read-only file isn't changed, renamed or removed: 409.
- **S-2.3** Writing replaces a file as a whole or not at all, also when the power fails. Only a new file can then be there and still be empty. Line endings and text are written as they came. A file that isn't UTF-8 isn't read, because writing it back would change it. On Windows a program can open a file so that nobody else may read or replace it. The service then tries again for a second, and looks each time whether the file has changed. After that the answer is 409 with the reason, and the file is as it was. A new file has the permissions of its folder; a file that is replaced keeps its own on Linux, and on Windows gets those of the folder. It belongs to the user of the service then, and other hard links to it keep the old text. A service that is killed while it writes leaves a file `.program.NUMBER.tmp`, and the next start for this project removes it.
- **S-2.4** Wrong contents may be saved: people save half a program. `check` tells what is wrong.
- **S-2.5** The service keeps nothing: each request reads the folder again. So git, an editor and an agent can work in it at the same time.
- **S-2.6** A rename never replaces a file that is there. Another case of the same name is a rename too, also on Windows.
- **S-2.7** `closed` in the answer of `GET /api/project` lists what the compiler and the tests read, or try to, and this service doesn't, with the reason: links, names it refuses, files that are too long or no UTF-8, links that lead nowhere, and on Windows `Src` or `Machine.toml`. Without it a page would show a part of the program as if it were all of it.

## 3. API

| Request | Answer |
|---|---|
| `GET /api/project` | `{name, root, url, files: [{path, hash, size}], closed: [{path, reason}]}`. `name` is null when `machine.toml` or `tags.toml` is wrong. `size` is in bytes, `url` is that of the PLC |
| `GET /api/project/files/{path}` | `{path, text, hash}` |
| `PUT /api/project/files/{path}` | body `{text, hash}`; the answer is `{path, hash}` |
| `DELETE /api/project/files/{path}?hash=` | removes the file; the answer is `{}` |
| `POST /api/project/rename` | body `{from, to, hash}`; the answer is `{path, hash}` with the new path. 409 when `to` is there already |
| `POST /api/project/check`, `/build`, `/test` | what `plcctl check`, `build` and `test` give with `--json` |
| `POST /api/project/plan` | body `{other_machine: false}`, may be left out; what `plcctl deploy --plan` gives, with the `crc` of the program |
| `POST /api/project/deploy` | body `{crc, skip_tests: false, other_machine: false}`, all may be left out; what `plcctl deploy` gives, see S-3.4 |
| `GET /api/project/online` | whether the PLC runs these files, see below |

`{path}` is encoded once; `src/main.st` and `src%2Fmain.st` are the same. Every error is `{"error": "text"}`, and a 409 about a changed file has its `hash` too.

| Code | When |
|---|---|
| 400 | a path that S-2.1 refuses, or a body that isn't an object, or with something missing, wrong or unknown in it |
| 403 | another web page, S-1.5 |
| 404 | there is no such file, or no such request |
| 409 | the file has changed, is there already, is gone, is read-only or is open in another program, or another command runs |
| 413, 422 | the file or the body is too long; the file is no UTF-8 text |
| 500 | the system refuses to read or write the file |
| 502 | the PLC can't be reached |
| 503 | too many requests at the same time |

- **S-3.1** A command that ran gives 200, also when it found mistakes: `ok` in the answer tells it, as the exit code does for `plcctl`. Other codes are for requests that didn't lead to a run.
- **S-3.2** One command runs at a time, because two builds would write the same file. Another one gets 409 at once. `online` and requests about files don't count as a command.
- **S-3.3** A deploy goes on when the browser goes away. Its result is then in the log of the service and in the events of the PLC. The log also says when a deploy was told to skip the tests or to allow another machine.
- **S-3.4** `plan` and `deploy` each compile what is on disk at that moment. So a page always sends the `crc` of the plan that the user has seen with the deploy. When the files make another program by then, nothing is sent and `ok` is false: "the files have changed since the plan".

## 4. Does the PLC run these files?

`GET /api/project/online` compiles the files as they are on disk and compares the result with the program in the PLC. It writes nothing.

```json
{"state": "same", "crc": 1782806805, "plc_crc": 1782806805,
 "plc": {"name": "Conveyor_Sorter_1", "state": "RUN"}, "reason": null}
```

- **S-4.1** `same`: the PLC has exactly this program, and the name and scan period of the project. `plc.state` tells whether it runs. Only then may a page show live values next to the code, and only next to text with the `hash` that the file has now: `online` is about the files on disk, not about what a page still shows.
- **S-4.2** `different`: it runs another one. Nobody can tell from here which files that came from.
- **S-4.3** `unknown`: the files have mistakes, or the PLC can't be reached within 3 s. `reason` says which. What isn't known is null: `crc`, or `plc_crc` and `plc`.
- **S-4.4** `other_machine`: the PLC has another name or scan period than the project, by the same check as in a deploy. `reason` says what differs. This also counts when the program is the same.
- A change that doesn't change the compiled program, such as a comment, still counts as `different`: the hash of the sources is a part of the program.

## 5. Not in the first version

Checking text that isn't saved yet, more than one project, messages from the server, git commands, a login.
