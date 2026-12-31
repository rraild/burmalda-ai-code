import { create } from 'zustand'
import type { Settings } from '../lib/types'
import { call } from '../lib/ipc'
import { notify } from './chatStore'

type Tab = 'accounts' | 'general' | 'voice'
type Prefs = {
  value: Settings
  models: string[]
  tab?: Tab
  open: (tab?: Tab) => void
  init: () => Promise<void>
  save: (p: Partial<Settings>) => Promise<void>
}
const model = 'gpt-6.3-astra'
export const useSettings = create<Prefs>((set, get) => ({
  value: {
    model,
    theme: 'dark',
    confirmBash: true,
    voiceLanguage: 'ru',
    voiceAuto: false,
    voiceSend: false,
    voiceParagraphs: true,
  },
  models: [model],
  open: (tab) => set({ tab }),
  async init() {
    const [value, models] = await Promise.all([
      call<Settings>('settings_get'),
      call<string[]>('models'),
    ])
    set({ value, models })
  },
  async save(p) {
    const settings = { ...get().value, ...p }
    try {
      await call('settings_set', { settings })
      set({ value: settings })
    } catch (e) {
      notify(e)
    }
  },
}))
