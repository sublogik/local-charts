// Local Charts private workspace server. Bind only to loopback. Use a TLS
// reverse proxy for external traffic. No request path, bearer or body logging.
import {createServer} from 'node:http'
import {Readable} from 'node:stream'
import {DatabaseSync} from 'node:sqlite'
import {pathToFileURL} from 'node:url'
import {authorized, exchange, initialize, reply, validToken} from './src/protocol.mjs'

// A packet can take minutes on a slow connection, so an upload ends for going
// quiet, not for being slow. The apps give one request three minutes in all.
// The total here is a little longer, so the app is the one to give up first.
const QUIET = 60_000
const REQUEST = 190_000

export function workspace(filename, token, quiet = QUIET) {
  if (!validToken(token)) throw new Error('Set SYNC_TOKEN to a randomly generated URL-safe token')
  const sqlite = new DatabaseSync(filename)
  sqlite.exec('PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA busy_timeout = 5000')
  const db = {
    query(sql, ...args) {return sqlite.prepare(sql).all(...args)},
    atomic(change) {
      sqlite.exec('BEGIN IMMEDIATE')
      try {
        const result = change()
        sqlite.exec('COMMIT')
        return result
      } catch (error) {
        sqlite.exec('ROLLBACK')
        throw error
      }
    }
  }
  initialize(db)
  let reset = 0
  let denied = 0
  async function handle(input) {
    if (!input.url.startsWith('/v1/') || input.url.includes('..') ||
        input.url.includes('\\')) return reply(404)
    const upload = input.method === 'PUT'
    const request = new Request('http://localhost' + input.url, {
      method: input.method, headers: input.headers,
      body: upload ? Readable.toWeb(input) : null, duplex: 'half'
    })
    if (!authorized(request, token)) {
      const now = Date.now()
      if (now >= reset) {
        reset = now + 60_000
        denied = 0
      }
      return reply(++denied > 20 ? 429 : 401)
    }
    return exchange(request, db)
  }
  const server = createServer({requestTimeout: REQUEST, headersTimeout: 10_000, maxHeaderSize: 8192},
    async (input, output) => {
      try {
        const result = await handle(input)
        const payload = new Uint8Array(await result.arrayBuffer())
        if (!input.complete) output.setHeader('Connection', 'close')
        output.writeHead(result.status, Object.fromEntries(result.headers))
        output.end(payload)
      } catch {
        if (!output.headersSent) output.writeHead(503, {'Cache-Control': 'no-store', Connection: 'close'})
        output.end()
      }
    })
  server.timeout = quiet
  server.maxConnections = 48
  server.on('close', () => sqlite.close())
  return server
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const port = Number(process.env.PORT ?? 8914)
  if (!Number.isInteger(port) || port < 1 || port > 65535) throw new Error('Invalid port')
  process.umask(0o077)
  workspace(process.env.SYNC_DB || 'local-charts.sqlite', process.env.SYNC_TOKEN)
    .listen(port, '127.0.0.1', () => console.log('Local Charts workspace listening on loopback port', port))
}
