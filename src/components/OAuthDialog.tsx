import { useEffect, useRef } from 'react'
import { CircleCheck, CircleAlert, Copy, LoaderCircle, ExternalLink, RotateCcw } from 'lucide-react'
import { useAccounts } from '../stores/accountStore'

export function OAuthDialog() {
  const { auth, close, login, reopen, copyLink } = useAccounts()
  const ref = useRef<HTMLDialogElement>(null)
  const phase = auth?.phase
  useEffect(() => {
    const el = ref.current
    if (!el) return
    el.showModal()
    return () => el.close()
  }, [!!auth])
  useEffect(() => {
    if (phase !== 'success') return
    const timer = window.setTimeout(close, 1500)
    return () => clearTimeout(timer)
  }, [phase, close])
  if (!auth) return null
  const stopping = phase === 'cancelling'
  return (
    <dialog
      ref={ref}
      className="auth-dialog"
      aria-labelledby="auth-title"
      onCancel={(e) => {
        e.preventDefault()
        close()
      }}
    >
      <div role="status">
        {phase === 'success' ? (
          <CircleCheck className="ok" />
        ) : phase === 'error' ? (
          <CircleAlert className="failed" />
        ) : (
          <LoaderCircle className="animate-spin warm" />
        )}
        <h2 id="auth-title">
          {phase === 'success'
            ? 'Вход выполнен'
            : phase === 'error'
              ? 'Не удалось войти'
              : stopping
                ? 'Отменяем вход…'
                : 'Ожидаем входа в ChatGPT'}
        </h2>
        <p>
          {auth.text ??
            (stopping
              ? 'Закрываем локальный порт.'
              : 'Завершите вход в браузере и вернитесь в приложение.')}
        </p>
      </div>
      <footer className={phase === 'waiting' ? 'login-actions' : undefined}>
        {phase === 'waiting' && (
          <button onClick={copyLink}>
            <Copy />
            Скопировать ссылку
          </button>
        )}
        {phase !== 'success' && (
          <button disabled={stopping} onClick={close}>
            Отмена
          </button>
        )}
        {phase === 'success' && (
          <button className="primary" onClick={close}>
            Готово
          </button>
        )}
        {phase === 'error' && (
          <button className="primary" onClick={() => login(auth.id)}>
            <RotateCcw />
            Повторить
          </button>
        )}
        {phase === 'waiting' && (
          <button className="primary" onClick={reopen}>
            <ExternalLink />
            Открыть браузер снова
          </button>
        )}
      </footer>
    </dialog>
  )
}
