use crate::{Events, app::App, render::View};
use anyhow::Result;
use burmalda_core::Engine;
use crossterm::{
    cursor::Show,
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyEventKind, MouseButton, MouseEventKind as Mouse,
    },
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};
use std::{
    io::{self, stdout},
    panic,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tokio::sync::mpsc;

static ACTIVE: AtomicBool = AtomicBool::new(false);
fn restore() {
    if ACTIVE.swap(false, Ordering::SeqCst) {
        #[cfg(unix)]
        let _ = execute!(stdout(), event::PopKeyboardEnhancementFlags);
        // Keep restoring the screen even when an optional mode is unsupported.
        let _ = execute!(stdout(), DisableMouseCapture);
        let _ = execute!(stdout(), DisableBracketedPaste);
        let _ = execute!(stdout(), LeaveAlternateScreen);
        let _ = execute!(stdout(), Show);
        let _ = disable_raw_mode();
    }
}
struct Screen;
impl Screen {
    fn enter() -> io::Result<Self> {
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            restore();
            previous(info)
        }));
        enable_raw_mode()?;
        ACTIVE.store(true, Ordering::SeqCst);
        let guard = Self;
        execute!(stdout(), EnterAlternateScreen)?;
        if let Err(e) = execute!(stdout(), EnableBracketedPaste)
            && e.kind() != io::ErrorKind::Unsupported
        {
            return Err(e);
        }
        execute!(stdout(), EnableMouseCapture)?;
        #[cfg(unix)]
        execute!(
            stdout(),
            event::PushKeyboardEnhancementFlags(
                event::KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
            )
        )?;
        Ok(guard)
    }
}
impl Drop for Screen {
    fn drop(&mut self) {
        restore()
    }
}

// Unlike the Unix backend, ReadConsoleInput can deliver the paste delimiters
// as individual key records. Keep embedded Enter/Tab out of the command loop.
#[cfg(any(windows, test))]
#[derive(Default)]
struct WindowsPaste {
    prefix: Vec<Event>,
    text: Option<String>,
}
#[cfg(any(windows, test))]
impl WindowsPaste {
    fn feed(&mut self, event: Event, mut send: impl FnMut(Event)) {
        use event::KeyCode::{Char, Enter, Esc, Tab};
        let Event::Key(mut key) = event else {
            send(event);
            return;
        };
        if key.kind == KeyEventKind::Release {
            return;
        }
        // ReadConsoleInput + crossterm resolves Ctrl shortcuts through the
        // active keyboard layout. Keep physical shortcuts on Russian keyboards.
        if key.modifiers == event::KeyModifiers::CONTROL {
            key.code = match key.code {
                Char('й' | 'Й' | 'Q') => Char('q'),
                Char('с' | 'С' | 'C') => Char('c'),
                Char('т' | 'Т' | 'N') => Char('n'),
                Char('з' | 'З' | 'P') => Char('p'),
                Char('о' | 'О' | 'J') => Char('j'),
                code => code,
            };
        }
        let event = Event::Key(key);
        if key.code == Char('q') && key.modifiers.contains(event::KeyModifiers::CONTROL) {
            // Ctrl+Q remains available even after an incomplete paste sequence.
            send(event);
            return;
        }
        if let Some(text) = &mut self.text {
            match key.code {
                Char(c) => text.push(c),
                Enter => text.push('\n'),
                Tab => text.push('\t'),
                Esc => text.push('\x1b'),
                _ => return,
            }
            const END: &str = "\x1b[201~";
            if text.ends_with(END) {
                text.truncate(text.len() - END.len());
                send(Event::Paste(self.text.take().unwrap()));
            }
            return;
        }
        const START: [event::KeyCode; 6] =
            [Esc, Char('['), Char('2'), Char('0'), Char('0'), Char('~')];
        if key.code != START[self.prefix.len()] {
            self.flush(&mut send);
            if key.code != Esc {
                send(event);
                return;
            }
        }
        self.prefix.push(event);
        if self.prefix.len() == START.len() {
            self.prefix.clear();
            self.text = Some(String::new());
        }
    }
    fn flush(&mut self, send: impl FnMut(Event)) {
        self.prefix.drain(..).for_each(send);
    }
}

#[test]
fn windows_shortcuts_follow_physical_keys_without_transliterating_text() {
    use event::{KeyCode::Char, KeyEvent, KeyModifiers as M};
    let mut paste = WindowsPaste::default();
    for (ru, en) in "йстзо".chars().zip("qcnpj".chars()) {
        let ctrl = |ch| Event::Key(KeyEvent::new(Char(ch), M::CONTROL));
        let plain = Event::Key(Char(ru).into());
        let mut events = Vec::new();
        paste.feed(ctrl(ru), |e| events.push(e));
        paste.feed(plain.clone(), |e| events.push(e));
        assert_eq!(events, [ctrl(en), plain]);
    }
}

