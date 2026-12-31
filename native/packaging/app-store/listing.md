# Mac App Store listing (draft, not submitted)

Name, price and the App Store record are the owner's decision; nothing here is live.

- **Name (30):** Voltrus SCADA (shares the phone app's record), or a record of its own, for example "Voltrus SCADA Studio"
- **Subtitle (30):** HMI designer and operator app
- **Category:** Developer Tools (primary), Business (secondary)
- **Keywords (100):** hmi,plc,modbus,opc ua,siemens,s7,bacnet,dnp3,ethernet ip,automation,mimic,alarm,trend,plant,factory
- **Support / marketing URL:** https://voltrus.id/voltrus-scada/
- **Privacy policy:** https://voltrus.id/privacy/#voltrus-scada (check that it covers the Mac app before submitting)

## Description

Build a complete SCADA project on your Mac, test it without a plant, then deploy it to your Voltrus SCADA server. The same app is the operator console for a running plant.

Studio: design on your own computer
- Start a project in a folder. Its own SCADA runtime runs inside the app while the project is open: nothing to install.
- Draw plant screens: pumps, valves, tanks, instruments and pipes from an ISA-101 style symbol library, with live values, states and flows.
- Set up devices and tags for Modbus, OPC UA, Siemens S7, EtherNet/IP, DNP3 and BACnet.
- Simulate Modbus devices to try alarms, trends and screens before the hardware arrives.
- The project is plain text files, one per device, tag group and screen, so it works with Git.
- Deploy with a review of every change first. The server's previous project is saved in your project folder.

Operator console: run the plant
- Overview, plant screens, alarms, trends and tags, live.
- Acknowledge and shelve alarms, with history and an audit trail.
- Commands go through the server's write policy, with limits and reasons.
- Keyboard first: every page and command from one palette.

Voltrus SCADA is open source (AGPL-3.0). The server runs on Windows, Linux, macOS and Raspberry Pi and is free for commercial use. Paid licences for a site are sold separately to the company and are not needed by this app.

## Review notes

> No account is needed to try the app. On the first screen choose New project under Studio, pick a folder, and the app opens the project with its own local runtime. Turn on Simulate devices on the Project page to feed Modbus tags without hardware.
>
> To see the operator console with live data, enter https://demo.voltrus.id with user "guest" and password "voltrus-demo" (read-only demo plant, public).
>
> network.server: while a project is open, the bundled runtime listens on 127.0.0.1 (port 3100 or the next free one); the app connects to it. network.client: the plant's SCADA server and its PLCs. The bundled helper (Contents/MacOS/voltrus) is that runtime; it inherits the app's sandbox and ends with the project.
>
> Nothing is sold in or unlocked by the app.

## Before submitting

- Try New project from the save panel and Open project after a restart, once, by hand in the TestFlight build.
- App privacy answers, age rating, screenshots (2880x1800 or 2560x1600).
