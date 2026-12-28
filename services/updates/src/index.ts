import { DurableObject } from 'cloudflare:workers'
import { publisher } from './publisher'

const path = '/v1/windows/stable'
const channel = 'windows-stable-v1'
const busy = () => new Response(null, { status: 429, headers: {'Retry-After': '60'} })

function stable(raw: string | null): raw is string {
  return raw !== null && raw.length <= 17 &&
    /^(?:0|[1-9][0-9]{0,4})(?:\.(?:0|[1-9][0-9]{0,4})){2}$/.test(raw) &&
    raw.split('.').every(x => Number(x) <= 65535)
}

function newer(version: string, current: string): boolean {
  const before = current.split('.').map(Number)
  for (const [i, n] of version.split('.').map(Number).entries()) {
    if (n !== before[i]) return n > before[i]!
  }
  return false
}

const bytes = (s: string) => Uint8Array.from(atob(s), c => c.charCodeAt(0))

async function authentic(version: string, signature: string | null): Promise<boolean> {
  if (!signature || !/^[a-zA-Z0-9+/]{86}==$/.test(signature)) return false
  const key = await crypto.subtle.importKey(
    'spki', bytes(publisher), {name: 'ECDSA', namedCurve: 'P-256'}, false, ['verify']
  )
  return crypto.subtle.verify(
    {name: 'ECDSA', hash: 'SHA-256'}, key, bytes(signature),
    new TextEncoder().encode('local-charts/windows/stable/v1/' + version)
  )
}

export default {
  async fetch(request, env): Promise<Response> {
    const url = new URL(request.url)
    if (url.pathname !== path || url.search || (request.body !== null && request.headers.get('Content-Length') !== '0') ||
      request.headers.has('Origin')) return new Response(null, {status: 404})
    const publish = request.method === 'POST'
    if (!publish && (request.method !== 'GET' ||
        request.headers.get('Upgrade')?.toLowerCase() !== 'websocket')) {
      return new Response(null, {status: 426})
    }
    // Native clients send no identifiers. Use the edge-provided source address
    // transiently here only. Never forward it to the channel or keep it in logs.
    const key = request.headers.get('CF-Connecting-IP') || 'local'
    const limiter = publish ? env.ANNOUNCE_LIMIT : env.CONNECT_LIMIT
    if (!(await limiter.limit({key})).success) return busy()
    if (publish) {
      const version = request.headers.get('X-Release-Version')
      if (!stable(version) || !await authentic(version, request.headers.get('X-Release-Signature'))) {
        return new Response(null, {status: 403})
      }
      const result = await env.CHANNELS.getByName(channel).announce(version)
      return new Response(null, {status: result})
    }
    return env.CHANNELS.getByName(channel).fetch('https://channel.invalid/', {
      headers: { Upgrade: 'websocket' },
    })
  },
} satisfies ExportedHandler<Env>

/** Only the trusted Worker can call this class. One hibernating channel,
 * one monotonic public version, no installer proxy and no participant records. */
export class ReleaseChannel extends DurableObject<Env> {
  current: string | undefined

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env)
    this.current = ctx.storage.kv.get<string>('latest')
  }

  async announce(version: string): Promise<number> {
    if (this.current && !newer(version, this.current)) {
      return this.current === version ? 204 : 409
    }
    this.ctx.storage.kv.put('latest', version)
    this.current = version
    for (const socket of this.ctx.getWebSockets()) {
      try { socket.send(version) } catch { socket.close(1011, 'Reconnect') }
    }
    return 201
  }

  async fetch(): Promise<Response> {
    if (this.ctx.getWebSockets().length >= 512) return busy()
    const [client, server] = Object.values(new WebSocketPair()) as [WebSocket, WebSocket]
    this.ctx.acceptWebSocket(server)
    if (this.current) server.send(this.current)
    return new Response(null, {status: 101, webSocket: client})
  }

  webSocketMessage(socket: WebSocket): void {
    socket.close(1008, 'Read-only')
  }

  webSocketError(socket: WebSocket): void {
    socket.close(1011, 'Reconnect')
  }
}
