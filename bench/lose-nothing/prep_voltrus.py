#!/usr/bin/env python3
"""Sign in to a fresh Voltrus SCADA with its generated admin password and set
another one (the first sign-in must change it): prep_voltrus.py <url> <dir> <new password>."""
import http.cookiejar
import json
import sys
import time
import urllib.request
from pathlib import Path

url, work, new = sys.argv[1], Path(sys.argv[2]), sys.argv[3]
for _ in range(100):
    p = work / "initial-admin-password"
    if p.exists():
        break
    time.sleep(0.2)
old = p.read_text().strip()
jar = http.cookiejar.CookieJar()
op = urllib.request.build_opener(urllib.request.HTTPCookieProcessor(jar))


def post(path, body):
    req = urllib.request.Request(
        url + path, data=json.dumps(body).encode(), headers={"Content-Type": "application/json"}
    )
    with op.open(req, timeout=10) as r:
        return r.status


print(post("/api/v1/auth/login", {"username": "admin", "password": old}))
print(post("/api/v1/auth/change-password", {"old_password": old, "new_password": new}))
