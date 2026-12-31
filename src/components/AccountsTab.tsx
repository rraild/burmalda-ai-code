import { ArrowDown, ArrowUp, LogIn, Plus, RefreshCw, Trash2, UserRound } from 'lucide-react'
import { useEffect, useState } from 'react'
import { useAccounts } from '../stores/accountStore'
import { useSettings } from '../stores/settingsStore'
import { notify } from '../stores/chatStore'
import { call } from '../lib/ipc'
import type { Account } from '../lib/types'
import { LimitRing, LimitsRows } from './LimitRing'

function useTime() {
  const [time, tick] = useState(Date.now())
  useEffect(() => {
    const timer = setInterval(() => tick(Date.now()), 1000)
    return () => clearInterval(timer)
  }, [])
  return Math.floor(time / 1000)
}
function status(a: Account, time: number) {
  if (!a.enabled) return 'Отключён'
  if (a.status === 'ok') return 'Доступен'
  if (a.status === 'needs_relogin') return 'Требуется вход'
  const diff = Math.ceil((a.limitedUntil ?? time) - time)
  if (diff <= 0) return 'Обновление лимита…'
  const left = [Math.floor(diff / 3600), Math.floor(diff / 60) % 60, diff % 60]
    .map((n) => String(n).padStart(2, '0'))
    .join(':')
  return `Сброс лимита через ${left}`
}
function hasLimits(a: Account) {
  return !!a.limits && (!!a.limits.session || !!a.limits.weekly)
}
export function AccountPill() {
  const { accounts, login } = useAccounts(),
    open = useSettings((s) => s.open),
    time = useTime()
  const active = accounts.find((a) => a.enabled && a.status === 'ok'),
    limited = accounts.filter((a) => a.enabled && a.status === 'limited')
  return (
    <button
      className="pill"
      title={accounts.map((a) => a.email + ' · ' + status(a, time)).join('\n')}
      onClick={() => (accounts.length ? open('accounts') : login())}
    >
      {accounts.length ? <span className={'dot ' + (active ? 'online' : '')} /> : <UserRound />}
      <span className="truncate">{active?.email ?? (accounts.length ? 'Аккаунты' : 'Войти')}</span>
      {limited.length > 0 && <span className="warm">+{limited.length} в лимите</span>}
    </button>
  )
}
export function AccountsTab() {
  const { accounts, busy, login, limitsBusy, limitsError, refreshLimits } = useAccounts(),
    time = useTime()
  const [remove, setRemove] = useState('')
  const canRefresh = accounts.some((a) => a.enabled && a.status === 'ok')
  return (
    <>
      <h2>Аккаунты ChatGPT</h2>
      <p>
        Первый доступный аккаунт используется по умолчанию. При достижении лимита следующий запрос
        перейдёт на другой аккаунт.
      </p>
      {accounts.length > 0 && (
        <div className="acct-toolbar">
          <span>Лимиты аккаунтов</span>
          <button
            className="acct-refresh"
            disabled={limitsBusy || !canRefresh}
            aria-busy={limitsBusy || undefined}
            onClick={() => void refreshLimits().catch(() => {})}
          >
            <RefreshCw className={limitsBusy ? 'animate-spin' : undefined} aria-hidden />
            {limitsBusy ? 'Обновляю…' : 'Обновить лимиты'}
          </button>
        </div>
      )}
      {limitsError && (
        <p className="limits-error" role="alert">
          {limitsError}
        </p>
      )}
      {accounts.map((a, i) => (
        <div key={a.id} className="acct" title={a.lastError ?? ''}>
          <div className="min-w-0 mr-auto">
            <div className="truncate" title={a.email}>
              {a.email}
            </div>
            <small>
              {a.plan} · <span className={a.enabled ? a.status : ''}>{status(a, time)}</span>
            </small>
          </div>
          {remove === a.id ? (
            <>
              <button
                className="failed"
                onClick={() => {
                  setRemove('')
                  void call('accounts_remove', { id: a.id }).catch(notify)
                }}
              >
                Удалить?
              </button>
              <button onClick={() => setRemove('')}>Отмена</button>
            </>
          ) : (
            <>
              <button
                className="icon"
                title="Повысить приоритет"
                disabled={i === 0}
                onClick={() => call('accounts_move', { id: a.id, priority: i - 1 }).catch(notify)}
              >
                <ArrowUp />
              </button>
              <button
                className="icon"
                title="Понизить приоритет"
                disabled={i === accounts.length - 1}
                onClick={() => call('accounts_move', { id: a.id, priority: i + 1 }).catch(notify)}
              >
                <ArrowDown />
              </button>
              <button
                disabled={busy}
                className="icon"
                title="Повторить вход"
                onClick={() => login(a.id)}
              >
                <LogIn />
              </button>
              <button className="icon" title="Удалить аккаунт" onClick={() => setRemove(a.id)}>
                <Trash2 />
              </button>
              <input
                type="checkbox"
                role="switch"
                aria-label={'Использовать ' + a.email}
                checked={a.enabled}
                onChange={(e) =>
                  call('accounts_set_enabled', { id: a.id, enabled: e.target.checked }).catch(
                    notify,
                  )
                }
              />
            </>
          )}
          <div className="acct-limits" data-account={a.id}>
            {hasLimits(a) ? (
              <>
                <span className="acct-ring" title="Лимиты аккаунта">
                  <LimitRing limits={a.limits} />
                </span>
                <LimitsRows limits={a.limits} now={time} />
              </>
            ) : (
              <small className="acct-no-limits">Лимиты не загружены</small>
            )}
          </div>
        </div>
      ))}
      <button disabled={busy} className="primary mt-5" onClick={() => login()}>
        <Plus />
        Добавить аккаунт
      </button>
    </>
  )
}
