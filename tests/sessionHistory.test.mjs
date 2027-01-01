import test from 'node:test'
import assert from 'node:assert/strict'
import { emptyHistory, visit, move, prune } from '../src/lib/sessionHistory.ts'

const path = (...ids) => ids.reduce(visit, emptyHistory)
const live = (...ids) => ids.map((id) => ({ id }))

test('back and forward stop at the ends', () => {
  const end = path('a', 'b')
  const start = move(end, -1)
  assert.equal(start.index, 0)
  assert.equal(move(start, -1), start)
  assert.deepEqual(move(start, 1), end)
  assert.equal(move(end, 1), end)
  assert.equal(move(emptyHistory, -1), emptyHistory)
})

test('repeating a visit keeps forward history, opening another chat drops it', () => {
  const back = move(path('a', 'b', 'c'), -1)
  assert.equal(visit(back, 'b'), back)
  assert.deepEqual(visit(back, 'd'), path('a', 'b', 'd'))
  assert.deepEqual(path('a', 'a', 'b', 'a').ids, ['a', 'b', 'a'])
})

test('missing chats on either side are skipped without shifting the current chat', () => {
  const history = move(move(path('a', 'b', 'c', 'd', 'e'), -1), -1)
  const kept = prune(history, live('a', 'c', 'e'))
  assert.deepEqual(kept, { ids: ['a', 'c', 'e'], index: 1 })
  assert.deepEqual(prune(path('a', 'b', 'a'), live('a')), path('a'))
  assert.deepEqual(prune(kept, []), emptyHistory)
})

test('deleting the active chat permits a new fallback without a stale visit', () => {
  const kept = prune(path('a', 'b'), live('a'))
  assert.deepEqual(visit(kept, 'a'), path('a'))
})
