// One adapter per product: how to sign in, which page to open and which element shows the probe tag.
// Each product is set up beforehand to poll the harness's Modbus server (127.0.0.1:<port>, its own port
// per product so products left running do not read each other's server; unit 1,
// holding register 0 = the probe tag) at the stated interval; see README.md for each setup.
// The harness marks the probe element with data-bench-probe; it never changes the product's page.

// Mark the smallest element that contains `label` and a number: the tile, card or widget of the probe tag.
async function markTile(page, { root = "body", label, within }) {
  await page.waitForFunction(
    ({ root, label, within }) => {
      const scope = document.querySelector(root);
      if (!scope) return false;
      const candidates = [...scope.querySelectorAll(within)].filter((el) => {
        const t = el.textContent ?? "";
        return t.toLowerCase().includes(label.toLowerCase()) && /\d/.test(t);
      });
      if (!candidates.length) return false;
      candidates.sort((a, b) => (a.textContent?.length ?? 0) - (b.textContent?.length ?? 0));
      candidates[0].setAttribute("data-bench-probe", "");
      return true;
    },
    { root, label, within },
    { timeout: 60_000 },
  );
}

export const adapters = {
  // Voltrus SCADA: the operator dashboard (Overview, Grid view), the tile of the tag "probe".
  voltrus: {
    port: 5502,
    probeSelector: "[data-bench-probe]",
    async open({ page, args }) {
      const url = args.url ?? "http://127.0.0.1:3200";
      await page.goto(url + "/");
      await page.fill("#login-username", args.user ?? "admin");
      await page.fill("#login-password", args.password);
      await page.keyboard.press("Enter");
      await markTile(page, { label: "probe", within: ".react-grid-item" });
    },
    async version({ args }) {
      const r = await fetch((args.url ?? "http://127.0.0.1:3200") + "/api/v1/health").catch(() => null);
      const j = r?.ok ? await r.json().catch(() => null) : null;
      return j?.version ?? r?.headers.get("x-voltrus-version") ?? null;
    },
  },

  // Node-RED with FlowFuse Dashboard 2.0: one modbus-read node (node-red-contrib-modbus) polls the
  // 100 registers, a function node splits them, one ui-text widget per tag. Flow: nodered-flows.py.
  "node-red": {
    port: 5503,
    probeSelector: "[data-bench-probe]",
    async open({ page, args }) {
      await page.goto((args.url ?? "http://127.0.0.1:1880") + "/dashboard/page1");
      await markTile(page, { label: "probe", within: ".nrdb-ui-text" });
    },
  },

  // FUXA: one Modbus TCP device polled every 50 ms, one view with a value widget per tag
  // (fuxa-project.py writes the project, loaded with POST /api/project).
  fuxa: {
    port: 5504,
    probeSelector: '[id="VAL_probe"]',
    async open({ page, args }) {
      await page.goto((args.url ?? "http://127.0.0.1:1881") + "/home");
      await page.waitForSelector('[id="VAL_probe"]', { timeout: 60_000 });
    },
  },

  // Ignition (Perspective): a Modbus TCP device (Modbus Driver v2), 100 OPC tags in a 50 ms tag group,
  // one Perspective view with a label per tag bound to it (setups/ignition-setup.py writes the files).
  ignition: {
    port: 5505,
    probeSelector: '[id="VAL_probe"]',
    async open({ page, args }) {
      await page.goto((args.url ?? "http://127.0.0.1:8088") + "/data/perspective/client/bench");
      await page.waitForSelector('[id="VAL_probe"]', { timeout: 90_000 });
    },
  },
};
