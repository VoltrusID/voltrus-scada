# Writes the Ignition setup of the latency benchmark into <out dir>:
#   Fast50/          tag group resource (rate 50 ms): copy into
#                    data/config/resources/core/ignition/tag-group/default/ and restart the gateway
#   calls.json       gateway API calls for ignition-api.mjs: the Modbus TCP device (127.0.0.1:5505, unit 1),
#                    100 OPC tags [default]bench/probe, t001..t099 (HRUS1..HRUS100, tag group Fast50) and
#                    the Perspective project "bench" (one flex tile per tag, value label id VAL_<tag>)
# Usage: python3 ignition-setup.py <out dir>
import base64, io, json, os, sys, zipfile

out = sys.argv[1] if len(sys.argv) > 1 else "."
os.makedirs(f"{out}/Fast50", exist_ok=True)
json.dump({"config": {"mode": "Direct", "oneShot": False, "opcDataMode": "Subscribed", "optWriteTimeout": 60000,
                      "optWrites": False, "rate": 50, "readAfterWrite": False}}, open(f"{out}/Fast50/config.json", "w"), indent=2)
json.dump({"scope": "A", "version": 1, "restricted": False, "overridable": True, "files": ["config.json"], "attributes": {}},
          open(f"{out}/Fast50/resource.json", "w"), indent=2)

names = ["probe" if i == 0 else f"t{i:03d}" for i in range(100)]
settings = {
    "connectivity": {"hostname": "127.0.0.1", "port": 5505, "communicationTimeout": 2000},
    "requestOptimization": {"maxHoldingRegistersPerRequest": 125, "maxHoldingRegistersPerWriteRequest": 123,
                            "maxInputRegistersPerRequest": 125, "maxCoilsPerRequest": 2000,
                            "maxDiscreteInputsPerRequest": 2000, "concurrentRequests": 1, "spanGaps": True},
    "writeRequests": {"writeMultipleRegistersRequestAllowed": True, "forceMultipleRegisterWritesEnabled": False,
                      "writeMultipleCoilsRequestAllowed": True},
    "readRequests": {"readMultipleRegistersRequestAllowed": True, "readMultipleCoilsAllowed": True,
                     "readMultipleDiscreteInputsAllowed": True},
    "advanced": {"reconnectAfterConsecutiveTimeouts": True, "reverseWordOrder": False, "zeroBasedAddressing": False,
                 "maxRetryCount": 1},
    "stringHandling": {"reverseByteOrder": False, "rightJustifyStrings": False, "readRawStrings": False},
}
device = [{"name": "bench", "collection": "core", "enabled": True, "description": "Modbus TCP benchmark device",
           "config": {"profile": {"type": "ModbusTcp"}, "settings": settings}}]
tags = {"name": "bench", "tagType": "Folder", "tags": [
    {"name": n, "tagType": "AtomicTag", "valueSource": "opc", "opcServer": "Ignition OPC UA Server",
     "opcItemPath": f"ns=1;s=[bench]HRUS{i + 1}", "dataType": "Int4", "tagGroup": "Fast50"} for i, n in enumerate(names)]}

def resource(files):
    return json.dumps({"scope": "G", "version": 1, "restricted": False, "overridable": True, "files": files,
                       "attributes": {"lastModification": {"actor": "bench", "timestamp": "2026-12-11T14:30:00Z"}}}, indent=1)

tiles = [{"type": "ia.container.flex", "meta": {"name": f"tile_{n}"}, "position": {"basis": "150px"},
          "props": {"direction": "column", "style": {"margin": "4px", "padding": "6px", "border": "1px solid #ccc"}},
          "children": [
              {"type": "ia.display.label", "meta": {"name": "name"}, "position": {"basis": "20px"}, "props": {"text": n}},
              {"type": "ia.display.label", "meta": {"name": "value", "domId": f"VAL_{n}"}, "position": {"basis": "28px"},
               "props": {"style": {"fontSize": "20px"}},
               "propConfig": {"props.text": {"binding": {"type": "tag", "config": {
                   "mode": "direct", "tagPath": f"[default]bench/{n}", "fallbackDelay": 2.5}}}}}]} for n in names]
view = {"custom": {}, "params": {}, "props": {"defaultSize": {"height": 1080, "width": 1920}},
        "root": {"type": "ia.container.flex", "meta": {"name": "root"},
                 "props": {"direction": "row", "wrap": "wrap", "alignContent": "flex-start"}, "children": tiles}}
buf = io.BytesIO()
with zipfile.ZipFile(buf, "w") as z:
    z.writestr("project.json", json.dumps({"title": "bench", "description": "Latency benchmark", "parent": "",
                                           "enabled": True, "inheritable": False}))
    z.writestr("com.inductiveautomation.perspective/views/Main/view.json", json.dumps(view, indent=1))
    z.writestr("com.inductiveautomation.perspective/views/Main/resource.json", resource(["view.json"]))
    z.writestr("com.inductiveautomation.perspective/page-config/config.json",
               json.dumps({"pages": {"/": {"title": "bench", "viewPath": "Main"}}}, indent=1))
    z.writestr("com.inductiveautomation.perspective/page-config/resource.json", resource(["config.json"]))

calls = [
    {"method": "POST", "path": "/data/api/v1/resources/com.inductiveautomation.opcua/device", "body": device},
    {"method": "POST", "path": "/data/api/v1/tags/import?provider=default&type=json&collisionPolicy=Overwrite", "body": tags},
    {"method": "POST", "path": "/data/api/v1/projects/import/bench?overwrite=true",
     "body": base64.b64encode(buf.getvalue()).decode(), "contentType": "application/zip"},
]
json.dump(calls, open(f"{out}/calls.json", "w"))
