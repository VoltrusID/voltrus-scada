# Writes bench.fuxap: a FUXA project with one Modbus TCP device (127.0.0.1:5504, unit 1, polled every 50 ms),
# 100 UInt16 holding-register tags and one view with a value widget per tag (the probe is VAL_probe).
# Load it with: curl -X POST -H "Content-Type: application/json" --data-binary @bench.fuxap http://127.0.0.1:1881/api/project
import json, sys
N=100
interval = int(sys.argv[1]) if len(sys.argv) > 1 else 50  # usage: python3 fuxa-project.py [interval_ms]
tags={}
for i in range(N):
    name="probe" if i==0 else f"t{i:03d}"
    tid=f"t_{name}"
    tags[tid]={"id":tid,"name":name,"label":name,"type":"UInt16","memaddress":"400000","address":str(i+1),"divisor":1,"access":None,"options":None,"format":None,"daq":{"enabled":False,"changed":False,"interval":60,"restored":False},"init":"","scale":None}
dev={"id":"d_bench","name":"bench","enabled":True,"type":"ModbusTCP","polling":interval,
     "property":{"address":"127.0.0.1:5504","port":None,"slot":None,"rack":None,"slaveid":"1","connectionOption":"TcpPort","delay":10,"socketReuse":None},
     "tags":tags}
svg=['<svg width="1600" height="900" xmlns="http://www.w3.org/2000/svg" xmlns:svg="http://www.w3.org/2000/svg"><g><title>Layer 1</title>']
items={}
for i in range(N):
    name="probe" if i==0 else f"t{i:03d}"
    x=20+(i%10)*155; y=40+(i//10)*80
    gid=f"VAL_{name}"
    svg.append(f'<text x="{x}" y="{y}" font-family="sans-serif" font-size="12" fill="#555" id="LBL_{name}">{name}</text>')
    svg.append(f'<g text-anchor="start" font-family="sans-serif" stroke-width="0" font-size="20" fill="none" type="svg-ext-value" id="{gid}"><text y="{y+28}" x="{x}" xml:space="preserve" text-anchor="start" font-family="sans-serif" font-size="20" fill="#000000" id="{gid}_t" stroke-width="0">##.##</text></g>')
    items[gid]={"id":gid,"type":"svg-ext-value","name":name,"property":{"events":[],"variableId":f"d_bench^~^t_{name}" if False else f"t_{name}","variableSrc":"d_bench","ranges":[]},"label":"Value"}
svg.append('</g></svg>')
view={"id":"v_bench","name":"bench","profile":{"width":1600,"height":900,"bkcolor":"#ffffffff"},"items":items,"variables":{},"svgcontent":"".join(svg),"type":"svg"}
proj={"version":"1.01","name":"bench","server":{"name":"FUXA Server","id":"0","type":"FuxaServer","property":{}},
      "devices":{"d_bench":dev},"hmi":{"views":[view],"layout":{"start":"v_bench","navigation":{"mode":"void"},"header":{}}},"charts":[]}
json.dump(proj,open("bench.fuxap","w"))
