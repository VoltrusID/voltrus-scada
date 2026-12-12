#!/usr/bin/env python3
"""Run the test's minimal MQTT broker on its own (for the latency runs with the
publisher on): python3 broker.py [port]. Counts the messages it acknowledged."""
import asyncio
import sys
import time

import lose_nothing as ln


async def main():
    if len(sys.argv) > 1:
        ln.MQTT_PORT = int(sys.argv[1])
    b = ln.Broker()
    await b.start()
    print(f"broker on {ln.MQTT_PORT}", flush=True)
    last = 0
    while True:
        await asyncio.sleep(10)
        n = len(b.got)
        print(f"{time.strftime('%H:%M:%S')} {n} messages (+{n - last})", flush=True)
        last = n


asyncio.run(main())
