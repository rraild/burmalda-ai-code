import { getVersion } from '@tauri-apps/api/app'
import { relaunch } from '@tauri-apps/plugin-process'
import { check, type Update } from '@tauri-apps/plugin-updater'
import { create } from 'zustand'
import { macOS } from '../lib/platform'
import { notify } from './chatStore'

type Phase = 'idle' | 'checking' | 'available' | 'downloading' | 'installing' | 'error'
interface Updates {
  phase: Phase
  version?: string
  update?: Update
  bytes: number
  total?: number
  error?: string
  checkNow: (silent?: boolean) => Promise<void>
  dismiss: () => void
  install: () => Promise<void>
}

export const useUpdates = create<Updates>((set, get) => ({
  phase: 'idle',
  bytes: 0,
  async checkNow(silent = false) {
    if (get().phase !== 'idle') return
    set({ phase: 'checking' })
    try {
      const version = await getVersion()
      set({ version })
      // The release feed currently contains only Windows NSIS packages.
      if (macOS) return set({ phase: 'idle' })
      const update = await check({ timeout: 15000 })
      if (update) return set({ phase: 'available', update })
      if (!silent) notify(`Установлена последняя версия: ${version}`)
    } catch {
      if (!silent)
        notify(
          'Не удалось проверить обновления. Проверьте подключение к GitHub и повторите попытку.',
        )
    }
    set({ phase: 'idle' })
  },
  dismiss() {
    const { phase, update } = get()
    if (phase !== 'available' && phase !== 'error') return
    set({ phase: 'idle', update: undefined, error: undefined })
    void update?.close().catch(() => {})
  },
  async install() {
    const { update, phase } = get()
    if (!update || phase !== 'available') return
    set({ phase: 'downloading', bytes: 0, total: undefined })
    try {
      let bytes = 0
      await update.downloadAndInstall(
        (event) => {
          if (event.event === 'Started') set({ total: event.data.contentLength })
          if (event.event === 'Progress') {
            bytes += event.data.chunkLength
            set({ bytes })
          }
          if (event.event === 'Finished') set({ phase: 'installing' })
        },
        { timeout: 300000 },
      )
      // On Windows NSIS normally restarts the app itself and this promise never returns.
      await relaunch()
    } catch (e) {
      const error = /signature|minisign|signed version|pubkey/i.test(String(e))
        ? 'Подпись обновления не прошла проверку. Установка отменена.'
        : get().phase === 'installing'
          ? 'Не удалось завершить установку. Перезапустите приложение и проверьте версию.'
          : 'Не удалось загрузить обновление. Проверьте подключение к GitHub.'
      set({ phase: 'error', error })
    }
  },
}))
