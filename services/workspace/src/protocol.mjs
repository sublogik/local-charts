// One private server holds one append-only encrypted journal. No names,
// markets, deletion endpoint or server-side knowledge of the pairing code.
import {createHash, timingSafeEqual} from 'node:crypto'

export const MAX_PACKET = 1_500_000
const MAX_BYTES = 128 * 1024 * 1024
const MAX_COUNT = 10_000
// The token was right, so this must not read as a permission problem. The apps
// tell the user to join the workspace that is here or to start a new server.
const OTHER_WORKSPACE = 409
const address = /^\/v1\/([a-f0-9]{32})(?:\/([a-f0-9]{64}))?$/
const encoded = new TextEncoder()

export function validToken(token) {
  return typeof token === 'string' && /^[A-Za-z0-9._~-]{24,256}$/.test(token)
}

export function authorized(request, token) {
  if (!validToken(token)) return false
  const actual = request.headers.get('authorization') ?? ''
  const target = 'Bearer ' + token
  if (actual.length !== target.length || /[^\x20-\x7e]/.test(actual)) return false
  return timingSafeEqual(encoded.encode(target), encoded.encode(actual))
}

export function reply(status, body = null, contentType = 'application/octet-stream') {
  return new Response(body, {status, headers: {
    'Cache-Control': 'private, no-store', 'Content-Type': contentType,
    'X-Content-Type-Options': 'nosniff', 'Referrer-Policy': 'no-referrer'
  }})
}

async function readPacket(request) {
  if (!request.body) return null
  const length = request.headers.get('content-length')
  if (length !== null && (!/^\d+$/.test(length) || Number(length) > MAX_PACKET + 65536)) return null
  const bytes = new Uint8Array(length === null ? MAX_PACKET : Math.min(MAX_PACKET, Number(length)))
  let offset = 0
  const reader = request.body.getReader()
  try {
    while (true) {
      const {done, value} = await reader.read()
      if (done) break
      // Drain a small overrun so the HTTP peer sees the 413 instead of
      // a stream reset. Never retain an oversized buffer.
      const next = offset + value.byteLength
      if (next > MAX_PACKET + 65536) {
        await reader.cancel()
        return null
      }
      if (next <= bytes.length) bytes.set(value, offset)
      offset = next
    }
  } finally {
    reader.releaseLock()
  }
  if (offset > bytes.length || (length !== null && offset !== Number(length))) return null
  return bytes.subarray(0, offset)
}

export function initialize(db) {
  db.query('CREATE TABLE IF NOT EXISTS packets (id TEXT PRIMARY KEY, sealed BLOB NOT NULL)')
  // A list costs one SQLite row read even after months of daily use.
  db.query('CREATE TABLE IF NOT EXISTS workspace (slot INTEGER PRIMARY KEY CHECK (slot = 1), vault TEXT NOT NULL, listing TEXT NOT NULL, bytes INTEGER NOT NULL)')
}

function append(db, vault, id, bytes) {
  return db.atomic(() => {
    const row = db.query('SELECT vault, listing, bytes FROM workspace WHERE slot = 1')[0]
    if (row && row.vault !== vault) return OTHER_WORKSPACE
    if (db.query('SELECT 1 FROM packets WHERE id = ?', id).length) return 204
    const index = row ? JSON.parse(row.listing) : {v: 1, packets: []}
    const size = (row?.bytes ?? 0) + bytes.byteLength
    if (size > MAX_BYTES || index.packets.length >= MAX_COUNT) return 507
    index.packets.push([id, bytes.byteLength])
    db.query('INSERT INTO packets (id, sealed) VALUES (?, ?)', id, bytes)
    db.query('INSERT OR REPLACE INTO workspace (slot, vault, listing, bytes) VALUES (1, ?, ?, ?)',
      vault, JSON.stringify(index), size)
    return 201
  })
}

// Called after the bearer has been checked by the HTTP adapter.
export async function exchange(request, db) {
  const url = new URL(request.url)
  const parts = address.exec(url.pathname)
  if (!parts || url.search || url.hash) return reply(404)
  const [, vault, id] = parts
  if (request.method === 'GET') {
    if (!id) {
      const row = db.query('SELECT vault, listing FROM workspace WHERE slot = 1')[0]
      if (row && row.vault !== vault) return reply(OTHER_WORKSPACE)
      return reply(200, row?.listing ?? '{"v":1,"packets":[]}', 'application/json')
    }
    const row = db.query('SELECT sealed FROM packets JOIN workspace ON slot = 1 WHERE id = ? AND vault = ?', id, vault)[0]
    return row ? reply(200, row.sealed) : reply(404)
  }
  if (request.method !== 'PUT' || !id) return reply(405)
  if (request.headers.get('content-type') !== 'application/octet-stream' ||
      request.headers.has('content-encoding')) return reply(415)
  const bytes = await readPacket(request)
  if (bytes === null) return reply(413)
  if (bytes.byteLength < 32 || bytes[0] !== 76 || bytes[1] !== 67 ||
      bytes[2] !== 74 || bytes[3] !== 49 ||
      createHash('sha256').update(bytes).digest('hex') !== id) return reply(400)
  return reply(append(db, vault, id, bytes))
}
