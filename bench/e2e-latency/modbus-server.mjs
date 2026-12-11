// Minimal Modbus TCP server (function codes 3 and 4, plus 6 and 16 so products can write).
// It holds `count` 16-bit registers in memory. The harness changes a register in the same
// process and takes t0 right before the change, so the "machine change" and the browser
// timestamps share one clock.
import net from "node:net";

export function startModbusServer({ port, count = 1000, host = "127.0.0.1" }) {
  const regs = new Uint16Array(count);
  let reads = 0;
  // Time of the first read that covered each register after its last change (null until read).
  const firstReadAfterSet = new Map();
  const sockets = new Set();
  const server = net.createServer((sock) => {
    sockets.add(sock);
    sock.on("close", () => sockets.delete(sock));
    sock.setNoDelay(true);
    let buf = Buffer.alloc(0);
    sock.on("data", (chunk) => {
      buf = Buffer.concat([buf, chunk]);
      while (buf.length >= 7) {
        const len = buf.readUInt16BE(4);
        if (buf.length < 6 + len) break;
        const frame = buf.subarray(0, 6 + len);
        buf = buf.subarray(6 + len);
        sock.write(handle(frame));
      }
    });
    sock.on("error", () => {});
  });

  function reply(frame, pdu) {
    const out = Buffer.alloc(7 + pdu.length);
    frame.copy(out, 0, 0, 4); // transaction id + protocol id
    out.writeUInt16BE(pdu.length + 1, 4);
    out[6] = frame[6]; // unit id
    pdu.copy(out, 7);
    return out;
  }

  function exception(frame, fc, code) {
    return reply(frame, Buffer.from([fc | 0x80, code]));
  }

  function handle(frame) {
    const fc = frame[7];
    const addr = frame.readUInt16BE(8);
    if (fc === 3 || fc === 4) {
      const qty = frame.readUInt16BE(10);
      if (qty < 1 || qty > 125 || addr + qty > count) return exception(frame, fc, 2);
      reads++;
      const now = Date.now();
      for (const [a, t] of firstReadAfterSet) if (t === null && a >= addr && a < addr + qty) firstReadAfterSet.set(a, now);
      const pdu = Buffer.alloc(2 + qty * 2);
      pdu[0] = fc;
      pdu[1] = qty * 2;
      for (let i = 0; i < qty; i++) pdu.writeUInt16BE(regs[addr + i], 2 + i * 2);
      return reply(frame, pdu);
    }
    if (fc === 6) {
      if (addr >= count) return exception(frame, fc, 2);
      regs[addr] = frame.readUInt16BE(10);
      return reply(frame, frame.subarray(7, 12));
    }
    if (fc === 16) {
      const qty = frame.readUInt16BE(10);
      if (addr + qty > count) return exception(frame, fc, 2);
      for (let i = 0; i < qty; i++) regs[addr + i] = frame.readUInt16BE(13 + i * 2);
      return reply(frame, frame.subarray(7, 12));
    }
    return exception(frame, fc, 1);
  }

  return new Promise((resolve) => {
    server.listen(port, host, () =>
      resolve({
        regs,
        set(addr, value) {
          regs[addr] = value;
          firstReadAfterSet.set(addr, null);
        },
        firstReadAfterSet(addr) {
          return firstReadAfterSet.get(addr) ?? null;
        },
        get reads() {
          return reads;
        },
        close: () =>
          new Promise((r) => {
            server.close(r);
            for (const s of sockets) s.destroy();
          }),
      }),
    );
  });
}
