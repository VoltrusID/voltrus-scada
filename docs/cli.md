# Command-line client

The `voltrus` program is the server and its own command-line client. The
client commands talk to a running server over its REST API, on the same
computer or across the network, so a site can be run from a terminal, a
script or a CI job without opening the web UI:

```sh
voltrus login --server https://scada.plant.local:3000
voltrus status
voltrus tags read food/ac903_pt
voltrus alarms active
voltrus history food/ac903_pt --last 24h --agg avg --interval 15m -o csv > trend.csv
voltrus project diff ./site      # exit 3: the server differs from the files
voltrus project apply ./site --yes
```

The local commands (`backup`, `restore`, `db`, `station`, `service`,
`project export|import|validate`, ...) work on a database on this computer and
are unchanged; `voltrus --help` lists both kinds.

Every command and subcommand has `--help`.

## Connecting

| Option | Environment | Meaning |
|---|---|---|
| `--server URL` | `VOLTRUS_SERVER` | The server, e.g. `https://scada.plant.local:3000`. A bare `host:port` means `http://`. |
| `--token KEY` | `VOLTRUS_TOKEN` | An API key, sent as `X-API-Key`. Prefer the environment variable: options are visible in the process list. |
| `--profile NAME` | `VOLTRUS_PROFILE` | A saved server (see below). |
| | `VOLTRUS_USER`, `VOLTRUS_PASSWORD` | Sign in with a user name and password for this one command; nothing is saved. For CI jobs that need an admin (see [CI](#ci-and-scripts)). |
| `--insecure` | | Accept a certificate no trusted authority signed (a self-signed server). |
| `--ca-cert PEM` | | Trust the authority in this PEM file instead. |
| `--timeout SECS` | | Seconds to wait for each request (default 30). |

Without `--server`, a command uses the default profile (or the only one).
With `--server` and no token, it uses the credential of a saved profile for
the same URL, if there is one.

### Profiles: `login`, `logout`, `remote`

```sh
voltrus login --server https://scada.plant.local:3000            # asks for user and password
echo "$PW" | voltrus login --server https://scada:3000 --user ci --password-stdin
echo "$KEY" | voltrus login --server https://scada:3000 --token-stdin   # save an API key
voltrus login --profile plant2            # sign in again to a saved server
voltrus whoami
voltrus remote list
voltrus remote add lab http://192.168.10.5:3000
voltrus remote use lab
voltrus remote show
voltrus logout                            # revokes the session on the server too
voltrus remote remove lab
```

`login` saves the server as a profile named after its host (or `--name`)
and makes it the default (unless `--no-default`). When the account must
change its password first (a new account, or the first admin sign-in), `login`
asks for a new one on a terminal.

Profiles live in `cli.toml`:

- Linux, macOS: `$XDG_CONFIG_HOME/voltrus/cli.toml`, else `~/.config/voltrus/cli.toml`
- Windows: `%APPDATA%\Voltrus SCADA\cli.toml`
- `VOLTRUS_CLI_CONFIG=/path/cli.toml` overrides both.

The file is written readable by its owner only (mode 0600, the folder 0700;
on Windows `%APPDATA%` is per user). It holds an API key, or the session of a
password sign-in (the same access and refresh tokens a browser keeps as
cookies; the client refreshes them as a browser does and saves the new ones).
Passwords are never stored, and no command prints a credential.

A session lasts as long as the server lets a browser session last (seven days
of refresh tokens in Voltrus SCADA; the Enterprise edition may set idle and
absolute limits). After that, `login` again. API keys last until they expire
or are deleted.

### Roles

The server decides what a credential may do; the client never works around
it:

| Credential | Read | Write tags, acknowledge and shelve alarms | Users, audit log, `project pull/diff/apply`, `screens export` |
|---|---|---|---|
| viewer | yes | no | no |
| operator | yes | yes | no |
| admin | yes | yes | yes |
| API key, role `api` | yes | no | no |
| API key, role `integration` | yes | yes (with a `write` scope when scopes are set) | no: keys never reach the admin routes |

A refused action ends with exit code 5 and the server's reason.

## Output

`-o table` (default) is for people. `-o json` prints the server's own field
names, so scripts can rely on them; streams (`watch`, `--follow`) print one
JSON object per line. `-o csv` prints a header row and one row per record.
`-q` drops the notes and progress lines written to stderr. Times in tables
are local; JSON and CSV carry Unix seconds or milliseconds (and RFC 3339 UTC
where a `time` column is named so).

Times in options (`--from`, `--to`, `--since`, `--at`) take `now`, a span
back from now (`90s`, `15m`, `2h`, `7d`, `2h ago`), RFC 3339
(`2026-12-30T08:00:00Z`, `2026-12-30T15:00:00+07:00`), local time
(`2026-12-30 08:00`, `2026-12-30`), or Unix seconds.

## Exit codes

| Code | Meaning |
|---|---|
| 0 | Done. |
| 1 | The command failed (the server refused a value, a write ended `failed`, ...). |
| 2 | Wrong arguments, or a confirmation was needed and not given (no terminal and no `--yes`). |
| 3 | `project diff`: the server differs from the files. `--check`: the check found a problem. |
| 4 | Not signed in, or the credential was refused or expired. |
| 5 | Permission denied: the role may not do this. |
| 6 | Not found: the tag, alarm, user, screen, device or profile does not exist. |
| 7 | The server cannot be reached (network, TLS, timeout). |

The local commands keep their own codes (`service status`: 0 running,
3 stopped, 4 not installed).

## Status and devices

```sh
voltrus status                 # health, version, devices online, alarms, host load
voltrus status --check         # exit 3 when not healthy or a device is offline
voltrus devices list           # protocol, status, tags, good/uncertain/bad values, last update
voltrus devices get s7_1 -o json   # one device with its current values
```

## Tags

A tag is named by its id, `device/key` (as in project files), its path, its
key, or its name; a name that matches several tags is refused with the
candidates.

```sh
voltrus tags list --search pressure          # also --device, --path
voltrus tags get food/ac903_pt
voltrus tags read                            # every current value
voltrus tags read food/ac903_pt food/at701_ppm -o json
voltrus tags watch food/ac903_pt             # live, until Ctrl-C
voltrus tags watch --device food --duration 5m -o json > capture.ndjson
voltrus tags watch food/ac903_pt --count 1 -o json   # wait for the next value
```

`watch` uses the server's live stream (Server-Sent Events, the fallback
of the WebSocket), so it works through proxies that refuse WebSocket.

### Writes

```sh
voltrus tags write tic304_sp 72.5                     # shows the current value, asks
voltrus tags write tic304_sp 72.5 --reason "recipe B" --yes --wait
voltrus tags write pump_start on --yes                # on/off, true/false: 1/0
voltrus tags write tic304_sp 70 --at "2026-12-31 06:00" --yes   # scheduled
```

A write goes through the tag's write policy on the server (limits, rate,
confirmation, reason) exactly as a write from a screen. Without a terminal,
a write needs `--yes`. `--wait` waits until the device confirmed it (`acked`)
and exits 1 when it ended `failed`, `expired` or `cancelled`.

