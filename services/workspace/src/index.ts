import {DurableObject} from 'cloudflare:workers'
import {authorized, exchange, initialize, reply, type JournalDB} from './protocol.mjs'

type Bindings = Env & {SYNC_TOKEN?: string}

export default {
  async fetch(request, env): Promise<Response> {
    const url = new URL(request.url)
    if (url.protocol !== 'https:' && !['127.0.0.1','localhost'].includes(url.hostname)) return reply(403)
    if (!authorized(request, env.SYNC_TOKEN)) {
      const key = request.headers.get('CF-Connecting-IP') ?? 'missing'
      const {success} = await env.INVALID_LIMIT.limit({key})
      return reply(success ? 401 : 429)
    }
    // Never pass credentials to storage or introduce a per-path namespace.
    // Exactly one journal is available to this private installation.
    const headers = new Headers()
    for (const field of ['Content-Type', 'Content-Length', 'Content-Encoding']) {
      const value = request.headers.get(field)
      if (value !== null) headers.set(field, value)
    }
    const target = env.PRIVATE_JOURNAL.getByName('local-charts-v1')
    return target.fetch(new Request(request, {headers}))
  }
} satisfies ExportedHandler<Bindings>

export class Workspace extends DurableObject<Bindings> {
  private readonly db: JournalDB

  constructor(ctx: DurableObjectState, env: Bindings) {
    super(ctx, env)
    this.db = {
      query: (sql, ...args) => ctx.storage.sql.exec(sql, ...args).toArray(),
      atomic: (change) => ctx.storage.transactionSync(change)
    }
    initialize(this.db)
  }

  async fetch(request: Request): Promise<Response> {
    try {
      return await exchange(request, this.db)
    } catch {
      return reply(503)
    }
  }
}
