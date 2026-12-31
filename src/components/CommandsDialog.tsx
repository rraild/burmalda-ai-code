import { useLayoutEffect, useRef } from 'react'
import { Command as CommandIcon, X } from 'lucide-react'
import { BUILTIN_COMMANDS } from '../lib/commands'
import type { Command } from '../lib/types'
import { useCommands } from '../stores/commandStore'
import { useSessions } from '../stores/sessionStore'

const EMPTY_COMMANDS: Command[] = []

// `/help` opens this native modal dialog. Focus stays inside while open and
// returns to the composer textarea after closing.
export function CommandsDialog() {
  const open = useCommands((s) => s.helpOpen)
  if (!open) return null
  return <CommandsDialogBody />
}

function CommandsDialogBody() {
  const dialog = useRef<HTMLDialogElement>(null)
  const restore = useRef<Element | null>(null)
  const close = () => useCommands.getState().setHelpOpen(false)
  const sessionId = useSessions((s) => s.id)
  const workspace = useSessions((s) => s.workspace?.name)
  const commands = useCommands((s) =>
    s.commandsFor === sessionId ? s.commands : EMPTY_COMMANDS,
  )

  useLayoutEffect(() => {
    const el = dialog.current
    restore.current = document.activeElement
    if (el && !el.open) el.showModal()
    if (sessionId) void useCommands.getState().load(sessionId)
    return () => {
      if (el?.open) el.close()
      const target = restore.current as HTMLElement | null
      if (target && typeof target.focus === 'function' && document.contains(target))
        target.focus()
    }
  }, [sessionId])

  return (
    <dialog
      ref={dialog}
      className="commands-dialog"
      aria-labelledby="commands-title"
      onCancel={(e) => {
        e.preventDefault()
        e.stopPropagation()
        close()
      }}
      onClick={(e) => {
        if (e.target === dialog.current) close()
      }}
    >
      <header className="commands-head">
        <CommandIcon aria-hidden />
        <h2 id="commands-title">Команды и упоминания</h2>
        <button
          type="button"
          className="icon commands-close"
          onClick={close}
          aria-label="Закрыть"
          title="Закрыть (Esc)"
        >
          <X aria-hidden />
        </button>
      </header>
      <div className="commands-scroll">
        <section aria-labelledby="commands-builtin">
          <h3 id="commands-builtin">Встроенные команды</h3>
          <ul className="commands-list">
            {BUILTIN_COMMANDS.map((command) => (
              <li key={command.name}>
                <code>
                  /{command.name}
                  {command.hint ? ' ' + command.hint : ''}
                </code>
                <span>{command.description}</span>
              </li>
            ))}
          </ul>
          <p className="commands-tip">
            Введите <code>/</code> в начале сообщения — появится подсказка. <kbd>Enter</kbd>{' '}
            выполняет команду, <kbd>Tab</kbd> подставляет её в поле ввода,{' '}
            <kbd>Esc</kbd> закрывает подсказки.
          </p>
        </section>
        <section aria-labelledby="commands-custom">
          <h3 id="commands-custom">Свои команды</h3>
          {commands.length > 0 ? (
            <ul className="commands-list">
              {commands.map((command) => (
                <li key={command.name}>
                  <code>
                    /{command.name}
                    {command.argumentHint ? ' ' + command.argumentHint : ''}
                  </code>
                  <span>
                    {command.description || 'Без описания'}{' '}
                    <small className="commands-scope">
                      {command.scope === 'project' ? 'проект' : 'глобально'}
                    </small>
                  </span>
                </li>
              ))}
            </ul>
          ) : (
            <p className="commands-empty">
              Пользовательских команд пока нет. Создайте файл{' '}
              <code>.burmalda/commands/имя.md</code>
              {workspace ? ` в папке «${workspace}»` : ' в папке проекта'} или{' '}
              <code>~/.burmalda/commands/имя.md</code> глобально. В шаблоне доступны{' '}
              <code>$ARGUMENTS</code> и <code>$1</code>…<code>$9</code>.
            </p>
          )}
        </section>
        <section aria-labelledby="commands-mentions">
          <h3 id="commands-mentions">Упоминания файлов</h3>
          <ul className="commands-list">
            <li>
              <code>@путь/к/файлу</code>
              <span>
                Добавить файл проекта в контекст сообщения: его содержимое попадёт в запрос к
                модели.
              </span>
            </li>
            <li>
              <code>@"путь с пробелом.txt"</code>
              <span>Файл с пробелами в пути укажите в кавычках.</span>
            </li>
          </ul>
          <p className="commands-tip">
            Наберите <code>@</code> — появятся файлы папки проекта. Учитываются до 8 файлов, до
            128 КБ каждый; большие файлы обрезаются. Файлы вне проекта и бинарные файлы
            пропускаются.
          </p>
        </section>
      </div>
      <footer className="commands-actions">
        <span className="commands-keys">
          <kbd>↑</kbd>
          <kbd>↓</kbd> выбрать <kbd>Enter</kbd> выполнить <kbd>Tab</kbd> вставить{' '}
          <kbd>Esc</kbd> закрыть
        </span>
        <button type="button" className="primary" onClick={close}>
          Понятно
        </button>
      </footer>
    </dialog>
  )
}
