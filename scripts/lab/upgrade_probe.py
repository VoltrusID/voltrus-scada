#!/usr/bin/env python3
"""Probe the operator view every 0.25 s during an upgrade or failover.

Port of the grid control-centre lab's tools/upgrade_probe.py to Voltrus. Each
probe is GET <url>/api/v1/live with an API key, the request the live views make
when they (re)load. It records whether the node answered, how old the newest live
value was (now minus the newest device ts_ms), the version that answered
(x-voltrus-version) and whether a standby answered (x-voltrus-node-role).

Each tick also sends GET <url>/api/v1/ha/active (no sign-in; 200 only on the
active node of a pair, 404 on a lone node): whether an operator's control
action through the same address would reach the node that acts.

usage:
  upgrade_probe.py run <base_url> <seconds> <out.jsonl>      (VOLTRUS_API_KEY in the environment)
  upgrade_probe.py summary <out.jsonl> [--stale 3]
"""
import gzip
import json
import os
import sys
import time
import urllib.error
import urllib.request

INTERVAL = 0.25
TIMEOUT = 1.0


def probe(url: str, key: str) -> dict:
    t0 = time.time()
    rec = {"t": t0}
    req = urllib.request.Request(url + "/api/v1/live", headers={"X-API-Key": key})
    try:
        with urllib.request.urlopen(req, timeout=TIMEOUT) as r:
            body = json.load(r)
            ts = [d.get("ts_ms") or d.get("timestamp", 0) * 1000 for d in body.get("devices", [])]
            newest = max(ts) if ts else None
            rec.update(
                ok=True,
                status=r.status,
                devices=len(ts),
                age=None if newest is None else round(time.time() - newest / 1000.0, 3),
                version=r.headers.get("x-voltrus-version"),
                role=r.headers.get("x-voltrus-node-role") or "active",
            )
    except urllib.error.HTTPError as e:
        rec.update(ok=False, status=e.code, err="HTTP %d" % e.code)
    except Exception as e:  # noqa: BLE001 - every failure kind is a data point
        rec.update(ok=False, err=type(e).__name__)
    rec["ms"] = round((time.time() - t0) * 1000, 1)
    try:
        with urllib.request.urlopen(url + "/api/v1/ha/active", timeout=TIMEOUT) as r:
            rec["active"] = r.status == 200
    except urllib.error.HTTPError as e:
        rec["active"] = None if e.code == 404 else False
    except Exception:  # noqa: BLE001
        rec["active"] = False
    return rec


def run(url: str, seconds: float, out: str) -> None:
    key = os.environ["VOLTRUS_API_KEY"]
    end = time.time() + seconds
    with open(out, "w") as f:
        while time.time() < end:
            t0 = time.time()
            f.write(json.dumps(probe(url, key)) + "\n")
            f.flush()
            time.sleep(max(0.0, INTERVAL - (time.time() - t0)))


def summary(path: str, stale: float = 3.0) -> dict:
    opener = gzip.open if path.endswith(".gz") else open
    recs = [json.loads(line) for line in opener(path, "rt") if line.strip()]
    fails = [r for r in recs if not r["ok"]]
    longest, start = 0.0, None
    for r in recs:
        if not r["ok"]:
            start = start if start is not None else r["t"]
            longest = max(longest, r["t"] - start + INTERVAL)
        else:
            start = None
    ages = [r["age"] for r in recs if r["ok"] and r.get("age") is not None]
    empty = sum(1 for r in recs if r["ok"] and not r.get("devices"))
    versions = []
    for r in recs:
        v = (r.get("version"), r.get("role"))
        if r["ok"] and (not versions or versions[-1] != v):
            versions.append(v)
    errs = {}
    for r in fails:
        errs[r.get("err", "?")] = errs.get(r.get("err", "?"), 0) + 1
    act = [r for r in recs if r.get("active") is not None]
    if not any(r["active"] for r in act):
        # A lone node answers 404 (None); its failed requests during a restart
        # are False. No probe ever reached an active node: not a pair.
        act = []
    longest_na, start = 0.0, None
    for r in act:
        if not r["active"]:
            start = start if start is not None else r["t"]
            longest_na = max(longest_na, r["t"] - start + INTERVAL)
        else:
            start = None
    res = dict(
        probes=len(recs),
        span_s=round(recs[-1]["t"] - recs[0]["t"], 1) if recs else 0,
        failures=len(fails),
        longest_gap_s=round(longest, 2),
        max_data_age_s=round(max(ages), 2) if ages else None,
        stale_probes=sum(1 for a in ages if a > stale),
        empty_answers=empty,
        errors=errs,
        versions=["%s/%s" % v for v in versions],
        active_share=round(sum(1 for r in act if r["active"]) / len(act), 3) if act else None,
        longest_without_active_s=round(longest_na, 2) if act else None,
    )
    print(f"probes: {res['probes']} over {res['span_s']} s (every {INTERVAL} s)")
    print(f"failed requests: {res['failures']} ({100 * res['failures'] / max(1, len(recs)):.1f} %) {errs or ''}; "
          f"longest unavailable window: {res['longest_gap_s']} s")
    print(f"live data age: max {res['max_data_age_s']} s; answers with data older than {stale} s: {res['stale_probes']}; "
          f"answers without devices: {empty}")
    print("versions seen (version/role): " + " -> ".join(res["versions"][:10]))
    if act:
        print(f"control path (ha/active through the same address): reached the active node in "
              f"{100 * res['active_share']:.1f} % of probes; longest without: {res['longest_without_active_s']} s")
    return res


if __name__ == "__main__":
    if len(sys.argv) >= 5 and sys.argv[1] == "run":
        run(sys.argv[2].rstrip("/"), float(sys.argv[3]), sys.argv[4])
    elif len(sys.argv) >= 3 and sys.argv[1] == "summary":
        stale = float(sys.argv[sys.argv.index("--stale") + 1]) if "--stale" in sys.argv else 3.0
        print(json.dumps(summary(sys.argv[2], stale)))
    else:
        print(__doc__)
        sys.exit(2)
