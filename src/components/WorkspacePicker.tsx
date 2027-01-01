import { FolderOpen, ChevronDown, FolderPlus, Check, House } from 'lucide-react'
import { modifier } from '../lib/platform'
import { useSessions } from '../stores/sessionStore'
import { useChat } from '../stores/chatStore'
import { DEFAULT_WORKSPACE_LABEL, type Workspace } from '../lib/types'
import {
  GlassDropdownMenu,
  GlassDropdownMenuContent,
  GlassDropdownMenuItem,
  GlassDropdownMenuSeparator,
  GlassDropdownMenuTrigger,
} from './liquid-glass/glass-dropdown-menu'

const label = (w: Workspace) => (w.isDefault ? DEFAULT_WORKSPACE_LABEL : w.name)

export function WorkspacePicker() {
  const { id, workspace, workspaces, pick, project } = useSessions()
  const busy = useChat((s) => !!s.chats[id]?.run || !!s.chats[id]?.pending)
  const name = workspace ? label(workspace) : 'Выбрать папку'
  if (!workspaces.length)
    return (
      <button className="picker" disabled={busy} onClick={pick} title={`Выбрать папку (${modifier}+O)`}>
        <FolderOpen />
        {name}
        <kbd>{modifier} O</kbd>
      </button>
    )
  const FolderIcon = workspace?.isDefault ? House : FolderOpen
  return (
    <GlassDropdownMenu tempo="quick">
      <GlassDropdownMenuTrigger
        className={'workspace-trigger' + (workspace?.isDefault ? ' is-default' : '')}
        aria-label={'Папка: ' + name}
        title={workspace?.isDefault ? `Папка по умолчанию: ${workspace.path}` : workspace?.path}
        disabled={busy}
      >
        <FolderIcon />
        <span className="workspace-label">{name}</span>
        <ChevronDown />
      </GlassDropdownMenuTrigger>
      <GlassDropdownMenuContent align="start" className="workspace-menu">
        {workspaces.map((w) => {
          const Icon = w.isDefault ? House : FolderOpen
          const text = label(w)
          return (
            <GlassDropdownMenuItem
              key={w.id}
              title={w.isDefault ? `Папка по умолчанию: ${w.path}` : w.path}
              aria-label={text}
              onSelect={() => {
                if (w.id !== workspace?.id) void project(w)
              }}
            >
              <Icon />
              <span className="truncate workspace-option">{text}</span>
              {w.id === workspace?.id && <Check className="ml-auto" />}
            </GlassDropdownMenuItem>
          )
        })}
        <GlassDropdownMenuSeparator />
        <GlassDropdownMenuItem onSelect={() => void pick()}>
          <FolderPlus />
          Открыть папку…
          <kbd className="ml-auto">{modifier} O</kbd>
        </GlassDropdownMenuItem>
      </GlassDropdownMenuContent>
    </GlassDropdownMenu>
  )
}
