import test from 'node:test'
import assert from 'node:assert/strict'
import { optionIndex, scrollSpeed } from '../src/lib/optionHit.ts'

const list = { top: 10, bottom: 110, left: 20, right: 120 }
const rows = [{ ...list, bottom: 37 }, { ...list, top: 37 }]

test('shared edges select exactly one row, including when heights differ', () => {
  assert.equal(optionIndex(rows, 20, 10), 0)
  assert.equal(optionIndex(rows, 30, 36.9), 0)
  assert.equal(optionIndex(rows, 30, 37), 1)
  assert.equal(optionIndex(rows, 119, 109), 1)
})

test('empty lists, gaps, hidden rows and outside points do not select', () => {
  assert.equal(optionIndex([], 20, 10), -1)
  for (const [x, y] of [[19, 22], [120, 22], [21, 9], [21, 110]]) {
    assert.equal(optionIndex(rows, x, y), -1)
  }
  assert.equal(optionIndex([{ ...list, bottom: 10 }, rows[1]], 30, 25), -1)
})

test('edge scrolling is symmetrical and stops outside the list and in the middle', () => {
  assert.ok(scrollSpeed(list, 60, 11) < 0)
  assert.equal(scrollSpeed(list, 60, 11), -scrollSpeed(list, 60, 109))
  assert.equal(scrollSpeed(list, 60, 65), 0)
  assert.equal(scrollSpeed(list, 121, 11), 0)
})
