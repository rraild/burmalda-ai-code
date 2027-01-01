use super::*;
use crate::state::Request;

#[derive(Default)]
struct Dialog<'a> {
    title: String,
    notes: String,
    labels: Vec<String>,
    index: usize,
    edit: Option<&'a Editor>,
    hint: &'static str,
    masked: bool,
}
impl<'a> Dialog<'a> {
    fn request(req: &'a Request, origin: &str) -> Self {
        let v = &req.body;
        if req.approval() {
            let args = pretty(&v["args"]);
            let source = if v["mcp"].is_null() {
                String::new()
            } else {
                format!("\nMCP: {}", pretty(&v["mcp"]))
            };
            let summary = args
                .split_whitespace()
                .take(10)
                .collect::<Vec<_>>()
                .join(" ");
            Self {
                title: format!("Разрешение · {} · {origin}", s(v, "name")),
                notes: format!(
                    "Папка: {}{source}\n{}\n\nАргументы:\n{args}",
                    s(v, "root"),
                    summary.chars().take(110).collect::<String>()
                ),
                labels: vec![
                    "Разрешить один раз".into(),
                    "Всегда для этого чата".into(),
                    "Отклонить".into(),
                ],
                index: req.cursor,
                hint: "↑↓ выбор · Enter ответ · Esc отказ · PgUp/PgDn аргументы",
                ..Default::default()
            }
        } else {
            let q = req.question();
            let multiple = q["multiple"] == true;
            let mut labels = vec![];
            let mut notes = s(q, "question").to_owned();
            for (i, opt) in req.options().iter().enumerate() {
                let label = s(opt, "label");
                let description = s(opt, "description");
                let check = if !multiple {
                    ""
                } else if req.selected.contains(&i) {
                    "[×] "
                } else {
                    "[ ] "
                };
                labels.push(format!("{check}{label}"));
                if i == req.cursor {
                    notes.push_str(&format!("\n\n{label}\n{description}"))
                }
            }
            let editing = req.cursor == labels.len();
            labels.push("Свой ответ…".into());
            Self {
                title: format!(
                    "Вопрос {}/{} · {origin}",
                    req.index + 1,
                    array(&v["questions"]).len()
                ),
                notes,
                labels,
                index: req.cursor,
                edit: editing.then_some(&req.custom),
                hint: if multiple {
                    "Пробел отметить · Enter ответ · Esc отмена"
                } else {
                    "↑↓ выбор · Enter ответ · Esc отмена"
                },
                ..Default::default()
            }
        }
    }
}
impl View {
    pub(super) fn overlay(&self, f: &mut Frame, ui: &mut Ui) {
        let p = self.p;
        let (dialog, scroll) = if let Some(req) = ui.chats.requests.items.front() {
            let id = s(&req.body, "sessionId");
            let title = ui
                .chats
                .map
                .get(id)
                .map(|c| s(&c.meta, "title"))
                .unwrap_or(id);
            let task = s(&req.body, "taskId");
            let origin = if task.is_empty() {
                title.to_string()
            } else {
                format!("{title} · task {task}")
            };
            (Dialog::request(req, &origin), req.scroll)
        } else if let Some(url) = &ui.login {
            (
                Dialog {
                    title: "Вход в ChatGPT".into(),
                    notes: if url.is_empty() {
                        "Завершите вход в системном браузере.".into()
                    } else {
                        format!(
                            "Не удалось открыть браузер. Откройте ссылку вручную на этом компьютере:\n{url}"
                        )
                    },
                    hint: "Enter открыть снова · Esc отменить",
                    ..Default::default()
                },
                ui.login_scroll,
            )
        } else if let Some(m) = &ui.menu {
            (
                Dialog {
                    title: m.title.clone(),
                    notes: m.notes.clone(),
                    labels: m.visible().iter().map(|(label, _)| label.clone()).collect(),
                    index: m.index,
                    edit: m.form.as_ref().map(|(edit, _)| edit).or(m.filter.as_ref()),
                    masked: matches!(&m.form, Some((_, Action::Service(Service::McpImport)))),
                    hint: if m.form.is_some() {
                        "Enter принять · Esc отменить"
                    } else {
                        "↑↓ выбор · Enter открыть · PgUp/PgDn читать · Esc назад"
                    },
                },
                m.scroll,
            )
        } else {
            return;
        };
        let window = f.area();
        let w = (window.width - 4).min(110);
        let h = (window.height - 2).min(36);
        let outer = Rect::new((window.width - w) / 2, (window.height - h) / 2, w, h);
        f.render_widget(Clear, outer);
        f.render_widget(
            Block::default()
                .borders(Borders::ALL)
                .style(p.normal)
                .border_style(p.muted)
                .title(format!(" {} ", clean(&dialog.title))),
            outer,
        );
        let area = Rect::new(outer.x + 2, outer.y + 1, w - 4, h - 2);
        let mut y = area.y;
        if let Some(edit) = dialog.edit {
            if dialog.masked {
                row(
                    f,
                    area,
                    y,
                    &format!("› Ввод скрыт · {} байт", edit.text.len()),
                    p.panel,
                );
                y += 1
            } else {
                let rows = edit.layout((area.width - 3) as usize).0.len().min(3) as u16;
                field(
                    f,
                    Rect::new(area.x, y, area.width, rows),
                    edit,
                    p.panel,
                    true,
                );
                y += rows;
            }
        }
        let space = (area.bottom() - y - 1) as usize;
        let lines = if dialog.notes.is_empty() {
            vec![]
        } else {
            wrap(&dialog.notes, area.width as usize)
        };
        let labels = dialog.labels.len();
        let rows = if lines.is_empty() {
            0
        } else {
            lines.len().min(space - labels.min(space / 2))
        };
        let top = scroll.min(lines.len().saturating_sub(rows));
        for text in lines.iter().skip(top).take(rows) {
            let style = match text.chars().next() {
                Some('+') => p.good,
                Some('-') => p.bad,
                _ => p.soft,
            };
            row(f, area, y, text, style);
            y += 1;
        }
        let visible = space - rows;
        let start = (dialog.index + 1).saturating_sub(visible);
        for (i, label) in dialog.labels.iter().enumerate().skip(start).take(visible) {
            let selected = i == dialog.index;
            row(
                f,
                area,
                y,
                &format!("{} {label}", if selected { "›" } else { " " }),
                if selected { p.focus() } else { p.normal },
            );
            ui.mouse_columns = area.x..area.right();
            ui.mouse_rows.push((y, i));
            y += 1;
        }
        let counter = if lines.len() > rows {
            format!("{}–{}/{}  ", top + 1, top + rows, lines.len())
        } else {
            String::new()
        };
        row(
            f,
            area,
            area.bottom() - 1,
            &format!("{counter}{}", dialog.hint),
            p.muted,
        );
        ui.page = if rows > 0 { rows } else { visible };
        if let Some(req) = ui.chats.requests.items.front_mut() {
            ui.visible_request = Some((s(&req.body, "requestId").into(), req.index));
            req.scroll = top
        } else if ui.login.is_some() {
            ui.login_scroll = top
        } else if let Some(m) = &mut ui.menu {
            m.scroll = top
        }
    }
}
