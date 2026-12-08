// Live feed from the server this page is served by: WebTransport first, WebSocket fallback
// (PLAN §9). `?transport=ws` forces the fallback, for testing.
import init, { FrameReader, decode_datagram, hello_frame, is_datagram } from '~~/wasm/crosslink_wasm.js'

export interface Info {
  name: string
  world_id: string
  wt_port: number
  cert_sha256: string | null
  browser_feed: boolean
}

export interface CraftRow {
  id: string
  owner: string
  body: number
  radius: number // m from the body's centre
  speed: number // m/s, inertial
  onRails: boolean
  landed: boolean
  ut: number
  seq: number
  receivedAt: number // Date.now()
}

export interface ClockMsg { ut: number, rate: number, paused: boolean }

const hex = (id: bigint) => id.toString(16).padStart(16, '0')
const norm = (v: number[]) => Math.hypot(...v)

export function useFeed() {
  const info = ref<Info | null>(null)
  const status = ref('Starting…')
  const transport = ref('')
  const note = ref('')
  const clock = ref<ClockMsg | null>(null)
  const craft = ref<Record<string, CraftRow>>({})

  // Messages are plain objects shaped like the Rust enums: { Variant: {...} }.
  function handle(msg: Record<string, any>) {
    const [kind, m] = Object.entries(msg)[0] ?? []
    switch (kind) {
      case 'Welcome':
        status.value = `Watching world "${m.world_id}" as ${m.granted_role}`
        break
      case 'Reject':
        status.value = `Refused: ${m.reason}`
        break
      case 'CraftDefinition': {
        const id = hex(m.craft_id)
        craft.value[id] ??= { id, owner: '', body: 0, radius: 0, speed: 0, onRails: true, landed: false, ut: 0, seq: 0, receivedAt: 0 }
        break
      }
      case 'CraftRemoved':
        delete craft.value[hex(m.craft_id)]
        break
      case 'Clock':
        clock.value = m
        break
      case 'CraftState': {
        const id = hex(m.craft_id)
        const row = craft.value[id]
        if (!row || m.seq <= row.seq) return
        Object.assign(row, {
          owner: m.owner === undefined ? 'server' : `#${m.owner}`,
          body: m.body_id,
          radius: norm(m.pos_inertial),
          speed: norm(m.vel_inertial),
          onRails: m.on_rails,
          landed: m.landed,
          ut: m.ut,
          seq: m.seq,
          receivedAt: Date.now(),
        })
        break
      }
    }
  }

  async function viaWebTransport(i: Info) {
    const options: WebTransportOptions = {}
    if (i.cert_sha256) {
      const value = new Uint8Array(i.cert_sha256.match(/../g)!.map(b => parseInt(b, 16)))
      options.serverCertificateHashes = [{ algorithm: 'sha-256', value }]
    }
    const wt = new WebTransport(`https://${location.hostname}:${i.wt_port}/`, options)
    await wt.ready
    const stream = await wt.createBidirectionalStream()
    const writer = stream.writable.getWriter()
    await writer.write(hello_frame('browser'))
    transport.value = 'WebTransport'
    wt.closed.then(() => (status.value = 'Disconnected'), e => (status.value = `Disconnected: ${e}`))

    const frames = new FrameReader()
    ;(async () => {
      const reader = stream.readable.getReader()
      for (;;) {
        const { value, done } = await reader.read()
        if (done) return
        for (const m of frames.push(value)) handle(m)
      }
    })()
    ;(async () => {
      const reader = wt.datagrams.readable.getReader()
      for (;;) {
        const { value, done } = await reader.read()
        if (done) return
        handle(decode_datagram(value))
      }
    })()
  }

  function viaWebSocket() {
    return new Promise<void>((resolve, reject) => {
      const ws = new WebSocket(`wss://${location.host}/ws`)
      ws.binaryType = 'arraybuffer'
      const frames = new FrameReader()
      ws.onopen = () => {
        ws.send(hello_frame('browser'))
        transport.value = 'WebSocket'
        resolve()
      }
      ws.onerror = () => reject(new Error('WebSocket failed'))
      ws.onclose = () => (status.value = 'Disconnected')
      ws.onmessage = (e) => {
        const bytes = new Uint8Array(e.data as ArrayBuffer)
        if (is_datagram(bytes)) handle(decode_datagram(bytes))
        else for (const m of frames.push(bytes)) handle(m)
      }
    })
  }

  onMounted(async () => {
    try {
      await init()
      const i: Info = await (await fetch('/api/info')).json()
      info.value = i
      if (!i.browser_feed) {
        status.value = 'This server does not let browsers watch yet (start it with --dev-no-auth).'
        return
      }
      status.value = 'Connecting…'
      const forceWs = new URLSearchParams(location.search).get('transport') === 'ws'
      if (!forceWs && 'WebTransport' in window) {
        try {
          return await viaWebTransport(i)
        }
        catch (e) {
          note.value = `WebTransport failed (${e}); using the WebSocket fallback.`
        }
      }
      else {
        note.value = forceWs ? 'WebSocket forced by ?transport=ws.' : 'This browser has no WebTransport; using the WebSocket fallback.'
      }
      if (i.cert_sha256) {
        note.value += ' The server uses a self-signed certificate: the fallback works only because this page\'s certificate was accepted.'
      }
      await viaWebSocket()
    }
    catch (e) {
      status.value = `Cannot connect: ${e}`
    }
  })

  return { info, status, transport, note, clock, craft }
}
