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
        let _ = execute!(
            stdout(),
            DisableMouseCapture,
            DisableBracketedPaste,
            LeaveAlternateScreen,
            Show
        );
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
        execute!(
            stdout(),
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture
        )?;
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

// One bounded reader owns poll/read. Never leave a blocking read in the Tokio pool on exit.
fn input() -> mpsc::Receiver<io::Result<Event>> {
    let (tx, rx) = mpsc::channel(128);
    std::thread::spawn(move || {
        while !tx.is_closed() {
            let result = match event::poll(Duration::from_millis(50)) {
                Ok(false) => continue,
                Ok(true) => event::read(),
                Err(e) => Err(e),
            };
            let failed = result.is_err();
            if tx.blocking_send(result).is_err() || failed {
                break;
            }
        }
    });
    rx
}
fn dispatch(app: &mut App, event: Event) -> bool {
    match event {
        Event::Key(k) if k.kind != KeyEventKind::Release => app.key(k),
        Event::Paste(s) => app.paste(&s),
        Event::Mouse(m) => match m.kind {
            Mouse::ScrollUp => app.ui.scroll(-3),
            Mouse::ScrollDown => app.ui.scroll(3),
            Mouse::Down(MouseButton::Left) | Mouse::Drag(MouseButton::Left) => {
                if let Some(&(_, i)) = app.ui.mouse_rows.iter().find(|&&(row, _)| row == m.row) {
                    if let Some(req) = app.ui.chats.requests.items.front_mut() {
                        req.cursor = i
                    } else if let Some(menu) = &mut app.ui.menu {
                        menu.index = i
                    } else if m.kind == Mouse::Down(MouseButton::Left) {
                        app.ui.edit().selected = Some(i);
                        app.ui.edit().toggle_tool()
                    }
                }
            }
            _ => return false,
        },
        Event::Resize(..) => (),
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
            Some(event)=events.recv()=>{app.event(event);dirty=true;}
            Some(reply)=app.jobs.join_next(),if !app.jobs.is_empty()=>{app.complete(reply?);dirty=true;}
            key=keys.recv()=>{let Some(event)=key else{break};dirty|=dispatch(&mut app,event?);}
            _=clock.tick()=>{
                let ui=&mut app.ui;let tick=(start.elapsed().as_millis()/100) as usize;
                if dirty||tick!=ui.tick&&(ui.busy.is_some()||ui.voice.is_some()||ui.chats.map.values().any(|c|c.active.is_some())){
                    ui.tick=tick;terminal.draw(|f|view.draw(f,ui))?;dirty=false;
                }
            }
        }
    }
    Ok(())
}
