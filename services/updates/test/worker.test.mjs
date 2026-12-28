import {test} from 'node:test'
import {strict as assert} from 'node:assert'
import {generateKeyPairSync, sign} from 'node:crypto'
import {once} from 'node:events'
import {copyFile, mkdtemp, rm, writeFile} from 'node:fs/promises'
import {join, dirname, resolve} from 'node:path'
import {tmpdir} from 'node:os'
import {unstable_dev} from 'wrangler'

// Each run has its own signing pair, an empty database and a random loopback
// port. Never read the release key, call the public Worker or use cloud storage.
async function start(t) {
  const {privateKey, publicKey} = generateKeyPairSync('ec', {namedCurve: 'P-256'})
  const folder = await mkdtemp(join(resolve(tmpdir()), 'lc-notice-test-'))
  let worker
  t.after(async () => {
    await worker?.stop()
    assert.equal(dirname(folder), resolve(tmpdir()))
    await rm(folder, {recursive: true, force: true, maxRetries: 3})
  })
  const key = publicKey.export({type: 'spki', format: 'der'}).toString('base64')
  const entry = join(folder, 'index.ts')
  const config = join(folder, 'wrangler.jsonc')
  await copyFile('src/index.ts', entry)
  await writeFile(join(folder, 'publisher.ts'), 'export const publisher = ' + JSON.stringify(key))
  await copyFile('wrangler.jsonc', config)
  worker = await unstable_dev(entry, {
    config, ip: '127.0.0.1', port: 0, inspectorPort: 0, local: true,
    persist: false, inspect: false, logLevel: 'error',
    experimental: {disableExperimentalWarning: true, disableDevRegistry: true, forceLocal: true, watch: false}
  })
  const endpoint = 'http://127.0.0.1:' + worker.port + '/v1/windows/stable'
  const socketUrl = endpoint.replace('http:', 'ws:')
  function signature(version) {
    return sign('sha256', Buffer.from('local-charts/windows/stable/v1/' + version),
      {key: privateKey, dsaEncoding: 'ieee-p1363'}).toString('base64')
  }
  return {endpoint, socketUrl, signature}
}

async function send(endpoint, version, signed) {
  const reply = await fetch(endpoint, {
    method:'POST', redirect:'error',
    headers:{'X-Release-Version': version,'X-Release-Signature':signed}
  })
  assert.equal(await reply.text(), '')
  return reply.status
}

async function connect(t, socketUrl) {
  const socket = new WebSocket(socketUrl)
  t.after(() => socket.close())
  const messages = []
  socket.addEventListener('message', event => messages.push(event.data))
  const first = once(socket, 'message', {signal: AbortSignal.timeout(8000)})
  await once(socket, 'open', {signal: AbortSignal.timeout(8000)})
  await first
  return {socket, messages}
}

test('read-only channel and verified monotonic notices', {timeout: 60000}, async t => {
  const {endpoint, socketUrl, signature} = await start(t)
  assert.equal((await fetch(endpoint)).status,426)
  assert.equal((await fetch(endpoint+'?v=1')).status,404)
  assert.equal((await fetch(endpoint+'/setup.exe')).status,404)
  assert.equal((await fetch(endpoint,{method:'POST',body:'x'})).status,404)
  assert.equal((await fetch(endpoint,{headers:{Origin:'https://example.invalid'}})).status,404)
  const old = signature('1.6.1')
  const current = signature('1.7.0')
  assert.equal(await send(endpoint, '1.7.0-rc.1',current),403)
  assert.equal(await send(endpoint, '1.7.0',old),403)
  assert.equal(await send(endpoint, '1.6.1',old),201)
  const a = await connect(t, socketUrl)
  const b = await connect(t, socketUrl)
  assert.deepEqual(a.messages,['1.6.1'])
  assert.deepEqual(b.messages,['1.6.1'])
  assert.equal(await send(endpoint, '1.6.1',old),204)
  const next = [a,b].map(c => once(c.socket,'message',{signal:AbortSignal.timeout(8000)}))
  assert.equal(await send(endpoint, '1.7.0',current),201)
  await Promise.all(next)
  assert.equal(await send(endpoint, '1.6.1',old),409)
  const c = await connect(t, socketUrl)
  assert.deepEqual(c.messages,['1.7.0'])
  const closed = once(c.socket,'close',{signal:AbortSignal.timeout(8000)})
  c.socket.send('no client publishing')
  const [event] = await closed
  assert.equal(event.code,1008)
  for (const client of [a,b]) assert.deepEqual(client.messages,['1.6.1','1.7.0'])
})
