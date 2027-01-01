import { create } from 'zustand'
import { call } from '../lib/ipc'
import type { GitDiff, GitStatus } from '../lib/types'
import { notify } from './chatStore'

const success = {
  git_stage: 'Изменения добавлены в индекс',
  git_unstage: 'Изменения убраны из индекса',
  git_branch_create: 'Ветка создана',
  git_branch_switch: 'Ветка переключена',
  git_commit: 'Коммит создан',
  git_push: 'Ветка отправлена',
}

type Action = keyof typeof success
type Selection = { path: string; staged: boolean }
interface GitState {
  sessionId: string
  open: boolean
  status?: GitStatus
  loading: boolean
  operation?: Action
  generating: boolean
  selected?: Selection
  diff?: GitDiff
  diffLoading: boolean
  diffError: string
  error: string
  feedback: string
  draft: string
  bind: (sessionId: string) => void
  show: (open: boolean) => void
  refresh: (background?: boolean) => Promise<void>
  schedule: (sessionId: string) => void
  select: (selection: Selection) => Promise<void>
  edit: (draft: string) => void
  suggest: () => Promise<void>
  perform: (action: Action, args?: Record<string, unknown>) => Promise<boolean>
}

const failure = (reason: unknown) => reason instanceof Error ? reason.message : String(reason)
const busy = (s: GitState) => !!(s.operation || s.generating || s.loading)

function choose(status: GitStatus, selected?: Selection): Selection | undefined {
  const match = status.files.find((file) => file.path === selected?.path)
  if (match && selected) {
    if (selected.staged ? match.index : match.worktree) return selected
    return { path: match.path, staged: !!match.index }
  }
  const first = status.files.find((file) => file.index) ?? status.files[0]
  return first && { path: first.path, staged: !!first.index }
}

export const useGit = create<GitState>((set, get) => {
  let epoch = 0
  let diffRequest = 0
  let timer: ReturnType<typeof setTimeout> | undefined
  let queued = false
  let hideFeedback: ReturnType<typeof setTimeout> | undefined

  function drain() {
    if (!queued || busy(get()) || get().diffLoading) return
    queued = false
    if (get().open) void get().refresh(true)
  }

  function publish(status: GitStatus) {
    const selected = choose(status, get().selected)
    ++diffRequest
    set({ status, selected, diff: undefined, diffError: '', diffLoading: false })
    if (selected && get().open) void get().select(selected)
  }

  return {
    sessionId: '', open: false, loading: false, generating: false, diffLoading: false,
    draft: '', error: '', diffError: '', feedback: '',
    bind(sessionId) {
      clearTimeout(hideFeedback)
      ++epoch
      ++diffRequest
      clearTimeout(timer)
      queued = false
      set({
        sessionId, status: undefined, loading: false, selected: undefined, diff: undefined,
        operation: undefined, diffLoading: false, generating: false, feedback: '', draft: '', error: '', diffError: '',
      })
      if (sessionId) void get().refresh()
    },
    show(open) {
      set({ open })
      if (open) void get().refresh()
      else {
        clearTimeout(timer)
        queued = false
        ++diffRequest
        set({ diff: undefined, diffLoading: false })
      }
    },
    schedule(sessionId) {
      if (!get().open || sessionId !== get().sessionId) return
      clearTimeout(timer)
      timer = setTimeout(() => void get().refresh(true), 350)
    },
    async refresh(background = false) {
      if (!get().sessionId || (background && !get().open)) return
      if (busy(get()) || (background && get().diffLoading)) {
        queued = true
        return
      }
      const request = epoch
      set({ loading: true, ...(background ? {} : { error: '' }) })
      try {
        const status = await call<GitStatus>('git_status', { sessionId: get().sessionId })
        if (request === epoch) publish(status)
      } catch (e) {
        if (request === epoch) set({ error: failure(e) })
      } finally {
        if (request === epoch) {
          set({ loading: false })
          drain()
        }
      }
    },
    async select(selected) {
      const current = ++diffRequest
      set({ selected, diff: undefined, diffLoading: true, diffError: '' })
      try {
        const diff = await call<GitDiff>('git_diff', { sessionId: get().sessionId, ...selected })
        if (current === diffRequest) set({ diff, diffLoading: false })
      } catch (e) {
        if (current === diffRequest) set({ diffError: failure(e), diffLoading: false })
      } finally {
        if (current === diffRequest) drain()
      }
    },
    edit: (draft) => set({ draft }),
    async suggest() {
      if (busy(get())) return
      const request = epoch
      set({ generating: true, error: '' })
      try {
        const draft = await call<string>('git_suggest_message', { sessionId: get().sessionId })
        if (request === epoch) set({ draft })
      } catch (e) {
        if (request === epoch) set({ error: failure(e) })
      } finally {
        if (request === epoch) {
          set({ generating: false })
          drain()
        }
      }
    },
    async perform(action, args = {}) {
      if (busy(get())) return false
      const request = epoch
      set({ operation: action, error: '', feedback: '' })
      try {
        const status = await call<GitStatus>(action, { ...args, sessionId: get().sessionId })
        if (request !== epoch) return false
        if (action === 'git_commit') set({ draft: '' })
        publish(status)
        clearTimeout(hideFeedback)
        set({ feedback: success[action] })
        hideFeedback = setTimeout(() => set({ feedback: '' }), 2500)
        if (!get().open) notify(success[action])
        return true
      } catch (e) {
        if (request === epoch) set({ error: failure(e) })
        return false
      } finally {
        if (request === epoch) {
          set({ operation: undefined })
          drain()
        }
      }
    },
  }
})