## Alarms

```sh
voltrus alarms active                    # every alarm that has not cleared
voltrus alarms active --check            # exit 3 when any alarm stands (monitoring)
voltrus alarms list --status acknowledged --priority critical --limit 20
voltrus alarms ack 1832 1833
voltrus alarms ack --all --yes
voltrus alarms shelve 1832 --for 2h --reason "sensor being replaced"
voltrus alarms unshelve 1832
voltrus alarms journal 1832              # triggered, acknowledged, shelved, resolved: who and when
voltrus alarms summary
voltrus alarms watch                     # new alarms and state changes as they happen
```

`list --status` takes the server's names: `active` (waiting for an
operator), `unresolved` (not cleared, acknowledged or not; what `alarms
active` shows), `acknowledged`, `shelved`, `all`.

## Events and the audit log

```sh
voltrus events --since 1h --device rtu_7      # recorded protocol events (DNP3, IEC 104, sequence of events)
voltrus events --follow                       # keep printing new ones
voltrus audit --since 1d --action project_import   # admin
voltrus audit --user alice --follow
```

## History

```sh
voltrus history food/ac903_pt --last 1h                        # every stored value
voltrus history food/ac903_pt food/at701_ppm --from "2026-12-29" --to "2026-12-30" -o csv --file day.csv
voltrus history food/ac903_pt --last 24h --agg avg --interval 15m
voltrus history food/ac903_pt food/at701_ppm --last 8h --agg max --interval 1h --wide -o csv
voltrus history food/ac903_pt --last 90d --agg avg --interval 1d --rollup
```

`--agg` is `raw` (default), `avg`, `min`, `max`, `count`, `sum`, `first` or
`last` per `--interval` (any span: `30s`, `5m`, `1h`, `1d`; windows start at
multiples of the interval in UTC). The average is the mean of the stored
values. The client reads the stored values (paged, 10 000 per request) and
aggregates them itself, so long ranges of fast tags take a while;
`--rollup` (with `--interval 1h` or `1d`) reads the server's hourly or daily
rollups instead, which is fast over months and still works after the raw
values passed their retention.

`--wide` writes one column per tag and one row per time, for spreadsheets.
CSV and JSON are the export formats (there is no Parquet writer in the
program).

## Users

Admin only.

```sh
voltrus users list
voltrus users add alice --role operator           # asks for the password twice
echo "$PW" | voltrus users add bot --role viewer --password-stdin
voltrus users disable alice
voltrus users enable alice
voltrus users set-role alice viewer
voltrus users passwd alice
voltrus users remove alice --yes
```

## Screens

