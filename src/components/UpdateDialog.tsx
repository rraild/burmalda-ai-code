import { useEffect, useRef } from 'react'
import { CircleAlert, Download, LoaderCircle, RefreshCw } from 'lucide-react'
import { macOS } from '../lib/platform'
import { useUpdates } from '../stores/updateStore'
import { useAccounts } from '../stores/accountStore'
import { useVoice } from '../stores/voiceStore'
import { useChat } from '../stores/chatStore'

export function UpdateSettings() {
  const { version, phase, checkNow } = useUpdates()
  return (
    <div className="setting update-settings">
      <span>Burmalda AI Code {version}</span>
      {macOS ? (
        <span>Обновление вручную через DMG</span>
      ) : (
        <button disabled={phase !== 'idle'} onClick={() => checkNow()}>
          <RefreshCw className={phase === 'checking' ? 'animate-spin' : ''} />
          {phase === 'checking' ? 'Проверяем…' : 'Проверить обновления'}
        </button>
      )}
    </div>
  )
}

export function UpdateDialog() {
  const { update, phase, bytes, total, error, dismiss, install, checkNow } = useUpdates()
  const active = useChat((s) => Object.values(s.chats).some((c) => c.pending || c.run))
  const draft = useChat((s) => Object.values(s.chats).some((c) => c.draft))
  const login = useAccounts((s) => !!s.auth)
  const voice = useVoice((s) => s.state !== 'idle')
  const visible = !!update && !login && !voice && !active
  const ref = useRef<HTMLDialogElement>(null)
  useEffect(() => {
    if (!visible) return
    const modal = ref.current!
    modal.showModal()
    return () => modal.close()
  }, [visible])
  if (!visible) return null
  const busy = phase === 'downloading' || phase === 'installing'
  const percent = total ? Math.min(100, Math.floor((bytes / total) * 100)) : undefined
  return (
    <dialog
      ref={ref}
      className="auth-dialog update-dialog"
      aria-labelledby="update-title"
      onCancel={(e) => {
        e.preventDefault()
        dismiss()
      }}
    >
      <div role="status">
        {error ? (
          <CircleAlert className="failed" />
        ) : busy ? (
          <LoaderCircle className="animate-spin warm" />
        ) : (
          <Download className="warm" />
        )}
        <h2 id="update-title">
          {error
            ? 'Ошибка обновления'
            : busy
              ? phase === 'installing'
                ? 'Устанавливаем обновление…'
                : 'Загружаем обновление…'
              : `Доступна версия ${update.version}`}
        </h2>
        {error ? (
          <p>{error}</p>
        ) : busy ? (
          <>
            <progress
              max="100"
              value={phase === 'installing' ? 100 : percent}
              aria-label="Загрузка обновления"
            />
            <p>
              {phase === 'installing'
                ? 'Приложение перезапустится.'
                : `${(bytes / 1048576).toFixed(1)} МБ${percent === undefined ? '' : ` · ${percent}%`}`}
            </p>
          </>
        ) : (
          <>
            <p>
              Установлена версия {update.currentVersion}. После обновления приложение
              перезапустится.
            </p>
            {draft && (
              <p>
                <strong className="warm">Несохранённые черновики будут потеряны.</strong>
              </p>
            )}
            {update.body && <div className="release-notes">{update.body}</div>}
          </>
        )}
      </div>
      {!busy && (
        <footer>
          <button onClick={dismiss}>Позже</button>
          {error ? (
            <button
              className="primary"
              onClick={() => {
                dismiss()
                void checkNow()
              }}
            >
              Повторить
            </button>
          ) : (
            <button className="primary" onClick={install}>
              Обновить
            </button>
          )}
        </footer>
      )}
    </dialog>
  )
}
