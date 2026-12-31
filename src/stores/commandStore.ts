import { create } from 'zustand'
import { call } from '../lib/ipc'
import type { Command } from '../lib/types'

interface Commands {
  commands: Command[]
  files: string[]
  commandsFor: string
  filesFor: string
  helpOpen: boolean
  setHelpOpen: (open: boolean) => void
  load: (sessionId: string) => Promise<void>
}

let commandsSeq = 0
let filesSeq = 0

// Custom slash commands and workspace files are loaded per session/workspace.
// In-flight requests are tagged with a sequence number so a slow reply from a
// previous chat cannot overwrite the current one.
export const useCommands = create<Commands>((set) => ({
  commands: [],
  files: [],
  commandsFor: '',
  filesFor: '',
  helpOpen: false,
  setHelpOpen: (open) => set({ helpOpen: open }),
  async load(sessionId) {
    if (!sessionId) return
    const commandsToken = ++commandsSeq
    const filesToken = ++filesSeq
    const [commands, files] = await Promise.allSettled([
      call<Command[]>('commands_list', { sessionId }),
      call<string[]>('workspace_files', { sessionId }),
    ])
    if (commandsToken === commandsSeq && commands.status === 'fulfilled')
      set({ commands: commands.value ?? [], commandsFor: sessionId })
    if (filesToken === filesSeq && files.status === 'fulfilled')
      set({ files: files.value ?? [], filesFor: sessionId })
  },
}))
