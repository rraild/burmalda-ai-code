use crate::{
    accounts,
    app::Ui,
    editor::Editor,
    menu::Action,
    services::Service,
    state::{array, pretty, s},
};
use ratatui::{
    prelude::*,
    widgets::{Block, Borders, Clear, Paragraph},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;
#[path = "overlay.rs"]
mod overlay;
#[cfg(test)]
#[path = "screens.rs"]
mod screens;
#[path = "transcript.rs"]
mod transcript;

#[derive(Clone, Copy)]
struct Palette {
    normal: Style,
    soft: Style,
    muted: Style,
    accent: Style,
    bad: Style,
    good: Style,
    code: Style,
    panel: Style,
    active: Style,
}
impl Default for Palette {
    fn default() -> Self {
        let rgb = std::env::var("COLORTERM")
            .is_ok_and(|v| matches!(v.to_lowercase().as_str(), "truecolor" | "24bit"));
        Self::new(rgb, std::env::var_os("NO_COLOR").is_some())
    }
}
impl Palette {
    fn new(rgb: bool, plain: bool) -> Self {
        let color = |hex: u32, index| {
            if plain {
                Color::Reset
            } else if rgb {
                Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
            } else {
                Color::Indexed(index)
            }
        };
        let normal = Style::default()
            .fg(color(0xf3f4f6, 255))
            .bg(color(0x111214, 233));
        let accent = normal.fg(color(0xcfd7e3, 252));
        let panel = normal.bg(color(0x21242a, 235));
        Self {
            normal,
            soft: normal.fg(color(0xb6bbc5, 250)),
            muted: normal.fg(color(0x9ea5b2, 247)),
            accent,
            bad: normal.fg(color(0xe1bac9, 182)).bold(),
            good: normal.fg(color(0xcadfd9, 152)),
            code: accent.bg(color(0x1a1c20, 234)),
            panel,
            active: if plain {
                normal.reversed()
            } else {
                normal.bg(color(0x2b2f36, 237))
            },
        }
    }
    fn focus(self) -> Style {
        self.active.bold()
    }
}
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}') {
                '�'
            } else {
                c
            }
        })
        .collect()
}
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![];
    for raw in text.split('\n') {
        let mut line = String::new();
        let mut n = 0;
        let text = clean(&raw.replace('\t', "    "));
        for g in text.graphemes(true) {
            let w = g.width();
            if n > 0 && n + w > width {
                lines.push(std::mem::take(&mut line));
                n = 0
            }
            line.push_str(g);
            n += w;
        }
        lines.push(line)
    }
    lines
}
fn row(f: &mut Frame, area: Rect, y: u16, text: &str, style: Style) {
    if y < area.bottom() {
        f.render_widget(
            Paragraph::new(clean(text)).style(style),
            Rect::new(area.x, y, area.width, 1),
        )
    }
}
fn field(f: &mut Frame, rect: Rect, edit: &Editor, style: Style, cursor: bool) {
    let (lines, r, c) = edit.layout(rect.width.saturating_sub(3) as usize);
    let start = (r + 1).saturating_sub(rect.height as usize);
    for (i, line) in lines
        .iter()
        .skip(start)
        .take(rect.height as usize)
        .enumerate()
    {
        row(
            f,
            rect,
            rect.y + i as u16,
            &format!("{} {line}", if start + i == 0 { "›" } else { " " }),
            style,
        );
    }
    if cursor {
        f.set_cursor_position((rect.x + 2 + c as u16, rect.y + (r - start) as u16))
    }
}
#[derive(Default)]
pub struct View {
    p: Palette,
    history: transcript::Transcript,
}
impl View {
    pub fn draw(&mut self, f: &mut Frame, ui: &mut Ui) {
        let p = self.p;
        let area = f.area();
        let h = area.height;
        let w = area.width;
        f.render_widget(Block::default().style(p.normal), area);
        ui.mouse_rows.clear();
        ui.mouse_columns = 2..w.saturating_sub(2);
        ui.visible_request = None;
        ui.too_small = w < 48 || h < 14;
        if ui.too_small {
            f.render_widget(
                Paragraph::new("Увеличьте окно до 48 × 14").style(p.bad),
                area,
            );
            return;
        }
        let modal = ui.menu.is_some() || !ui.chats.requests.items.is_empty() || ui.login.is_some();
        let body = Rect::new(2, 0, w - 4, h);
        let width = body.width as usize;
        let chat = ui.chat();
        let workspace = s(&chat.workspace, "path");
        row(
            f,
            body,
            0,
            &format!("Burmalda AI Code   /   {}", s(&chat.meta, "title")),
            p.accent.bold(),
        );
        let branch = if chat.branch.is_empty() {
            String::new()
        } else {
            format!("⑂ {}   ", chat.branch)
        };
        row(f, body, 1, &format!("{branch}{workspace}"), p.muted);
        let suggestions = ui.choices();
        let count = suggestions.len().min(5).min((h as usize - 10) / 2);
        let draft = &chat.draft;
        let rows = draft
            .edit
            .layout(width - 3)
            .0
            .len()
            .min(6)
            .min(h as usize / 4) as u16;
        let bottom = h - 3;
        let composer = bottom - rows - 2;
        let mut boundary = composer - count as u16;
        let model = s(&chat.meta, "model");
        let mut limit = chat.context["limit"].as_u64().unwrap_or_default();
        if limit == 0
            && let Some(m) = ui.models.iter().find(|m| m.id == model)
        {
            limit = m.context_window as u64;
        }
        let tokens = chat.context["tokens"].as_u64().unwrap_or_default();
        let effort = s(&chat.meta, "effort");
        let access = s(&chat.meta, "access");
        let runs = ui.chats.map.values().filter(|c| c.active.is_some()).count();
        let progress = if chat.context["compacting"] == true {
            "Сжатие"
        } else if let Some(job) = ui.busy {
            job
        } else if chat.active.is_some() {
            "Ответ"
        } else if runs > 0 {
            "В фоне"
        } else {
            ""
        };
        let state = if progress.is_empty() {
            String::new()
        } else {
            format!(
                "{} {progress}  ",
                ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"][ui.tick % 10]
            )
        };
        let badge = if chat.unread {
            "↓ Новые · End  "
        } else {
            ""
        };
        let queue = if chat.queued.is_empty() {
            String::new()
        } else {
            format!("Ожидают: {} · /queue  ", chat.queued.len())
        };
        row(
            f,
            body,
            composer - 1,
            &format!(
                "{badge}{state}{queue}{model} · {effort} · {access}   {tokens}/{limit} ток.   запусков: {runs}"
            ),
            p.soft,
        );
        boundary -= 1;
        if let Some(v) = &ui.voice {
            boundary -= 1;
            row(
                f,
                body,
                boundary,
                &format!("● {} · F6 стоп · Esc отмена   {}", v.status, v.partial),
                p.good,
            )
        } else if !draft.images.is_empty() {
            boundary -= 1;
            row(
                f,
                body,
                boundary,
                &draft
                    .images
                    .iter()
                    .map(|i| format!("[{}]", i.name))
                    .collect::<Vec<_>>()
                    .join(" "),
                p.good,
            )
        }
        let selected = ui.completion.min(suggestions.len().saturating_sub(1));
        let first = (selected + 1).saturating_sub(count);
        for (i, (name, hint)) in suggestions.iter().enumerate().skip(first).take(count) {
            row(
                f,
                body,
                boundary + (i - first) as u16,
                &format!("  {name}   {hint}"),
                if i == selected { p.focus() } else { p.soft },
            );
        }
        let input = Rect::new(1, composer, w - 2, rows + 2);
        f.render_widget(Block::default().style(p.panel), input);
        field(
            f,
            Rect::new(2, composer + 1, w - 4, rows),
            &draft.edit,
            p.panel,
            !modal,
        );
        if draft.edit.text.is_empty() {
            row(
                f,
                Rect::new(4, composer + 1, w - 6, 1),
                composer + 1,
                "Задайте вопрос или введите /",
                p.panel.fg(p.muted.fg.unwrap()),
            )
        }
        let account = ui
            .accounts
            .iter()
            .find(|a| a.email == chat.account)
            .or_else(|| ui.accounts.iter().find(|a| a.enabled && a.status == "ok"));
        let label = account
            .map(|a| format!("{} · {}   {}", a.email, a.plan, accounts::limits(a, true)))
            .unwrap_or_else(|| "Нет активного аккаунта · /accounts".into());
        row(f, body, bottom, &label, p.muted);
        if ui.notice.is_empty() {
            row(
                f,
                body,
                bottom + 1,
                "/ команды   @ файлы   Ctrl+P чаты   F2 вызов   F1 помощь   Ctrl+Q выход",
                p.muted,
            )
        } else {
            row(f, body, bottom + 1, &ui.notice, p.accent)
        }
        let transcript = Rect::new(body.x, 3, body.width, boundary.saturating_sub(3));
        let (total, focus) = self.history.layout(chat, ui.generation, width, p);
        ui.page = transcript.height as usize;
        ui.bottom = total.saturating_sub(ui.page);
        if ui.focus_tool {
            if let Some(line) = focus {
                ui.edit().top = Some(line.saturating_sub(1).min(ui.bottom))
            }
            ui.focus_tool = false;
        }
        let chat = ui.chats.chat();
        let skip = chat.top.unwrap_or(ui.bottom).min(ui.bottom);
        if total == 0 && transcript.height >= 2 {
            row(f, transcript, 3, "С чего начнём?", p.normal.bold());
            row(
                f,
                transcript,
                4,
                "/workspaces  выбрать папку    /sessions  история",
                p.muted,
            );
        } else {
            self.history
                .paint(f, transcript, skip, chat, &mut ui.mouse_rows)
        }
        if modal {
            ui.mouse_rows.clear();
            self.overlay(f, ui)
        }
    }
}
