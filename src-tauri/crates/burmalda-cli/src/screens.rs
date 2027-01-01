use super::*;
use crate::{
    menu::Menu,
    state::{Chat, Kind},
};
use ratatui::backend::TestBackend;
use serde_json::json;

fn ui() -> Ui {
    let mut ui = Ui::default();
    ui.chats.current = "a".into();
    ui.chats.map.insert("a".into(),Chat{
        meta:json!({"id":"a","title":"Диалог","model":"demo","access":"ask","effort":"medium"}),
        workspace:json!({"path":"C:/демо"}),branch:"feature".into(),..Default::default()
    });
    ui
}
fn draw(view: &mut View, ui: &mut Ui, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| view.draw(f, ui)).unwrap();
    let buf = term.backend().buffer();
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| buf[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_string()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
#[test]
fn resizes_without_changing_draft_or_leaking_control_sequences() {
    let mut ui = ui();
    let mut view = View::default();
    ui.edit().draft.edit.insert("Строка 1\nСтрока 2 🦀");
    ui.edit().push(
        Kind::Text,
        "## Ответ\n```rust\nlet x = 1;\n```\n\x1b[2J".into(),
        "r",
        "",
    );
    assert!(draw(&mut view, &mut ui, 40, 10).contains("Увеличьте"));
    let wide = draw(&mut view, &mut ui, 98, 26);
    for value in [
        "Диалог",
        "feature",
        "Ответ",
        "│ let x = 1;",
        "Строка 2",
        "demo · medium · ask",
    ] {
        assert!(wide.contains(value), "{wide}")
    }
    assert!(!wide.contains('\x1b'));
    ui.edit().draft.edit = Editor::new("/".into());
    assert!(draw(&mut view, &mut ui, 48, 14).contains("new"));
}
#[test]
fn login_copy_hint_and_status_fit_the_minimum_screen() {
    let mut ui = ui();
    let mut view = View::default();
    ui.login = Some("Вход".into());
    ui.login_status = "Ссылка скопирована".into();
    let screen = draw(&mut view, &mut ui, 48, 14);
    for hint in [
        "C — скопировать ссылку",
        "Ссылка скопирована",
        "Enter открыть снова",
        "Esc отменить",
    ] {
        assert!(screen.contains(hint), "{screen}");
    }
    ui.login = None;
    assert!(!draw(&mut view, &mut ui, 48, 14).contains("Ссылка скопирована"));
}

#[test]
fn anchored_scroll_and_incremental_tool_output() {
    let mut ui = ui();
    let mut view = View::default();
    ui.edit().push(
        Kind::Text,
        (0..50).map(|n| format!("Линия {n}\n")).collect(),
        "r",
        "",
    );
    let emit = |ui: &mut Ui, kind: &str| {
        ui.chats.reduce(json!({"type":kind,"runId":"r","sessionId":"a","callId":"f","name":"read_file","chunk":"фрагмент","output":"готово","args":{"path":"a.rs"}}))
    };
    emit(&mut ui, "run_started");
    emit(&mut ui, "tool_start");
    emit(&mut ui, "tool_output");
    assert!(draw(&mut view, &mut ui, 82, 24).contains("фрагмент"));
    ui.scroll(-6);
    let top = ui.chat().top;
    emit(&mut ui, "tool_end");
    let text = draw(&mut view, &mut ui, 82, 24);
    assert!(text.contains("Новые"));
    assert_eq!(ui.chat().top, top);
    ui.scroll(100);
    assert!(!ui.chat().unread);
    assert!(ui.chat().top.is_none());
    ui.edit().toggle_tool();
    let text = draw(&mut view, &mut ui, 82, 24);
    assert!(text.contains("готово"));
    assert!(text.contains("✓  read_file"));
    assert!(!text.contains("фрагмент"));
}
#[test]
fn background_approval_preempts_masked_input_and_scrolls_to_the_last_argument() {
    let mut ui = ui();
    let mut view = View::default();
    let mut m = Menu::new("MCP");
    m.form = Some((
        Editor::new("not-for-display".into()),
        Service::McpImport.into(),
    ));
    ui.menu = Some(m);
    let masked = draw(&mut view, &mut ui, 80, 20);
    assert!(masked.contains("Ввод скрыт"));
    assert!(!masked.contains("not-for-display"));
    ui.chats.map.insert(
        "b".into(),
        Chat {
            meta: json!({"title":"Другой чат"}),
            active: Some("r".into()),
            ..Default::default()
        },
    );
    ui.chats.reduce(json!({"type":"approval","sessionId":"b","runId":"r","name":"write_file","args":{"data":"строка\n".repeat(150),"z":"последний"}}));
    let start = draw(&mut view, &mut ui, 80, 20);
    assert!(start.contains("Другой чат"));
    assert!(start.contains("› Отклонить"));
    assert!(!start.contains("последний"));
    ui.scroll(10_000);
    let end = draw(&mut view, &mut ui, 80, 20);
    assert!(end.contains("последний"));
    assert!(!end.contains("not-for-display"));
    assert_eq!(ui.chats.current, "a");
}
#[test]
fn truecolor_indexed_and_plain_fallback() {
    assert_eq!(
        Palette::new(true, false).normal.bg,
        Some(Color::Rgb(17, 18, 20))
    );
    assert!(matches!(
        Palette::new(false, false).accent.fg,
        Some(Color::Indexed(_))
    ));
    let p = Palette::new(true, true);
    assert_eq!(p.bad.fg, Some(Color::Reset));
    assert!(p.focus().add_modifier.contains(Modifier::REVERSED));
    assert_eq!(wrap("a界e\u{301}", 3), ["a界", "e\u{301}"]);
}
