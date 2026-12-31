import { useEffect, useState } from 'react'
import { Popover, PopoverContent, PopoverTitle, PopoverTrigger } from '@ui-sdk/react/popover'
import { RefreshCw } from 'lucide-react'
import { useAccounts } from '../stores/accountStore'
import type { Account, AccountLimits, LimitWindow } from '../lib/types'
import { GlassButton } from './liquid-glass/glass-button'
import { GlassCard } from './liquid-glass/glass-card'

// Two half-arcs of one ring, r=15 around (20,20), with a small gap at 3 and 9
// o'clock. The top half is the five-hour session, the bottom half the week.
export const TOP_ARC = 'M 5.02 19.21 A 15 15 0 0 1 34.98 19.21'
export const BOTTOM_ARC = 'M 34.98 20.79 A 15 15 0 0 1 5.02 20.79'
export const LOW_REMAINING = 20

export function remainingPercent(window: LimitWindow) {
  return Math.max(0, Math.min(100, 100 - window.usedPercent))
}

export function formatLeft(seconds: number) {
  if (seconds <= 0) return 'вот-вот'
  if (seconds < 60) return 'меньше минуты'
  const days = Math.floor(seconds / 86400)
  const hours = Math.floor((seconds % 86400) / 3600)
  const minutes = Math.floor((seconds % 3600) / 60)
  if (days > 0) return `${days} д ${hours} ч`
  if (hours > 0) return `${hours} ч ${minutes} мин`
  return `${minutes} мин`
}

export function clockText(seconds: number) {
  const date = new Date(seconds * 1000)
  const time = date.toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit' })
  const now = new Date()
  const today =
    date.getFullYear() === now.getFullYear() &&
    date.getMonth() === now.getMonth() &&
    date.getDate() === now.getDate()
  if (today) return time
  return date.toLocaleDateString('ru-RU', { day: 'numeric', month: 'short' }) + ', ' + time
}

export function resetText(window: LimitWindow, now: number) {
  if (!window.resetsAt) return 'время сброса неизвестно'
  const left = window.resetsAt - now
  if (left <= 0) return 'сброс вот-вот'
  return `сброс через ${formatLeft(left)}`
}

export function activeAccount(accounts: Account[]) {
  const enabled = accounts.filter((a) => a.enabled)
  return enabled.find((a) => a.status === 'ok') ?? enabled[0] ?? accounts[0] ?? null
}

export function describeWindow(name: string, window: LimitWindow | null | undefined, now: number) {
  if (!window) return `${name}: нет данных`
  return `${name}: осталось ${Math.round(remainingPercent(window))}%, ${resetText(window, now)}`
}

export function limitsLabel(limits: AccountLimits | null | undefined, now: number) {
  if (!limits || (!limits.session && !limits.weekly)) return 'Лимиты ChatGPT: нет данных'
  return `Лимиты ChatGPT. ${describeWindow('5 часов', limits.session, now)}. ${describeWindow('Неделя', limits.weekly, now)}`
}

function useNow(interval = 15_000) {
  const [now, set] = useState(() => Math.floor(Date.now() / 1000))
  useEffect(() => {
    const timer = setInterval(() => set(Math.floor(Date.now() / 1000)), interval)
    return () => clearInterval(timer)
  }, [interval])
  return now
}

function Arc({
  d,
  window: w,
  position,
}: {
  d: string
  window: LimitWindow | null
  position: 'top' | 'bottom'
}) {
  const remaining = w ? Math.round(remainingPercent(w) * 10) / 10 : 0
  const low = remaining <= LOW_REMAINING
  const empty = !w || remaining <= 0
  return (
    <path
      className={
        `limit-arc limit-arc-${position}` +
        (low ? ' low' : '') +
        (empty ? ' empty' : '') +
        (!w ? ' none' : '')
      }
      d={d}
      pathLength={100}
      strokeDasharray={`${remaining} 100`}
      data-window={position === 'top' ? 'session' : 'weekly'}
      data-remaining={String(remaining)}
    />
  )
}

export function LimitRing({ limits }: { limits?: AccountLimits | null }) {
  return (
    <svg
      className="limit-ring"
      viewBox="0 0 40 40"
      width="40"
      height="40"
      aria-hidden="true"
      focusable="false"
    >
      <path className="limit-track" d={TOP_ARC} pathLength={100} />
      <path className="limit-track" d={BOTTOM_ARC} pathLength={100} />
      <Arc d={TOP_ARC} window={limits?.session ?? null} position="top" />
      <Arc d={BOTTOM_ARC} window={limits?.weekly ?? null} position="bottom" />
    </svg>
  )
}