#[test]
fn windows_paste_is_one_event_and_plain_escape_is_not_swallowed() {
    use event::KeyCode::{Char, Enter, Esc, Tab};
    let mut paste = WindowsPaste::default();
    let mut events = Vec::new();
    let mut send = |e| events.push(e);
    for c in "\x1b[200~Привет\n/quit\t🦀\x1b[201~\x1b".chars() {
        let code = match c {
            '\x1b' => Esc,
            '\n' => Enter,
            '\t' => Tab,
            c => Char(c),
        };
        paste.feed(Event::Key(code.into()), &mut send);
    }
    paste.flush(send);
    assert_eq!(
        events,
        [
            Event::Paste("Привет\n/quit\t🦀".into()),
            Event::Key(Esc.into())
        ]
    );
}

// One bounded reader owns poll/read. Never leave a blocking read in the Tokio pool on exit.
fn input() -> mpsc::Receiver<io::Result<Event>> {
    let (tx, rx) = mpsc::channel(128);
    std::thread::spawn(move || {
        #[cfg(windows)]
        let mut paste = WindowsPaste::default();
        let send = |event| {
            let _ = tx.blocking_send(Ok(event));
        };
        while !tx.is_closed() {
            match event::poll(Duration::from_millis(50))
                .and_then(|ready| ready.then(event::read).transpose())
            {
                Ok(Some(event)) => {
                    #[cfg(windows)]
                    paste.feed(event, send);
                    #[cfg(not(windows))]
                    send(event);
                }
                Ok(None) => {
                    #[cfg(windows)]
                    paste.flush(send);
                }
                Err(e) => {
                    let _ = tx.blocking_send(Err(e));
                    break;
                }
            }
        }
    });
    rx
}
pub(crate) fn dispatch(app: &mut App, event: Event) -> bool {
    // Do not answer a newly arrived or queued request with input intended
    // for the composer or the previous modal before it has been drawn.
    let pending = app
        .ui
        .chats
        .requests
        .items
        .front()
        .map(|r| (crate::state::s(&r.body, "requestId"), r.index));
    let visible = app
        .ui
        .visible_request
        .as_ref()
        .map(|(id, i)| (id.as_str(), *i));
    if app.ui.too_small || pending != visible {
        match event {
            Event::Resize(..) => (),
            Event::Key(k)
                if k.modifiers.contains(event::KeyModifiers::CONTROL)
                    && matches!(k.code, event::KeyCode::Char('c' | 'q')) => {}
            _ => return true,
        }
    }
    match event {
        Event::Key(k) if k.kind != KeyEventKind::Release => app.key(k),
        Event::Paste(s) => app.paste(&s),
        Event::Mouse(m) => match m.kind {
            Mouse::ScrollUp => app.ui.scroll(-3),
            Mouse::ScrollDown => app.ui.scroll(3),
            Mouse::Down(MouseButton::Left)
            | Mouse::Drag(MouseButton::Left)
            | Mouse::Up(MouseButton::Left) => {
                let down = m.kind == Mouse::Down(MouseButton::Left);
                let up = m.kind == Mouse::Up(MouseButton::Left);
                let dragging = app.ui.dragging;
                if down || up {
                    app.ui.dragging = false;
                }
                if app.ui.mouse_columns.contains(&m.column)
                    && let Some(&(_, i)) = app.ui.mouse_rows.iter().find(|&&(row, _)| row == m.row)
                {
                    if let Some(req) = app.ui.chats.requests.items.front_mut() {
                        // Never submit an approval with a mouse release or a stale hit target.
                        if down && i < req.len() {
                            req.cursor = i
                        }
                    } else if let Some(menu) = &mut app.ui.menu {
                        if down || dragging {
                            menu.index = i;
                        }
                        if down {
                            app.ui.dragging = menu.picker;
                        }
                        if dragging && up && menu.picker {
                            app.key(event::KeyCode::Enter.into());
                        }
                    } else if down && app.ui.login.is_none() {
                        app.ui.edit().selected = Some(i);
                        app.ui.edit().toggle_tool()
                    }
                }
            }
            _ => return false,
        },
        Event::Resize(..) => {
            app.ui.dragging = false;
            app.ui.mouse_rows.clear();
            app.ui.too_small = true; // Wait for the new layout.
        }
        _ => return false,
    }
    true
}
pub async fn run(engine: Arc<Engine>, mut events: Events) -> Result<()> {
    let mut app = App::start(engine).await?;
    let _guard = Screen::enter()?;
    let mut terminal = Terminal::new(CrosstermBackend::new(stdout()))?;
    let mut view = View::default();
    let mut keys = input();
    let mut clock = tokio::time::interval(Duration::from_millis(33));
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let start = Instant::now();
    let mut dirty = true;
    while !app.ui.exit {
        tokio::select! {
            Some(event) = events.recv() => {
                app.event(event);
                dirty = true;
            }
            Some(reply) = app.jobs.join_next(), if !app.jobs.is_empty() => {
                app.complete(reply?);
                dirty = true;
            }
            key = keys.recv() => {
                let Some(event) = key else { break };
                dirty |= dispatch(&mut app, event?);
            }
            _ = clock.tick() => {
                let ui = &mut app.ui;
                let tick = (start.elapsed().as_millis() / 100) as usize;
                let animated = ui.busy.is_some() || ui.voice.is_some()
                    || ui.chats.map.values().any(|c| c.active.is_some());
                if dirty || tick != ui.tick && animated {
                    ui.tick = tick;
                    terminal.draw(|f| view.draw(f, ui))?;
                    dirty = false;
                }
            }
        }
    }
    Ok(())
}
