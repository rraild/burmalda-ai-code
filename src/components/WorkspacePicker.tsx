import { FolderOpen, ChevronDown, FolderPlus, Check, FolderMinus } from 'lucide-react'
import { useSessions } from '../stores/sessionStore'
import { useChat } from '../stores/chatStore'
import { Popover } from './Popover'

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
    <Popover
      menu
      className="picker"
      label={'Папка проекта: ' + name}
      title={workspace?.path ?? name}
      disabled={busy}
      trigger={
        <>
          <FolderOpen />
          <span className="truncate">{name}</span>
          <ChevronDown />
        </>
      }
    >
      {(close) => (
        <>
          {workspaces.map((w) => (
            <button
              role="menuitemradio"
              aria-checked={w.id === workspace?.id}
              key={w.id}
              title={w.path}
              onClick={() => {
                close()
                if (w.id !== workspace?.id) void project(w)
              }}
            >
              <FolderOpen />
              <span className="truncate">{w.name}</span>
              {w.id === workspace?.id && <Check className="ml-auto" />}
            </button>
          ))}
          {workspace && (
            <button
              role="menuitem"
              onClick={() => {
                close()
                void project()
              }}
            >
              <FolderMinus />
              Без папки
            </button>
          )}
          <button
            role="menuitem"
            onClick={() => {
              close()
              void pick()
            }}
          >
            <FolderPlus />
            Открыть папку…<kbd>Ctrl O</kbd>
          </button>
        </>
      )}
    </Popover>
  )
}
