import { FolderOpen, ChevronDown, FolderPlus, Check, FolderMinus } from 'lucide-react'
import { useState } from 'react'
import { useSessions } from '../stores/sessionStore'
export function WorkspacePicker() {
  const { workspace, workspaces, pick, project } = useSessions()
  const [open, toggle] = useState(false)
  return (
    <div
      className="relative"
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget)) toggle(false)
      }}
      onKeyDown={(e) => {
        if (open && e.key === 'Escape') {
          e.stopPropagation()
          toggle(false)
        }
      }}
    >
      <button
        className="picker"
        onClick={() => (workspaces.length ? toggle(!open) : pick())}
        title={workspace?.path}
      >
        <FolderOpen />
        <span className="truncate">{workspace?.name ?? 'Выбрать папку'}</span>
        <ChevronDown className="ml-auto" />
      </button>
      {open && (
        <div className="popup">
          {workspace && (
            <button
              onClick={() => {
                toggle(false)
                void project()
              }}
            >
              <FolderMinus />
              Без папки
            </button>
          )}
          {workspaces.map((w) => (
            <button
              key={w.id}
              title={w.path}
              onClick={() => {
                toggle(false)
                void project(w)
              }}
            >
              <FolderOpen />
              <span className="truncate">{w.name}</span>
              {w.id === workspace?.id && <Check className="ml-auto" />}
            </button>
          ))}
          <button
            onClick={() => {
              toggle(false)
              void pick()
            }}
          >
            <FolderPlus />
            Открыть папку…
          </button>
        </div>
      )}
    </div>
  )
}
