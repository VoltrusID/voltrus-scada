# Writes flows.json and settings.js for the Node-RED setup of the latency benchmark:
# node-red-contrib-modbus polls holding registers 0..99 of 127.0.0.1:5503 every 50 ms (one read),
# a function node splits the array, FlowFuse Dashboard 2.0 shows one ui-text per tag at /dashboard/page1.
# Usage: python3 nodered-flows.py <node-red user dir> [interval_ms]
import json, sys, pathlib
N = 100
out = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else ".")
interval = sys.argv[2] if len(sys.argv) > 2 else "50"
flows = [
    {"id": "tab1", "type": "tab", "label": "bench"},
    {"id": "base", "type": "ui-base", "name": "bench", "path": "/dashboard", "includeClientData": True,
     "acceptsClientConfig": ["ui-notification", "ui-control"], "showPathInSidebar": False, "navigationStyle": "default"},
    {"id": "theme", "type": "ui-theme", "name": "Default",
     "colors": {"surface": "#ffffff", "primary": "#0094CE", "bgPage": "#eeeeee", "groupBg": "#ffffff", "groupOutline": "#cccccc"},
     "sizes": {"pagePadding": "12px", "groupGap": "12px", "groupBorderRadius": "4px", "widgetGap": "12px"}},
    {"id": "page", "type": "ui-page", "name": "Overview", "ui": "base", "path": "/page1", "icon": "home", "layout": "grid",
     "theme": "theme", "order": 1, "className": "", "visible": "true", "disabled": "false"},
    {"id": "grp", "type": "ui-group", "name": "Tags", "page": "page", "width": "12", "height": "1", "order": 1,
     "showTitle": True, "className": "", "visible": "true", "disabled": "false"},
    {"id": "mbc", "type": "modbus-client", "name": "bench", "clienttype": "tcp", "bufferCommands": True,
     "stateLogEnabled": False, "queueLogEnabled": False, "failureLogEnabled": True, "tcpHost": "127.0.0.1", "tcpPort": "5503",
     "tcpType": "DEFAULT", "serialPort": "/dev/ttyUSB", "serialType": "RTU-BUFFERD", "serialBaudrate": "9600",
     "serialDatabits": "8", "serialStopbits": "1", "serialParity": "none", "serialConnectionDelay": "100",
     "serialAsciiResponseStartDelimiter": "0x3A", "unit_id": "1", "commandDelay": "1", "clientTimeout": "1000",
     "reconnectOnTimeout": True, "reconnectTimeout": "2000", "parallelUnitIdsAllowed": True},
    {"id": "rd", "type": "modbus-read", "z": "tab1", "name": "poll 100 tags", "topic": "", "showStatusActivities": False,
     "logIOActivities": False, "showErrors": False, "unitid": "1", "dataType": "HoldingRegister", "adr": "0",
     "quantity": str(N), "rate": interval, "rateUnit": "ms", "delayOnStart": False, "startDelayTime": "", "server": "mbc",
     "useIOFile": False, "ioFile": "", "useIOForPayload": False, "emptyMsgOnFail": False, "x": 150, "y": 100, "wires": [["split"]]},
    {"id": "split", "type": "function", "z": "tab1", "name": "one message per tag",
     "func": "return msg.payload.map((v) => ({ payload: v }));", "outputs": N, "x": 400, "y": 100,
     "wires": [[f"t{i}"] for i in range(N)]},
]
for i in range(N):
    flows.append({"id": f"t{i}", "type": "ui-text", "z": "tab1", "group": "grp", "order": i + 1, "width": "3", "height": "1",
                  "name": "", "label": "probe" if i == 0 else f"t{i:03d}", "format": "{{msg.payload}}", "layout": "row-spread",
                  "style": False, "font": "", "fontSize": 16, "color": "#717171", "className": "", "x": 650, "y": 100 + i * 20, "wires": []})
(out / "flows.json").write_text(json.dumps(flows, indent=1))
(out / "settings.js").write_text("module.exports = { uiPort: 1880, uiHost: '127.0.0.1', flowFile: 'flows.json', userDir: __dirname, "
                                 "credentialSecret: false, logging: { console: { level: 'warn' } }, editorTheme: { tours: false } };\n")
