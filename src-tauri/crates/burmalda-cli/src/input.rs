use super::*;

impl App {
    pub fn paste(&mut self, text: &str) {
        if let Some(r) = self.ui.chats.requests.items.front_mut() {
            if !r.approval() {
                r.cursor = r.options().len();
                r.custom.insert(text)
            }
        } else if let Some(m) = &mut self.ui.menu {
            if let Some((field, _)) = &mut m.form {
                field.insert(text)
            } else if let Some(field) = &mut m.filter {
                field.insert(text);
                m.index = 0
            }
        } else if self.ui.login.is_none() {
            self.ui.edit().draft.edit.insert(text);
            self.ui.completion = 0;
            self.ui.hide_completion = false;
        }
    }
    fn request_key(&mut self, key: KeyEvent) {
        let r = self.ui.chats.requests.items.front_mut().unwrap();
        let id = s(&r.body, "requestId").to_string();
        let e = self.engine.clone();
        let cancel = key.code == K::Esc || key == KeyEvent::new(K::Char('c'), M::CONTROL);
        if !cancel {
            match key.code {
                K::Down | K::Tab => {
                    r.cursor = menu::cycle(r.cursor, 1, r.len());
                    return;
                }
                K::Up | K::BackTab => {
                    r.cursor = menu::cycle(r.cursor, -1, r.len());
                    return;
                }
                K::Char(' ')
                    if !r.approval()
                        && r.cursor < r.options().len()
                        && r.question()["multiple"] == true =>
                {
                    r.toggle();
                    return;
                }
                K::Enter if key.modifiers.is_empty() => (),
                _ => {
                    if !r.approval() && r.cursor == r.options().len() {
                        r.custom.key(key);
                        if r.custom.text.chars().count() > 1000 {
                            r.custom = Editor::new(r.custom.text.chars().take(1000).collect());
                        }
                    }
                    return;
                }
            }
        }
        if r.approval() {
            let decision = match (cancel, r.cursor) {
                (false, 0) => Decision::Allow,
                (false, 1) => Decision::Always,
                _ => Decision::Deny,
            };
            self.spawn(false, async move {
                e.approve_command(id, decision).await?;
                Ok(Update::Done)
            });
        } else {
            if !cancel && r.custom.text.chars().count() > 1000 {
                self.ui.notice = "Ответ длиннее 1000 символов".into();
                return;
            }
            let answers = if cancel {
                None
            } else if let Some(answers) = r.advance() {
                Some(answers)
            } else {
                return;
            };
            self.spawn(false, async move {
                e.answer_question(id, answers).await?;
                Ok(Update::Done)
            });
        }
        self.ui.chats.requests.items.pop_front();
    }
    fn menu_key(&mut self, key: KeyEvent) {
        let m = self.ui.menu.as_mut().unwrap();
        if key.code == K::Esc {
            self.ui.menu = None;
            return;
        }
        if let Some((edit, op)) = &mut m.form {
            if key.code == K::Enter && key.modifiers.is_empty() {
                if edit.text.trim().is_empty() {
                    return;
                }
                let op = op.clone();
                let text = edit.text.clone();
                self.action(op, text)
            } else {
                edit.key(key);
            }
            return;
        }
        match key.code {
            K::Left if m.picker => m.step(-1),
            K::Right if m.picker => m.step(1),
            K::Up | K::BackTab => m.step(-1),
            K::Down | K::Tab => m.step(1),
            K::Enter => {
                if let Some(op) = m.selected() {
                    self.action(op, String::new())
                } else if m.rows.is_empty() {
                    self.ui.menu = None
                }
            }
            K::Home => {
                m.index = 0;
                m.scroll = 0
            }
            K::End => {
                m.index = m.visible().len().saturating_sub(1);
                m.scroll = usize::MAX
            }
            _ => {
                if let Some(filter) = &mut m.filter
                    && filter.key(key)
                {
                    m.index = 0;
                }
            }
        }
    }
    pub fn key(&mut self, key: KeyEvent) {
        let code = key.code;
        self.ui.dragging = false;
        self.ui.mouse_rows.clear();
        let ctrl = key.modifiers.contains(M::CONTROL);
        self.ui.notice.clear();
        if ctrl && code == K::Char('q') {
            self.ui.exit = true;
            return;
        }
        if code == K::PageUp || code == K::PageDown {
            let page = self.ui.page.max(1) as isize;
            self.ui.scroll(if code == K::PageUp { -page } else { page });
            return;
        }
        if ctrl && code == K::Char('c') {
            let now = Instant::now();
            if self
                .last_interrupt
                .replace(now)
                .is_some_and(|t| t.elapsed() < Duration::from_millis(900))
            {
                self.ui.exit = true;
                return;
            }
            if let Some(req) = self.ui.chats.requests.items.front() {
                let e = self.engine.clone();
                let run = s(&req.body, "runId").to_owned();
                self.spawn(false, async move {
                    e.cancel_run(run).await?;
                    Ok(Update::Done)
                });
                return;
            }
            if self.ui.menu.take().is_some() || self.cancel() {
                return;
            }
            if self.ui.chat().draft.edit.text.is_empty() {
                self.ui.exit = true
            } else {
                self.ui.edit().draft.edit = Editor::default()
            }
            return;
        }
        self.last_interrupt = None;
        if !self.ui.chats.requests.items.is_empty() {
            self.request_key(key);
            return;
        }
        if self.ui.login.is_some() {
            match code {
                K::Esc => {
                    self.cancel();
                }
                K::Char('c' | 'C' | 'с' | 'С') if !ctrl => {
                    let e = self.engine.clone();
                    self.spawn(false, async move {
                        let message = match e.copy_oauth_link().await {
                            Ok(()) => "Ссылка скопирована. Откройте её на этом компьютере.".into(),
                            Err(err) => err.to_string(),
                        };
                        Ok(Update::LoginStatus(message))
                    });
                }
                K::Enter => {
                    let e = self.engine.clone();
                    self.spawn(false, async move {
                        e.reopen_oauth().await?;
                        Ok(Update::Done)
                    })
                }
                _ => (),
            }
            return;
        }
        if self.ui.menu.is_some() {
            self.menu_key(key);
            return;
        }
        if code == K::Esc {
            if !self.ui.choices().is_empty() {
                self.ui.hide_completion = true
            } else if !self.cancel() {
                self.ui.edit().selected = None
            }
            return;
        }
        if code == K::F(1) || code == K::Char('?') && self.ui.chat().draft.edit.text.is_empty() {
            self.slash("help", "");
            return;
        }
        if ctrl && code == K::Char('p') {
            self.list();
            let mut m = menu::palette(self.ui.chat(), false);
            m.live_sessions = true;
            jobs::sessions(&self.ui.sessions, &mut m);
            self.ui.menu = Some(m);
            return;
        }
        if ctrl && code == K::Char('n') {
            self.action(Action::New, String::new());
            return;
        }
        if code == K::F(6) || code == K::Enter && self.ui.voice.is_some() {
            if self.ui.voice.is_some() && self.ui.chat().draft.edit.text.trim() == "/voice" {
                self.ui.edit().draft.edit = Editor::default();
            }
            self.voice();
            return;
        }
        if let K::F(n @ 2..=4) = code {
            if n == 2 {
                self.ui.edit().toggle_tool()
            } else {
                self.ui.edit().select_tool(n == 3)
            }
            self.ui.focus_tool = true;
            return;
        }
        if code == K::End && self.ui.chat().top.is_some() {
            self.ui.edit().top = None;
            self.ui.edit().unread = false;
            return;
        }
        if matches!(code, K::Up | K::Down | K::Tab | K::Enter) && key.modifiers.is_empty() {
            let choices = self.ui.choices();
            if !choices.is_empty() {
                if matches!(code, K::Up | K::Down) {
                    self.ui.completion = menu::cycle(
                        self.ui.completion,
                        if code == K::Up { -1 } else { 1 },
                        choices.len(),
                    );
                    return;
                }
                let value = &choices[self.ui.completion.min(choices.len() - 1)].0;
                let exact = self.ui.chat().draft.edit.text == format!("/{value}");
                if code == K::Tab || !exact {
                    self.ui.edit().draft.edit.complete(value);
                    self.ui.completion = 0;
                    return;
                }
            }
        }
        if code == K::Enter && key.modifiers.is_empty() {
            self.submit();
            self.ui.completion = 0;
            return;
        }
        if self.ui.edit().draft.edit.key(key) {
            self.ui.completion = 0;
            self.ui.hide_completion = false;
        }
    }
}
