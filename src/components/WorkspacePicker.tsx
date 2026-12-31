import { FolderOpen, ChevronDown, FolderPlus, Check, FolderMinus } from 'lucide-react'
import { useSessions } from '../stores/sessionStore'
import { useChat } from '../stores/chatStore'
import {
  GlassDropdownMenu,
  GlassDropdownMenuContent,
  GlassDropdownMenuItem,
  GlassDropdownMenuSeparator,
  GlassDropdownMenuTrigger,
} from './liquid-glass/glass-dropdown-menu'

export function WorkspacePicker() {
  const { id, workspace, workspaces, pick, project } = useSessions()
  const busy = useChat((s) => !!s.chats[id]?.run || !!s.chats[id]?.pending)
  const name = workspace?.name ?? 'Выбрать папку'
  if (!workspaces.length)
    return (
      <button className="picker" disabled={busy} onClick={pick} title="Выбрать папку (Ctrl+O)">
        <FolderOpen />
        {name}
        <kbd>Ctrl O</kbd>
      </button>
    )
  return (
    <GlassDropdownMenu>
      <GlassDropdownMenuTrigger
        className="workspace-trigger"
        aria-label={'Папка проекта: ' + name}
        title={workspace?.path ?? name}
        disabled={busy}
      >
        <FolderOpen />
        <span className="workspace-label">{name}</span>
        <ChevronDown />
      </GlassDropdownMenuTrigger>
      <GlassDropdownMenuContent align="start" className="workspace-menu">
        {workspaces.map((w) => (
          <GlassDropdownMenuItem
            key={w.id}
            title={w.path}
            onSelect={() => {
              if (w.id !== workspace?.id) void project(w)
            }}
          >
            <FolderOpen />
            <span className="truncate">{w.name}</span>
            {w.id === workspace?.id && <Check className="ml-auto" />}
          </GlassDropdownMenuItem>
        ))}
        {workspace && (
          <>
            <GlassDropdownMenuSeparator />
            <GlassDropdownMenuItem onSelect={() => void project()}>
              <FolderMinus />
              Без папки
            </GlassDropdownMenuItem>
          </>
        )}
        <GlassDropdownMenuSeparator />
        <GlassDropdownMenuItem onSelect={() => void pick()}>
          <FolderPlus />
          Открыть папку…
          <kbd className="ml-auto">Ctrl O</kbd>
        </GlassDropdownMenuItem>
      </GlassDropdownMenuContent>
    </GlassDropdownMenu>
  )
}
