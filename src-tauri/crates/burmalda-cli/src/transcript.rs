//! Cached, cell-wrapped transcript. Streaming only invalidates the growing entry.
use super::{Palette, clean, wrap};
use crate::state::{Chat, Entry, Kind};
use ratatui::prelude::*;

#[derive(Default)]
pub(super) struct Transcript {
    generation: usize,
    width: usize,
    blocks: Vec<Block>,
}
struct Block {
    key: (usize, bool, bool, bool),
    lines: Vec<Line<'static>>,
}
impl Transcript {
    pub fn layout(
        &mut self,
        c: &Chat,
        generation: usize,
        width: usize,
        p: Palette,
    ) -> (usize, Option<usize>) {
        if (self.generation, self.width) != (generation, width) {
            self.blocks.clear();
            self.width = width;
            self.generation = generation
        }
        self.blocks.truncate(c.entries.len());
        let mut height = 0;
        let mut focus = None;
        for (i, e) in c.entries.iter().enumerate() {
            let selected = c.selected == Some(i);
            let key = (
                e.text.len(),
                e.tool.as_ref().is_some_and(|t| t.finished),
                e.tool.as_ref().is_some_and(|t| t.expanded),
                selected,
            );
            if self.blocks.get(i).is_none_or(|b| b.key != key) {
                let b = Block {
                    key,
                    lines: lines(e, width, p, selected),
                };
                if i == self.blocks.len() {
                    self.blocks.push(b)
                } else {
                    self.blocks[i] = b
                }
            }
            if selected {
                focus = Some(height)
            }
            height += self.blocks[i].lines.len();
        }
        (height, focus)
    }
    pub fn paint(
        &self,
        f: &mut Frame,
        area: Rect,
        mut skip: usize,
        c: &Chat,
        mouse: &mut Vec<(u16, usize)>,
    ) {
        let mut y = area.y;
        for (i, b) in self.blocks.iter().enumerate() {
            if skip >= b.lines.len() {
                skip -= b.lines.len();
                continue;
            }
            for line in &b.lines[skip..] {
                if y >= area.bottom() {
                    return;
                }
                if c.entries[i].tool.is_some() {
                    mouse.push((y, i))
                }
                f.render_widget(line, Rect::new(area.x, y, area.width, 1));
                y += 1;
            }
            skip = 0;
        }
    }
}
fn lines(e: &Entry, width: usize, p: Palette, selected: bool) -> Vec<Line<'static>> {
    let nested = !e.task.is_empty();
    let indent = if nested { "  ┊ " } else { "" };
    let width = width - indent.len().min(4) - 2;
    let mut out = vec![];
    let mut push = |prefix: &str, body: &str, style: Style| {
        for (n, text) in wrap(body, width).into_iter().enumerate() {
            let lead = if n == 0 { prefix } else { "  " };
            out.push(Line::from(vec![
                Span::styled(format!("{indent}{lead}"), style),
                Span::styled(text, style),
            ]));
        }
    };
    if let Some(t) = &e.tool {
        let color = if t.failed {
            p.bad
        } else if t.finished {
            p.good
        } else {
            p.accent
        };
        let status = if t.failed {
            "×"
        } else if t.finished {
            "✓"
        } else {
            "…"
        };
        let summary = t.args.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut label = format!("{status}  {}", clean(&t.name));
        if !t.expanded {
            label.push_str("  ");
            label.extend(
                summary
                    .chars()
                    .take(width.saturating_sub(label.chars().count())),
            );
        }
        let style = if selected { p.focus() } else { color };
        push(if t.expanded { "▾ " } else { "▸ " }, &label, style);
        if t.expanded {
            push("│ ", &t.args, p.muted);
            if !e.text.is_empty() {
                push("└ ", &e.text, if t.failed { p.bad } else { p.soft });
            }
        } else if !t.finished && !e.text.is_empty() {
            let tail = e.text.lines().next_back().unwrap_or_default();
            let tail = tail
                .chars()
                .rev()
                .take(width)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect::<String>();
            push("  ", &tail, p.muted);
        }
        return out;
    }
    match e.kind {
        Kind::User => {
            push("  ", "", p.normal);
            push("› ", &e.text, p.accent.bold());
            push("  ", "", p.normal)
        }
        Kind::Reasoning => push("┊ ", &e.text, p.muted.italic()),
        Kind::Error => push("! ", &e.text, p.bad),
        Kind::Info => push("· ", &e.text, p.muted),
        Kind::Text => {
            let mut fence = false;
            for raw in e.text.split('\n') {
                let text = raw.trim_start();
                if let Some(language) = text
                    .strip_prefix("```")
                    .or_else(|| text.strip_prefix("~~~"))
                {
                    push(if fence { "╰ " } else { "╭ " }, language.trim(), p.muted);
                    fence = !fence;
                } else if fence {
                    push("│ ", raw, p.code)
                } else if text.starts_with('#') && text.trim_start_matches('#').starts_with(' ') {
                    push("  ", text.trim_start_matches('#').trim(), p.accent.bold())
                } else if let Some(body) =
                    text.strip_prefix("- ").or_else(|| text.strip_prefix("* "))
                {
                    push("• ", body, p.normal)
                } else if let Some(body) = text.strip_prefix("> ") {
                    push("│ ", body, p.soft.italic())
                } else if let Some(body) =
                    text.strip_prefix("**").and_then(|s| s.strip_suffix("**"))
                {
                    push("  ", body, p.normal.bold())
                } else {
                    push("  ", raw, p.normal)
                }
            }
        }
        Kind::Tool => (),
    }
    out
}