function LimitRow({
  name,
  windowKey,
  window: w,
  now,
}: {
  name: string
  windowKey: 'session' | 'weekly'
  window: LimitWindow | null
  now: number
}) {
  const remaining = w ? Math.round(remainingPercent(w)) : null
  const low = remaining !== null && remaining <= LOW_REMAINING
  const exact = w?.resetsAt ? clockText(w.resetsAt) : ''
  return (
    <div
      className={'limit-row' + (low ? ' low' : '') + (!w ? ' none' : '')}
      data-window={windowKey}
      data-remaining={remaining === null ? '' : String(remaining)}
    >
      <div className="limit-row-head">
        <span className="limit-row-name">{name}</span>
        <span className="limit-row-value">{w ? `осталось ${remaining}%` : 'нет данных'}</span>
      </div>
      {w && (
        <>
          <span className="limit-bar" aria-hidden="true">
            <span style={{ width: `${remaining}%` }} />
          </span>
          <small className="limit-row-meta">
            использовано {Math.round(w.usedPercent)}% · {resetText(w, now)}
            {exact ? ` (${exact})` : ''}
          </small>
        </>
      )}
    </div>
  )
}

export function LimitsRows({
  limits,
  now,
}: {
  limits?: AccountLimits | null
  now: number
}) {
  return (
    <div className="limits-rows">
      <LimitRow
        name="5 часов"
        windowKey="session"
        window={limits?.session ?? null}
        now={now}
      />
      <LimitRow
        name="Неделя"
        windowKey="weekly"
        window={limits?.weekly ?? null}
        now={now}
      />
    </div>
  )
}

// Ring trigger in the sidebar footer with a popover that explains both halves.
export function LimitsControl() {
  const accounts = useAccounts((s) => s.accounts)
  const refreshLimits = useAccounts((s) => s.refreshLimits)
  const limitsBusy = useAccounts((s) => s.limitsBusy)
  const limitsError = useAccounts((s) => s.limitsError)
  const now = useNow()
  const account = activeAccount(accounts)
  const limits = account?.limits ?? null
  const hasData = !!limits && (!!limits.session || !!limits.weekly)
  const label = limitsLabel(limits, now)
  const canRefresh = !!account && account.enabled && account.status === 'ok'
  return (
    <Popover>
      <GlassButton asChild pull={false} tempo="quick" className="limits-trigger">
        <PopoverTrigger aria-label={label} title={label} data-has-limits={hasData ? '' : undefined}>
          <LimitRing limits={limits} />
        </PopoverTrigger>
      </GlassButton>
      <PopoverContent
        className="limits-menu"
        side="top"
        align="start"
        sideOffset={10}
        aria-label="Лимиты ChatGPT"
      >
        <GlassCard
          className="limits-panel rounded-[22px]"
          surface="frosted"
          tintAmount="tinted"
        >
          <PopoverTitle>Лимиты ChatGPT</PopoverTitle>
          {account ? (
            <div className="limits-account">
              <span className="truncate" title={account.email}>
                {account.email}
              </span>
              {account.plan && <small>{account.plan}</small>}
            </div>
          ) : (
            <p className="limits-empty">Войдите в аккаунт ChatGPT, чтобы видеть лимиты.</p>
          )}
          <LimitsRows limits={limits} now={now} />
          {limits?.credits && (
            <small className="limits-credits">Дополнительные кредиты: {limits.credits}</small>
          )}
          <div className="limits-actions">
            <small className="limits-updated">
              {limits ? `Обновлено ${clockText(limits.updatedAt)}` : 'Нет данных'}
            </small>
            <GlassButton
              size="md"
              material="clear"
              tempo="quick"
              className="limits-refresh"
              disabled={limitsBusy || !canRefresh}
              aria-busy={limitsBusy || undefined}
              icon={<RefreshCw aria-hidden />}
              iconPosition="start"
              onClick={() => void refreshLimits().catch(() => {})}
            >
              {limitsBusy ? 'Обновляю…' : 'Обновить'}
            </GlassButton>
          </div>
          {limitsError && (
            <p className="limits-error" role="alert">
              {limitsError}
            </p>
          )}
          <p className="limits-hint">
            Верхняя половина кольца — 5-часовой лимит, нижняя — недельный. Полное кольцо — лимит не
            израсходован.
          </p>
        </GlassCard>
      </PopoverContent>
    </Popover>
  )
}
