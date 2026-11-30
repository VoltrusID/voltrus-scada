"""Baseline: Python asyncua (FreeOpcUa) subscription client for opcua-sim, in the documented callback style.

    python asyncua_client.py --url opc.tcp://127.0.0.1:4840 --ns 2 --tags 10000 --interval-ms 1000

Subscribes to Bench.SendTime and Bench.T000000.. (tags - 1 data tags, as bench.py gives Voltrus) with the
subscription settings Voltrus uses: publishing and sampling interval = --interval-ms, queue size 10, discard
oldest, lifetime count 90, keep-alive count 30, at most 5000 notifications per publish. Items are created in
calls of at most the server's MaxMonitoredItemsPerCall (capped at 1000, like Voltrus).

The handler only counts values and, for SendTime, logs the latency; it stores nothing. Prints the lines
bench.py reads: "OPC-UA device bench0 created x/y monitored items", "opcua_bench delivered=..." once a second
and "opcua_bench latency_ms=...".
"""
import argparse
import asyncio
import sys
import time

from asyncua import Client, ua

ITEMS_PER_CALL = 1000


def log(line):
    sys.stdout.write(line + '\n')
    sys.stdout.flush()


class Handler:
    def __init__(self):
        self.delivered = 0
        self.send_time_handle = None

    def datachange_notification(self, node, val, data):
        self.delivered += 1
        if data.monitored_item.ClientHandle == self.send_time_handle:
            log(f'opcua_bench latency_ms={time.time() * 1000 - val:.1f}')


async def stats(handler):
    while True:
        await asyncio.sleep(1)
        log(f'opcua_bench delivered={handler.delivered} superseded=0 allocs=0')


async def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--url', required=True)
    ap.add_argument('--ns', type=int, required=True)
    ap.add_argument('--tags', type=int, required=True)
    ap.add_argument('--interval-ms', type=int, default=1000)
    a = ap.parse_args()

    client = Client(url=a.url, timeout=60)
    async with client:
        handler = Handler()
        params = ua.CreateSubscriptionParameters()
        params.RequestedPublishingInterval = a.interval_ms
        params.RequestedLifetimeCount = 90
        params.RequestedMaxKeepAliveCount = 30
        params.MaxNotificationsPerPublish = 5000
        params.PublishingEnabled = True
        params.Priority = 0
        sub = await client.create_subscription(params, handler)

        limit = await client.get_node(
            ua.ObjectIds.Server_ServerCapabilities_OperationLimits_MaxMonitoredItemsPerCall).read_value()
        per_call = min(ITEMS_PER_CALL, limit) if limit else ITEMS_PER_CALL
        ids = [f'ns={a.ns};s=Bench.SendTime'] + [f'ns={a.ns};s=Bench.T{k:06d}' for k in range(a.tags - 1)]
        nodes = [client.get_node(i) for i in ids]
        ok = 0
        for start in range(0, len(nodes), per_call):
            handles = await sub.subscribe_data_change(nodes[start:start + per_call], queuesize=10,
                                                      sampling_interval=a.interval_ms)
            ok += sum(1 for h in handles if isinstance(h, int))
        # subscribe_data_change hands out client handles from 201 in request order: SendTime came first.
        handler.send_time_handle = 201
        assert sub._monitored_items[201].node.nodeid == nodes[0].nodeid
        log(f'OPC-UA device bench0 created {ok}/{len(nodes)} monitored items')
        await stats(handler)


if __name__ == '__main__':
    asyncio.run(main())
