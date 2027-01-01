import { create } from 'zustand'
import type { Model, Settings } from '../lib/types'
import { call } from '../lib/ipc'
import { notify } from './chatStore'

type Tab = 'accounts' | 'general' | 'voice' | 'mcp'
type Prefs = {
  value: Settings
  models: Model[]
  catalog: () => Promise<void>
  tab?: Tab
  open: (tab?: Tab) => void
  init: () => Promise<void>
  save: (p: Partial<Settings>) => Promise<void>
}
const model = 'gpt-6.3-astra'
let pending = Promise.resolve()
export const useSettings = create<Prefs>((set, get) => ({
  value: {
    model,
    effort: 'medium',
    theme: 'dark',
    access: 'ask',
    voiceLanguage: 'ru',
    voiceAuto: false,
    voiceSend: false,
    voiceParagraphs: true,
    showBrowser: false,
  },
  models: [
    {
      id: model,
      name: 'GPT-6.3 Astra',
      levels: ['low', 'medium', 'high', 'xhigh', 'max', 'ultra', 'persistent'],
    },
  ],
  async catalog() {
    try {
      set({ models: await call<Model[]>('models', { remote: true }) })
    } catch {
      /* Keep the built-in list offline. */
    }
  },
  open: (tab) => set({ tab }),
  async init() {
    const [value, models] = await Promise.all([
      call<Settings>('settings_get'),
      call<Model[]>('models', { remote: false }),
    ])
    set({ value, models })
  },
  async save(p) {
    const settings = { ...get().value, ...p }
    set({ value: settings })
    pending = pending.then(() => call<void>('settings_set', { settings })).catch(notify)
    await pending
  },
}))
