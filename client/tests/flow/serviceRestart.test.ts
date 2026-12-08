import { afterEach, describe, expect, it, vi } from 'vitest'
import { encode } from '@msgpack/msgpack'
import { VoltrusWebSocket, SERVICE_RESTART_CLOSE_CODE } from '../../src/api/websocket'

class FakeWebSocket {
  static all: FakeWebSocket[] = []
  static OPEN = 1
  readyState = 0
  binaryType = ''
  onopen: (() => void) | null = null
  onmessage: ((e: { data: ArrayBuffer }) => void) | null = null
  onclose: ((e?: { code: number }) => void) | null = null
  onerror: (() => void) | null = null
  constructor(public url: string) { FakeWebSocket.all.push(this) }
  send() {}
  close() { this.readyState = 3; this.onclose?.({ code: 1000 }) }
  hear(msg: Record<string, unknown>) {
    const b = encode(msg)
    this.onmessage?.({ data: b.buffer.slice(b.byteOffset, b.byteOffset + b.byteLength) as ArrayBuffer })
  }
}

function connected(): VoltrusWebSocket {
  const ws = new VoltrusWebSocket()
  ws.connect('ws://x/api/v1/ws')
  const sock = FakeWebSocket.all.at(-1)!
  sock.readyState = 1
  sock.onopen?.()
  sock.hear({ type: 'AuthOk' })
  return ws
}

describe('server asks the client to reconnect (close 1012)', () => {
  afterEach(() => { vi.unstubAllGlobals(); vi.useRealTimers(); FakeWebSocket.all = [] })

  it('reconnects within a few hundred milliseconds instead of backing off', () => {
    vi.stubGlobal('WebSocket', FakeWebSocket)
    vi.useFakeTimers()
    const ws = connected()
    const before = FakeWebSocket.all.length
    FakeWebSocket.all.at(-1)!.onclose?.({ code: SERVICE_RESTART_CLOSE_CODE })
    vi.advanceTimersByTime(400)
    expect(FakeWebSocket.all.length).toBe(before + 1)
    ws.disconnect()
  })

  it('an ordinary drop still waits for the backoff', () => {
    vi.stubGlobal('WebSocket', FakeWebSocket)
    vi.useFakeTimers()
    const ws = connected()
    const before = FakeWebSocket.all.length
    FakeWebSocket.all.at(-1)!.onclose?.({ code: 1006 })
    vi.advanceTimersByTime(400)
    expect(FakeWebSocket.all.length).toBe(before)
    vi.advanceTimersByTime(1000)
    expect(FakeWebSocket.all.length).toBe(before + 1)
    ws.disconnect()
  })
})
