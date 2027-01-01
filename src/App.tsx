import { useGit } from './stores/gitStore'
import { GitPanel } from './components/GitPanel'
import { useMcp } from './stores/mcpStore'
import { useState, useEffect, useRef } from 'react'
import { desktop, subscribe } from './lib/ipc'
import { macOS } from './lib/platform'
import { Titlebar } from './components/Titlebar'
import { Sidebar } from './components/Sidebar'
import { ChatView, Header } from './components/ChatView'
import { SettingsModal } from './components/SettingsModal'
import { OAuthDialog } from './components/OAuthDialog'
import { UpdateDialog } from './components/UpdateDialog'
import { Lightbox } from './components/Lightbox'
import { QuestionDialog } from './components/QuestionDialog'
import { CommandsDialog } from './components/CommandsDialog'
import { useUpdates } from './stores/updateStore'
import { cancel, notify, useChat } from './stores/chatStore'
import { useAccounts } from './stores/accountStore'
import { useSessions } from './stores/sessionStore'
import { useSettings } from './stores/settingsStore'
import { cancelVoice, subscribeVoice } from './stores/voiceStore'

export default function App() {
  const [open, toggle] = useState(() => innerWidth >= 820)
  const notice = useChat((s) => s.notice),
    theme = useSettings((s) => s.value.theme)
  const gitOpen = useGit((s) => s.open)
  const tab = useSettings((s) => s.tab)
  const sessionId = useSessions((s) => s.id)
  const question = useChat((s) => s.chats[sessionId]?.question)
  const shownSession = useRef('')
  useEffect(() => {
    const previous = shownSession.current
    shownSession.current = sessionId
    // Close the mobile sidebar only when the user actually switches chats. The
    // first session id arrives after startup and must not close a sidebar that
    // was already opened.
    if (previous && sessionId && previous !== sessionId && innerWidth < 820) toggle(false)
  }, [sessionId])
  useEffect(() => {
    const query = matchMedia('(prefers-color-scheme: light)')
    const apply = () => {
      document.documentElement.dataset.theme =
        theme === 'system' ? (query.matches ? 'light' : 'dark') : theme
    }
    apply()
    query.addEventListener('change', apply)
    return () => query.removeEventListener('change', apply)
  }, [theme])
  useEffect(() => {
    if (!desktop) return
    void useUpdates.getState().checkNow(true)
    const { load } = useAccounts.getState(),
      sessions = useSessions.getState()
    const off = subscribe(
      (e) => {
        useChat.getState().event(e)
        if (e.type === 'tool_end' || e.type === 'run_finished') useGit.getState().schedule(e.sessionId)
        if (e.type === 'run_started' || e.type === 'run_finished')
          void sessions.refresh().catch(notify)
        if (e.type === 'session_title' && e.title) {
          const current = useSessions.getState()
          current.setTitle(e.sessionId, e.title)
          if (current.query.trim()) void current.search(current.query)
        }
      },
      () => {
        void load()
        void useSettings.getState().catalog()
      },
      () => {
        void load()
      },
      () => void useMcp.getState().load(),
      useAccounts.getState().oauthReady,
    )
    // Refresh the account quota every five minutes while the window is visible.
    const limits = setInterval(() => {
      if (document.visibilityState !== 'visible') return
      const { accounts, limitsBusy, refreshLimits } = useAccounts.getState()
      if (!limitsBusy && accounts.some((a) => a.enabled && a.status === 'ok'))
        void refreshLimits().catch(() => {})
    }, 5 * 60_000)
    const voice = subscribeVoice()
    void Promise.all([off, voice, load(), useSettings.getState().init()])
      .then(sessions.init)
      .then(useSettings.getState().catalog)
      .catch(notify)
    return () => {
      clearInterval(limits)
      void off.then((f) => f())
      void voice.then((f) => f())
    }
  }, [])
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (
        document.querySelector(
          'dialog[open],:popover-open,.composer-suggest',
        )
      )
        return
      const sessions = useSessions.getState(),
        chat = useChat.getState().chats[sessions.id],
        run = chat?.run,
        prefs = useSettings.getState()
      if (e.key === 'Escape') {
        // Local editors handle Escape after this capture listener.
        if (
          e.target instanceof Element &&
          e.target.closest('.session-search,.session[class*="mode-"],.queue-edit')
        ) return
        if (prefs.tab || cancelVoice()) return
        else if (run) void cancel(run)
      }
      if ((macOS ? e.metaKey : e.ctrlKey) && !e.altKey && !e.shiftKey && !prefs.tab) {
        const code =
          e.code ||
          ({ n: 'KeyN', o: 'KeyO', k: 'KeyK', ',': 'Comma' } as Record<string, string>)[
            e.key.toLowerCase()
          ]
        if (code === 'KeyN') {
          e.preventDefault()
          if (!e.repeat) void sessions.create()
        }
        if (code === 'KeyO') {
          e.preventDefault()
          if (!e.repeat && !run && !chat?.pending) void sessions.pick()
        }
        if (code === 'KeyK') {
          e.preventDefault()
          if (e.repeat) return
          toggle(true)
          // The sidebar may mount in this update, so focus the field after the
          // commit instead of synchronously.
          setTimeout(() => {
            const input = document.querySelector<HTMLInputElement>('.session-search input')
            input?.focus()
            input?.select()
          })
        }
        if (code === 'Comma') {
          e.preventDefault()
          prefs.open('general')
        }
      }
    }
    // Capture before a popup handles Escape: with reduced motion it may close
    // synchronously, and the same key must not also stop the running reply.
    window.addEventListener('keydown', key, true)
    return () => window.removeEventListener('keydown', key, true)
  }, [])
  return (
    <>
      <Titlebar open={open} toggle={() => toggle((value) => !value)} />
      <div className="shell">
        <Header />
        <div className="workspace">
          {open && (
            <>
              <Sidebar />
              <button
                className="scrim"
                onClick={() => toggle(false)}
                aria-label="Скрыть боковую панель"
              />
            </>
          )}
          <ChatView />
        </div>
      </div>
      {gitOpen && <GitPanel />}
      <OAuthDialog />
      <UpdateDialog />
      <Lightbox />
      {question && (
        <QuestionDialog key={question.requestId} sessionId={sessionId} event={question} />
      )}
      <CommandsDialog />
      {tab ? (
        <SettingsModal />
      ) : (
        notice && (
          <div className="toast" role="status">
            {notice}
          </div>
        )
      )}
    </>
  )
}
