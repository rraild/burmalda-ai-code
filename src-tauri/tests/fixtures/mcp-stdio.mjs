import { createInterface } from 'node:readline'
import { appendFileSync, writeFileSync } from 'node:fs'

const { HEARTBEAT, EVENTS, SECRET, CHANGE, MODE } = process.env
const record = value => appendFileSync(EVENTS, value + '\n')
const send = payload => console.log(JSON.stringify({ jsonrpc: '2.0', ...payload }))
if (HEARTBEAT) setInterval(() => writeFileSync(HEARTBEAT, String(process.pid) + ':' + Date.now()), 50)
let ready = false
let changed = false
let pending
console.error('fixture diagnostic', SECRET)
createInterface({ input: process.stdin }).on('line', line => {
  const { id, method, params, result, error } = JSON.parse(line)
  const reply = result => send({ id, result })
  const text = text => reply({ content: [{ type: 'text', text }] })
  if (method === 'initialize') {
    if (MODE === 'bad') return console.log('not json')
    if (MODE === 'hang') return
    if (params.protocolVersion !== '2025-06-18' || params.clientInfo.name !== 'burmalda-ai-code') process.exit(4)
    reply({ protocolVersion: '2025-03-26', capabilities: { tools: { listChanged: true } } })
  } else if (method === 'notifications/initialized') {
    ready = true
    send({ id: 'check', method: 'ping' })
    send({ id: 'other', method: 'sampling/createMessage' })
  } else if (id === 'check' && JSON.stringify(result) === '{}') record('pong')
  else if (id === 'other' && error?.code === -32601) record('unsupported')
  else if (method === 'tools/list') {
    if (!ready) process.exit(5)
    const tools = (params.cursor === 'next'
      ? ['image', 'structured', 'slow', 'exit', 'rpc', ...(changed ? ['added'] : [])]
      : ['echo', 'fail']).map(name => ({ name, description: 'test on 3000', inputSchema: { type: 'object' } }))
    reply(params.cursor ? { tools } : { tools, nextCursor: 'next' })
    if (CHANGE && params.cursor && !changed) {
      changed = true
      send({ method: 'notifications/tools/list_changed' })
    }
  } else if (method === 'notifications/cancelled') {
    if (pending === params.requestId) {
      record('cancelled')
      send({ id: pending, result: { content: [] } })
    }
  } else if (method === 'tools/call') {
    switch (params.name) {
      case 'echo': return text(JSON.stringify({ args: params.arguments, env: SECRET }))
      case 'fail': return reply({ isError: true, content: [{ type: 'text', text: 'failure ' + SECRET }] })
      case 'rpc': return send({ id, error: { code: -32001, message: 'problem ' + SECRET } })
      case 'slow': pending = id; return record('slow')
      case 'exit': return process.exit(17)
      case 'image': return reply({ content: [{ type: 'image', data: 'YWJj', mimeType: 'image/png' }] })
      case 'structured': return reply({ structuredContent: { count: 42 } })
    }
  }
})