```sh
voltrus screens list
voltrus screens export mixing --file mixing.yaml       # admin; --published for the published version
voltrus project apply mixing.yaml --profile other-site --yes   # bring it to another server
```

The export is a project file with that one screen; applying it with the
default `merge` mode changes nothing else.

## Infrastructure as code: `project pull`, `diff`, `apply`

The project format ([project-format.md](project-format.md)) holds the whole
configuration as YAML files keyed by names. Keep them in git, and make
servers match them:

```sh
voltrus project pull ./site                # the server's project into files (or site.yaml)
git diff                                   # what changed on the server since the last pull
voltrus project diff ./site                # what apply would change; exit 3 when anything differs
voltrus project apply ./site               # shows the plan, asks, applies in one transaction
voltrus project apply ./site --yes --publish
voltrus project apply ./site --mode replace --yes   # also deletes what the files do not have
voltrus project apply ./site --dry-run -o json      # the plan only
```

The files are checked on this computer first (the same checks as `voltrus
project validate`). The plan comes from the server: it compares the files with
its database exactly as the import will. Updates list the fields that differ;
values are never shown, so a plan never prints a secret. Secrets in files are
`${ENV}` references, resolved on the server from its own environment.

These commands need an admin session: the project routes are admin-only and
API keys never reach them.

## CI and scripts

A GitHub Actions job that keeps a site in line with the files in the
repository:

```yaml
- name: Plan
  env:
    VOLTRUS_SERVER: https://scada.plant.local:3000
    VOLTRUS_USER: ci-deploy
    VOLTRUS_PASSWORD: ${{ secrets.VOLTRUS_PASSWORD }}
  run: |
    set +e
    voltrus project diff ./site -o json > plan.json
    code=$?
    set -e
    case $code in
      0) echo "In sync" ;;
      3) echo "Changes to apply"; cat plan.json ;;
      *) exit $code ;;
    esac
- name: Apply
  if: github.ref == 'refs/heads/main'
  env:
    VOLTRUS_SERVER: https://scada.plant.local:3000
    VOLTRUS_USER: ci-deploy
    VOLTRUS_PASSWORD: ${{ secrets.VOLTRUS_PASSWORD }}
  run: voltrus project apply ./site --yes
```

Monitoring with any scheduler:

```sh
voltrus status --check -q || notify "SCADA unhealthy"
voltrus alarms active --check -q -o json > /dev/null || notify "alarms standing"
```

A read-only API key (`role: api`) is enough for dashboards and exports:

```sh
export VOLTRUS_SERVER=https://scada.plant.local:3000 VOLTRUS_TOKEN=...
voltrus tags read -o csv > values.csv
```

PowerShell:

```powershell
$env:VOLTRUS_SERVER = "https://scada.plant.local:3000"
$env:VOLTRUS_TOKEN = "..."
voltrus tags read food/ac903_pt -o json | ConvertFrom-Json
```

### Any REST call: `api`

```sh
voltrus api alarms/summary                       # /api/v1 is added
voltrus api /api/v1/data-sources/12/write-policy
voltrus api -X POST api-keys -d '{"name":"grafana","role":"api"}'
voltrus api -X POST project/import -f dry_run=true -d @site.yaml
```

The full API: `voltrus --dump-openapi`, or `/api/docs` on a server.

## Discover devices

```sh
voltrus discover --range 192.168.1.0/24                     # Modbus TCP, JSON (as before)
voltrus discover --range 192.168.1.0/24 --protocol all
voltrus discover --range 10.0.5.0/24 --protocol s7,enip -o csv
voltrus discover --range 10.0.5.20 --protocol opcua --port 4841
voltrus discover --protocol bacnet                          # Who-Is broadcast on this network
```

| Protocol | Default port | Probe |
|---|---|---|
| `modbus` | 502 | Reads a few holding registers on unit 1, 2 or 3 |
| `s7` | 102 | ISO-on-TCP connect and S7 setup (rack 0, slot 1, 2 or 0); reports the PDU size |
| `enip` | 44818 | ListIdentity: vendor, product name, revision, serial |
| `opcua` | 4840 | OPC UA Hello; an Acknowledge means a server, reported with its endpoint URL |
| `dnp3` | 20000 | Link status request to the common outstation addresses (10, 1, 0, 1024) |
| `bacnet` | 47808 | Who-Is broadcast; I-Am answers with device instance and vendor |

Probes connect and identify only; none reads process values beyond Modbus's
register check or writes anything. Ranges are limited to a /24 (254 hosts),
probed 50 at a time; `--timeout-ms` (default 500) is the wait per device.

## Shell completion

```sh
voltrus completions bash > ~/.local/share/bash-completion/completions/voltrus
voltrus completions zsh > "${fpath[1]}/_voltrus"
voltrus completions fish > ~/.config/fish/completions/voltrus.fish
voltrus completions powershell >> $PROFILE
```

The scripts complete every command, the local ones included.
