import {test} from 'node:test'
import {strict as assert} from 'node:assert'
import {createCipheriv, createDecipheriv, randomBytes, createHash} from 'node:crypto'
import {once} from 'node:events'
import {request} from 'node:http'
import {copyFile, mkdtemp, readFile, rm, writeFile} from 'node:fs/promises'
import {join, dirname, resolve} from 'node:path'
import {tmpdir} from 'node:os'
import {unstable_dev} from 'wrangler'
import {workspace} from '../server.mjs'
import {MAX_PACKET} from '../src/protocol.mjs'

const digest = bytes => createHash('sha256').update(bytes).digest('hex')
const token = () => randomBytes(32).toString('base64url')
const magic = Buffer.from('LCJ1')

function packet(key, body) {
  const nonce = randomBytes(12)
  const cipher = createCipheriv('aes-256-gcm', key, nonce).setAAD(magic)
  return Buffer.concat([magic, nonce, cipher.update(body), cipher.final(), cipher.getAuthTag()])
}
function open(key, bytes) {
  const decipher = createDecipheriv('aes-256-gcm', key, bytes.subarray(4, 16))
    .setAAD(magic).setAuthTag(bytes.subarray(-16))
  return Buffer.concat([decipher.update(bytes.subarray(16, -16)), decipher.final()])
}

async function host(t, kind, secret) {
  const folder = await mkdtemp(join(resolve(tmpdir()), 'lc-sync-test-'))
  let stop = async () => {}
  t.after(async () => {
    await stop()
    assert.equal(dirname(folder), resolve(tmpdir()))
    await rm(folder, {recursive: true, force: true, maxRetries: 5})
  })
  if (kind === 'node') {
    return async () => {
      await stop()
      const server = workspace(join(folder, 'local.sqlite'), secret)
      server.listen(0, '127.0.0.1')
      await once(server, 'listening')
      stop = () => new Promise(resolve => {
        server.close(resolve)
        server.closeIdleConnections()
      })
      return 'http://127.0.0.1:' + server.address().port
    }
  }
  // Never read an account binding, real local .dev.vars or deployed journal.
  const entry = join(folder, 'index.ts')
  const config = join(folder, 'wrangler.jsonc')
  await copyFile('src/index.ts', entry)
  await copyFile('src/protocol.mjs', join(folder, 'protocol.mjs'))
  const base = JSON.parse(await readFile('wrangler.jsonc', 'utf8'))
  await writeFile(config, JSON.stringify({...base, main: 'index.ts', vars: {SYNC_TOKEN: secret}}))
  return async () => {
    const worker = await unstable_dev(entry, {
      config, ip: '127.0.0.1', port: 0, inspectorPort: 0, local: true,
      persist: false, inspect: false, logLevel: 'error',
      experimental: {disableExperimentalWarning: true, disableDevRegistry: true, forceLocal: true, watch: false}
    })
    stop = () => worker.stop()
    return 'http://127.0.0.1:' + worker.port
  }
}

