export type History = { ids: string[]; index: number }

export const emptyHistory: History = { ids: [], index: -1 }

export function visit(history: History, id: string): History {
  if (history.ids[history.index] === id) return history
  const ids = [...history.ids.slice(0, history.index + 1), id]
  return { ids, index: ids.length - 1 }
}

export function move(history: History, delta: -1 | 1): History {
  const index = history.index + delta
  return history.ids[index] ? { ...history, index } : history
}

// A refresh can remove both earlier and later visits, or join two visits to
// the same chat. Keep the cursor on the same surviving entry where possible.
export function prune(history: History, sessions: { id: string }[]): History {
  const live = new Set(sessions.map((s) => s.id))
  const ids: string[] = []
  let index = -1
  history.ids.forEach((id, i) => {
    if (live.has(id) && ids.at(-1) !== id) ids.push(id)
    if (i === history.index) index = ids.length - 1
  })
  return { ids, index }
}
