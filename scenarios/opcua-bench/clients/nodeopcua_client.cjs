// Baseline: a plain node-opcua client (the library Node-RED's node-red-contrib-opcua is built on) for opcua-sim.
//
//   NODE_OPCUA_DIR=<dir with node_modules> node nodeopcua_client.cjs --url opc.tcp://127.0.0.1:4840 --ns 2 \
//       --tags 10000 --interval-ms 1000
//
// Subscribes to Bench.SendTime and Bench.T000000.. (tags - 1 data tags, as bench.py gives Voltrus) with the
// subscription settings Voltrus uses: publishing and sampling interval = --interval-ms, queue size 10, discard
// oldest, lifetime count 90, keep-alive count 30, at most 5000 notifications per publish, source timestamps.
// Items go through ClientSubscription.monitorItems (a ClientMonitoredItemGroup), one group per call of at most
// the server's MaxMonitoredItemsPerCall (capped at 1000, like Voltrus).
//
// The "changed" handler only counts values and, for SendTime, logs the latency; it stores nothing. Prints the
// lines bench.py reads, like asyncua_client.py.
"use strict";
const path = require("path");
const opcua = require(path.join(process.env.NODE_OPCUA_DIR, "node_modules", "node-opcua-client"));
const { OPCUAClient, AttributeIds, TimestampsToReturn, MessageSecurityMode, SecurityPolicy, ClientSubscription } =
  opcua;

const ITEMS_PER_CALL = 1000;

function arg(name, fallback) {
  const i = process.argv.indexOf(`--${name}`);
  return i > 0 ? process.argv[i + 1] : fallback;
}

function log(line) {
  process.stdout.write(line + "\n");
}

async function main() {
  const url = arg("url");
  const ns = Number(arg("ns"));
  const tags = Number(arg("tags"));
  const interval = Number(arg("interval-ms", "1000"));

  const client = OPCUAClient.create({
    applicationName: "opcua-bench-node-opcua",
    endpointMustExist: false,
    securityMode: MessageSecurityMode.None,
    securityPolicy: SecurityPolicy.None,
    connectionStrategy: { maxRetry: 3, initialDelay: 500 },
  });
  await client.connect(url);
  const session = await client.createSession();
  const subscription = ClientSubscription.create(session, {
    requestedPublishingInterval: interval,
    requestedLifetimeCount: 90,
    requestedMaxKeepAliveCount: 30,
    maxNotificationsPerPublish: 5000,
    publishingEnabled: true,
    priority: 0,
  });
  await new Promise((resolve, reject) => {
    subscription.once("started", resolve);
    subscription.once("internal_error", reject);
  });

  const limit = (
    await session.read({
      nodeId: "ns=0;i=11714", // Server_ServerCapabilities_OperationLimits_MaxMonitoredItemsPerCall
      attributeId: AttributeIds.Value,
    })
  ).value.value;
  const perCall = limit ? Math.min(ITEMS_PER_CALL, limit) : ITEMS_PER_CALL;

  const ids = [`ns=${ns};s=Bench.SendTime`];
  for (let k = 0; k < tags - 1; k++) ids.push(`ns=${ns};s=Bench.T${String(k).padStart(6, "0")}`);

  let delivered = 0;
  let ok = 0;
  for (let start = 0; start < ids.length; start += perCall) {
    const chunk = ids.slice(start, start + perCall).map((nodeId) => ({ nodeId, attributeId: AttributeIds.Value }));
    const group = await subscription.monitorItems(
      chunk,
      { samplingInterval: interval, queueSize: 10, discardOldest: true },
      TimestampsToReturn.Source,
    );
    const first = start === 0;
    group.on("changed", (_item, dataValue, index) => {
      delivered++;
      if (first && index === 0) log(`opcua_bench latency_ms=${(Date.now() - dataValue.value.value).toFixed(1)}`);
    });
    ok += group.monitoredItems.filter((m) => m.statusCode.isGood()).length;
  }
  log(`OPC-UA device bench0 created ${ok}/${ids.length} monitored items`);
  setInterval(() => log(`opcua_bench delivered=${delivered} superseded=0 allocs=0`), 1000);
}

main().catch((e) => {
  log(`OPC-UA device bench0 error: ${e && e.message}`);
  process.exit(1);
});