for (const kind of ['node', 'worker']) {
  test(kind + ' journal accepts encrypted data, survives retries and enforces the one-workspace boundary', async t => {
    const secret = token()
    const key = randomBytes(32)
    const vault = digest(key).slice(0,32)
    const start = await host(t, kind, secret)
    let origin = await start()
    const send = (path = '', body, method = body ? 'PUT' : 'GET', auth = secret) =>
      fetch(origin + '/v1/' + vault + path, {
        method, body, redirect:'error',
        headers:{Authorization:'Bearer ' + auth, 'Content-Type':'application/octet-stream'}
      })
    const index = async () => {
      const result = await send()
      assert.equal(result.status, 200)
      assert.match(result.headers.get('cache-control'), /no-store/)
      return result.json()
    }
    assert.deepEqual(await index(), {v:1, packets:[]})
    assert.equal((await send('', null, 'GET', token())).status, 401)
    assert.equal((await send('?token=invalid')).status, 404)
    const value = '{"v":1,"changes":[]}'
    const bytes = packet(key, value)
    const id = digest(bytes)
    const path = '/' + id
    assert.equal((await send(path)).status, 404)
    assert.equal((await send(path, bytes, 'PUT', token())).status, 401)
    assert.equal((await send(path, bytes.subarray(0,-1))).status, 400)
    assert.equal((await send(path, bytes, 'POST')).status, 405)
    assert.deepEqual(await index(), {v:1, packets:[]})
    // Simulate a connection dropping during upload, then retry the identical
    // packet from the beginning. No partial data can show up in the listing.
    const partial = request(origin + '/v1/' + vault + path, {method:'PUT', headers:{
      Authorization:'Bearer ' + secret, 'Content-Type':'application/octet-stream', 'Content-Length':bytes.length
    }})
    partial.on('error', () => {})
    const ended = new Promise(resolve => partial.once('close', resolve))
    partial.write(bytes.subarray(0,16), () => partial.destroy())
    await ended
    assert.deepEqual(await index(), {v:1, packets:[]})
    const writes = await Promise.all([send(path, bytes), send(path, bytes)])
    assert.deepEqual(writes.map(r => r.status).sort(), [201,204])
    assert.equal((await send(path, packet(key, 'changed'))).status, 400)
    assert.equal((await send(path, null, 'DELETE')).status, 405)
    if (kind === 'node') origin = await start()
    const stored = Buffer.from(await (await send(path)).arrayBuffer())
    assert.deepEqual(stored, bytes)
    assert.equal(open(key, stored).toString(), value)
    assert.deepEqual(await index(), {v:1, packets:[[id, bytes.length]]})
    const other = origin + '/v1/' + randomBytes(16).toString('hex')
    const headers = {Authorization:'Bearer ' + secret, 'Content-Type':'application/octet-stream'}
    assert.equal((await fetch(other, {headers})).status, 409)
    assert.equal((await fetch(other + path, {headers})).status, 404)
    assert.equal((await fetch(other + path, {method:'PUT',headers,body:bytes})).status, 409)
    const badMagic = Buffer.alloc(32)
    assert.equal((await send('/' + digest(badMagic), badMagic)).status, 400)
    const big = packet(key, randomBytes(MAX_PACKET - 32))
    assert.equal((await send('/' + digest(big), big)).status, 201)
    assert.deepEqual(Buffer.from(await (await send('/' + digest(big))).arrayBuffer()), big)
    const beyond = Buffer.concat([big, Buffer.alloc(1)])
    assert.equal((await send('/' + digest(beyond), beyond)).status, 413)
    assert.equal((await index()).packets.length, 2)
  })
}

test('server requires an explicit secret', () => {
  for (const value of [undefined, '', 'test', 'a'.repeat(30) + ' ']) {
    assert.throws(() => workspace(':memory:', value), /SYNC_TOKEN/)
  }
})

test('a slow upload is accepted and only a quiet one is dropped', async t => {
  const secret = token()
  const quiet = 600
  const server = workspace(':memory:', secret, quiet)
  assert.ok(server.requestTimeout > 180_000, 'the apps allow a request three minutes')
  server.listen(0, '127.0.0.1')
  await once(server, 'listening')
  t.after(() => new Promise(resolve => {
    server.close(resolve)
    server.closeAllConnections()
  }))
  const key = randomBytes(32)
  const bytes = packet(key, randomBytes(4000))
  const upload = () => request({
    host: '127.0.0.1', port: server.address().port, method: 'PUT',
    path: '/v1/' + digest(key).slice(0,32) + '/' + digest(bytes),
    headers: {Authorization:'Bearer ' + secret, 'Content-Type':'application/octet-stream',
      'Content-Length':bytes.length}
  })
  const stalled = upload()
  const dropped = new Promise(resolve => stalled.once('error', resolve))
  stalled.write(bytes.subarray(0, 100))
  assert.equal((await dropped).code, 'ECONNRESET')
  const slow = upload()
  const answered = once(slow, 'response')
  // Twice the quiet limit in all, with no pause near it.
  for (let part = 0; part < 12; part++) {
    slow.write(bytes.subarray(part * 300, (part + 1) * 300))
    await new Promise(resolve => setTimeout(resolve, 100))
  }
  slow.end(bytes.subarray(3600))
  const [reply] = await answered
  assert.equal(reply.statusCode, 201)
  reply.resume()
})
