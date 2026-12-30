use crate::completer::{highlight_repl_line, ReplCompleter, SmartCandidate};
use crate::i18n::Lang;
use anyhow::Result;
use crossterm::cursor::{MoveToColumn, MoveUp};
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use crossterm::terminal::{self, disable_raw_mode, enable_raw_mode, Clear, ClearType};
use crossterm::QueueableCommand;
use std::io::{self, BufRead, IsTerminal, Write};

const MAX_VISIBLE_CANDIDATES: usize = 8;

#[derive(Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    Submitted(String),
    Interrupted,
    Eof,
}

#[derive(Debug, PartialEq, Eq)]
pub enum StepAction {
    Continue,
    ClearScreen,
    Bell,
    Submit(String),
    Interrupted,
    Eof,
}

#[derive(Clone, Debug)]
pub struct ActiveMenu {
    pub original_buf: String,
    pub original_cursor: usize,
    pub replace_start: usize,
    pub candidates: Vec<SmartCandidate>,
    pub selected: usize,
}

/// Pure, unit-testable interactive line editing + candidate switching state machine.
pub struct LineSession {
    pub buf: String,
    pub cursor: usize,
    pub menu: Option<ActiveMenu>,
    history_pos: Option<usize>,
    saved_draft: String,
}

impl Default for LineSession {
    fn default() -> Self {
        Self::new()
    }
}

impl LineSession {
    pub fn new() -> Self {
        Self {
            buf: String::new(),
            cursor: 0,
            menu: None,
            history_pos: None,
            saved_draft: String::new(),
        }
    }

    pub fn handle_key(
        &mut self,
        key: KeyEvent,
        completer: &ReplCompleter,
        history: &[String],
    ) -> StepAction {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);

        // Global Ctrl-C
        if ctrl && matches!(key.code, KeyCode::Char('c') | KeyCode::Char('C')) {
            if let Some(menu) = self.menu.take() {
                self.buf = menu.original_buf;
                self.cursor = menu.original_cursor;
                return StepAction::Continue;
            }
            return StepAction::Interrupted;
        }

        // Global Ctrl-L (clear terminal screen)
        if ctrl && matches!(key.code, KeyCode::Char('l') | KeyCode::Char('L')) {
            return StepAction::ClearScreen;
        }

        // --- Mode A: Interactive Candidate Switcher Menu is OPEN ---
        if self.menu.is_some() {
            match key.code {
                // Cycle NEXT candidate: Tab, Down, Ctrl-N
                KeyCode::Tab | KeyCode::Down => {
                    self.cycle_menu(1);
                    return StepAction::Continue;
                }
                KeyCode::Char('n') | KeyCode::Char('N') if ctrl => {
                    self.cycle_menu(1);
                    return StepAction::Continue;
                }

                // Cycle PREVIOUS candidate: Shift+Tab (BackTab), Up, Ctrl-P
                KeyCode::BackTab | KeyCode::Up => {
                    self.cycle_menu(-1);
                    return StepAction::Continue;
                }
                KeyCode::Char('p') | KeyCode::Char('P') if ctrl => {
                    self.cycle_menu(-1);
                    return StepAction::Continue;
                }

                // Confirm ("选定") highlighted candidate: Enter or Right-Arrow
                KeyCode::Enter | KeyCode::Right => {
                    self.confirm_menu_selection(false);
                    return StepAction::Continue;
                }

                // Space also confirms the highlighted candidate (without duplicating trailing space!)
                KeyCode::Char(' ') if !ctrl => {
                    self.confirm_menu_selection(true);
                    return StepAction::Continue;
                }

                // Cancel menu and restore text before Tab: Esc or Ctrl-G
                KeyCode::Esc => {
                    if let Some(menu) = self.menu.take() {
                        self.buf = menu.original_buf;
                        self.cursor = menu.original_cursor;
                    }
                    return StepAction::Continue;
                }
                KeyCode::Char('g') | KeyCode::Char('G') if ctrl => {
                    if let Some(menu) = self.menu.take() {
                        self.buf = menu.original_buf;
                        self.cursor = menu.original_cursor;
                    }
                    return StepAction::Continue;
                }

                // `/` on a directory candidate confirms and immediately drills into the subdirectory!
                KeyCode::Char('/') if !ctrl => {
                    let is_dir = self
                        .menu
                        .as_ref()
                        .map(|m| m.candidates[m.selected].continues_within_token)
                        .unwrap_or(false);
                    if is_dir {
                        self.confirm_menu_selection(false);
                        return self.trigger_tab_completion(completer);
                    }
                    self.menu = None;
                    self.insert_char('/');
                    return StepAction::Continue;
                }

                // Any other key: lock current preview (closing menu) and fall through to normal editing!
                _ => {
                    self.menu = None;
                }
            }
        }

        // --- Mode B: Standard Line Editing (Menu CLOSED) ---
        match key.code {
            KeyCode::Tab => self.trigger_tab_completion(completer),

            KeyCode::BackTab => {
                // Pressing Shift+Tab when menu is closed also opens menu starting from the last candidate
                let act = self.trigger_tab_completion(completer);
                if self.menu.is_some() {
                    self.cycle_menu(-1);
                }
                act
            }

            KeyCode::Enter => StepAction::Submit(self.buf.clone()),

            KeyCode::Char('d') | KeyCode::Char('D') if ctrl => {
                if self.buf.is_empty() {
                    StepAction::Eof
                } else {
                    self.delete_forward_char();
                    StepAction::Continue
                }
            }

            KeyCode::Char('a') | KeyCode::Char('A') if ctrl => {
                self.cursor = 0;
                StepAction::Continue
            }
            KeyCode::Home => {
                self.cursor = 0;
                StepAction::Continue
            }

            KeyCode::Char('e') | KeyCode::Char('E') if ctrl => {
                self.cursor = self.buf.len();
                StepAction::Continue
            }
            KeyCode::End => {
                self.cursor = self.buf.len();
                StepAction::Continue
            }

            KeyCode::Char('u') | KeyCode::Char('U') if ctrl => {
                self.buf.drain(..self.cursor);
                self.cursor = 0;
                StepAction::Continue
            }

            KeyCode::Char('k') | KeyCode::Char('K') if ctrl => {
                self.buf.truncate(self.cursor);
                StepAction::Continue
            }

            KeyCode::Char('w') | KeyCode::Char('W') if ctrl => {
                self.delete_prev_word();
                StepAction::Continue
            }

            KeyCode::Char('h') | KeyCode::Char('H') if ctrl => {
                self.delete_backward_char();
                StepAction::Continue
            }

            KeyCode::Backspace => {
                self.delete_backward_char();
                StepAction::Continue
            }

            KeyCode::Delete => {
                self.delete_forward_char();
                StepAction::Continue
            }

            KeyCode::Left => {
                self.move_left();
                StepAction::Continue
            }

            KeyCode::Right => {
                if self.cursor < self.buf.len() {
                    self.move_right();
                } else if let Some((_, Some(accept_tail))) =
                    completer.inline_hint(&self.buf, history)
                {
                    self.buf.push_str(&accept_tail);
                    self.cursor = self.buf.len();
                }
                StepAction::Continue
            }

            KeyCode::Up => {
                self.history_prev(history);
                StepAction::Continue
            }

            KeyCode::Down => {
                self.history_next(history);
                StepAction::Continue
            }

            KeyCode::Char(c) if !ctrl => {
                self.insert_char(c);
                StepAction::Continue
            }

            _ => StepAction::Continue,
        }
    }

    fn trigger_tab_completion(&mut self, completer: &ReplCompleter) -> StepAction {
        let (start, candidates) = completer.complete_input(&self.buf, self.cursor);
        if candidates.is_empty() {
            return StepAction::Bell;
        }

        // Single match -> apply immediately so the very next `<Tab>` advances to the next parameter!
        if candidates.len() == 1 {
            let rep = &candidates[0].replacement;
            self.buf.replace_range(start..self.cursor, rep);
            self.cursor = start + rep.len();
            return StepAction::Continue;
        }

        // Multiple matches -> open interactive switcher menu & preview candidate 0!
        let original_buf = self.buf.clone();
        let original_cursor = self.cursor;
        let first_rep = candidates[0].replacement.clone();
        self.buf.replace_range(start..self.cursor, &first_rep);
        self.cursor = start + first_rep.len();

        self.menu = Some(ActiveMenu {
            original_buf,
            original_cursor,
            replace_start: start,
            candidates,
            selected: 0,
        });
        StepAction::Continue
    }

    fn cycle_menu(&mut self, delta: isize) {
        let Some(menu) = &mut self.menu else {
            return;
        };
        let len = menu.candidates.len() as isize;
        menu.selected = (menu.selected as isize + delta).rem_euclid(len) as usize;
        let rep = &menu.candidates[menu.selected].replacement;
        self.buf.replace_range(menu.replace_start..self.cursor, rep);
        self.cursor = menu.replace_start + rep.len();
    }

    fn confirm_menu_selection(&mut self, confirmed_with_space: bool) {
        let Some(menu) = self.menu.take() else {
            return;
        };
        let cand = &menu.candidates[menu.selected];
        if confirmed_with_space && cand.continues_within_token {
            // If user pressed Space on a directory `"samples/`, close the quote + add space
            if self.buf.starts_with('"') || self.buf[menu.replace_start..self.cursor].starts_with('"')
            {
                self.buf.insert_str(self.cursor, "\" ");
                self.cursor += 2;
            } else {
                self.buf.insert(self.cursor, ' ');
                self.cursor += 1;
            }
        }
    }

    fn insert_char(&mut self, c: char) {
        self.buf.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    fn move_left(&mut self) {
        if self.cursor > 0 {
            let prev = self.buf[..self.cursor]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0);
            self.cursor = prev;
        }
    }

    fn move_right(&mut self) {
        if self.cursor < self.buf.len() {
            if let Some(ch) = self.buf[self.cursor..].chars().next() {
                self.cursor += ch.len_utf8();
            }
        }
    }

    fn delete_backward_char(&mut self) {
        if self.cursor > 0 {
            let prev = self.buf[..self.cursor]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0);
            self.buf.drain(prev..self.cursor);
            self.cursor = prev;
        }
    }

    fn delete_forward_char(&mut self) {
        if self.cursor < self.buf.len() {
            if let Some(ch) = self.buf[self.cursor..].chars().next() {
                self.buf.drain(self.cursor..self.cursor + ch.len_utf8());
            }
        }
    }

    fn delete_prev_word(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let before = &self.buf[..self.cursor];
        let trimmed_len = before.trim_end_matches(char::is_whitespace).len();
        let word_start = self.buf[..trimmed_len]
            .rmatch_indices(char::is_whitespace).next()
            .map(|(i, space)| i + space.len())
            .unwrap_or(0);
        self.buf.drain(word_start..self.cursor);
        self.cursor = word_start;
    }

    fn history_prev(&mut self, history: &[String]) {
        if history.is_empty() {
            return;
        }
        let next_idx = match self.history_pos {
            None => {
                self.saved_draft = self.buf.clone();
                history.len() - 1
            }
            Some(0) => 0,
            Some(i) => i - 1,
        };
        self.history_pos = Some(next_idx);
        self.buf = history[next_idx].clone();
        self.cursor = self.buf.len();
    }

    fn history_next(&mut self, history: &[String]) {
        let Some(cur) = self.history_pos else {
            return;
        };
        if cur + 1 < history.len() {
            self.history_pos = Some(cur + 1);
            self.buf = history[cur + 1].clone();
        } else {
            self.history_pos = None;
            self.buf = self.saved_draft.clone();
        }
        self.cursor = self.buf.len();
    }
}

struct RawModeGuard;

impl RawModeGuard {
    fn acquire() -> Result<Self> {
        enable_raw_mode()?;
        Ok(Self)
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
    }
}

/// Interactive terminal line editor with live popup candidate cycling and history.
#[derive(Default)]
pub struct SmartEditor {
    pub history: Vec<String>,
}

impl SmartEditor {
    pub fn new() -> Self {
        Self {
            history: Vec::new(),
        }
    }

    pub fn add_history(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.history.last().map(|s| s.as_str()) != Some(trimmed) {
            self.history.push(trimmed.to_string());
        }
    }

    pub fn readline(&mut self, prompt: &str, completer: &ReplCompleter) -> Result<ReadOutcome> {
        if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            print!("{prompt}");
            io::stdout().flush()?;
            let mut line = String::new();
            let n = io::stdin().lock().read_line(&mut line)?;
            if n == 0 {
                return Ok(ReadOutcome::Eof);
            }
            return Ok(ReadOutcome::Submitted(
                line.trim_end_matches(['\r', '\n']).to_string(),
            ));
        }

        let _guard = RawModeGuard::acquire()?;
        let mut stdout = io::stdout();
        let mut session = LineSession::new();
        let lang = completer.state.read().unwrap().lang;

        self.render_frame(&mut stdout, prompt, &session, completer, lang)?;

        loop {
            let ev = event::read()?;
            let Event::Key(key) = ev else {
                self.render_frame(&mut stdout, prompt, &session, completer, lang)?;
                continue;
            };
            if key.kind != KeyEventKind::Press && key.kind != KeyEventKind::Repeat {
                continue;
            }

            match session.handle_key(key, completer, &self.history) {
                StepAction::Continue => {
                    self.render_frame(&mut stdout, prompt, &session, completer, lang)?;
                }
                StepAction::Bell => {
                    write!(stdout, "\x07")?;
                    stdout.flush()?;
                }
                StepAction::ClearScreen => {
                    stdout.queue(Clear(ClearType::All))?;
                    stdout.queue(crossterm::cursor::MoveTo(0, 0))?;
                    self.render_frame(&mut stdout, prompt, &session, completer, lang)?;
                }
                StepAction::Submit(line) => {
                    session.menu = None;
                    self.render_frame(&mut stdout, prompt, &session, completer, lang)?;
                    write!(stdout, "\r\n")?;
                    stdout.flush()?;
                    self.add_history(&line);
                    return Ok(ReadOutcome::Submitted(line));
                }
                StepAction::Interrupted => {
                    session.menu = None;
                    self.render_frame(&mut stdout, prompt, &session, completer, lang)?;
                    write!(stdout, "^C\r\n")?;
                    stdout.flush()?;
                    return Ok(ReadOutcome::Interrupted);
                }
                StepAction::Eof => {
                    session.menu = None;
                    self.render_frame(&mut stdout, prompt, &session, completer, lang)?;
                    write!(stdout, "\r\n")?;
                    stdout.flush()?;
                    return Ok(ReadOutcome::Eof);
                }
            }
        }
    }

    fn render_frame(
        &self,
        stdout: &mut io::Stdout,
        prompt: &str,
        session: &LineSession,
        completer: &ReplCompleter,
        lang: Lang,
    ) -> Result<()> {
        let (term_cols_u16, _) = terminal::size().unwrap_or((100, 24));
        let max_cols = (term_cols_u16 as usize).saturating_sub(2).max(20);

        // Clear prompt line and any open dropdown menu lines below cursor!
        stdout.queue(MoveToColumn(0))?;
        stdout.queue(Clear(ClearType::FromCursorDown))?;

        let prompt_cols = display_width(prompt);
        let avail_line_cols = max_cols.saturating_sub(prompt_cols).max(8);
        let full_line_cols = display_width(&session.buf);
        let cursor_prefix_cols = display_width(&session.buf[..session.cursor]);

        let cursor_col = if full_line_cols <= avail_line_cols {
            let highlighted = highlight_repl_line(&session.buf);
            write!(stdout, "\x1b[1;32m{prompt}\x1b[0m{highlighted}")?;

            // Render dim ghost hint only when menu is closed and cursor is at EOL
            if session.menu.is_none() && session.cursor == session.buf.len() {
                let used_cols = prompt_cols + full_line_cols;
                if used_cols + 4 < max_cols {
                    if let Some((hint_str, _)) = completer.inline_hint(&session.buf, &self.history)
                    {
                        let clipped = truncate_to_width(&hint_str, max_cols - used_cols);
                        write!(stdout, "\x1b[90m{clipped}\x1b[0m")?;
                    }
                }
            }
            prompt_cols + cursor_prefix_cols
        } else {
            // Horizontal viewport window so long lines never wrap and break MoveUp math!
            let scroll_cols = cursor_prefix_cols.saturating_sub(avail_line_cols.saturating_sub(4));
            let (vis_slice, actual_skipped) = slice_from_width(&session.buf, scroll_cols);
            let clipped_vis = truncate_to_width(vis_slice, avail_line_cols);
            let highlighted = highlight_repl_line(&clipped_vis);
            write!(stdout, "\x1b[1;32m{prompt}\x1b[0m{highlighted}")?;
            prompt_cols + cursor_prefix_cols.saturating_sub(actual_skipped)
        };

        // Render interactive candidate popup menu below the input row!
        let mut drawn_lines: u16 = 0;
        if let Some(menu) = &session.menu {
            let total = menu.candidates.len();
            let header = match lang {
                Lang::Zh => format!(
                    "  [候选 {}/{}] Tab/↑↓: 切换候选  |  Enter/→/空格: 选定(选定后再按Tab继续向后补全)  |  Esc: 取消",
                    menu.selected + 1,
                    total
                ),
                Lang::En => format!(
                    "  [Match {}/{}] Tab/↑↓: Switch  |  Enter/→/Space: Confirm (then Tab for next arg)  |  Esc: Cancel",
                    menu.selected + 1,
                    total
                ),
            };
            let clipped_hdr = truncate_to_width(&header, max_cols);
            write!(stdout, "\r\n\x1b[36m{clipped_hdr}\x1b[0m")?;
            drawn_lines += 1;

            let win_size = total.min(MAX_VISIBLE_CANDIDATES);
            let win_start = if menu.selected < win_size / 2 {
                0
            } else if menu.selected + (win_size - win_size / 2) >= total {
                total.saturating_sub(win_size)
            } else {
                menu.selected - win_size / 2
            };

            for idx in win_start..(win_start + win_size) {
                let cand = &menu.candidates[idx];
                let is_sel = idx == menu.selected;
                let prefix = if is_sel { "  ▶ " } else { "    " };
                let row_plain = format!("{prefix}{}", cand.display);
                let clipped_row = truncate_to_width(&row_plain, max_cols);
                if is_sel {
                    write!(stdout, "\r\n\x1b[7;1;36m{clipped_row}\x1b[0m")?;
                } else if let Some((left, right)) = clipped_row.split_once('—') {
                    write!(stdout, "\r\n{left}\x1b[90m—{right}\x1b[0m")?;
                } else {
                    write!(stdout, "\r\n{clipped_row}")?;
                }
                drawn_lines += 1;
            }
        }

        // Move cursor back up to the input prompt row and place on exact character column!
        if drawn_lines > 0 {
            stdout.queue(MoveUp(drawn_lines))?;
        }
        stdout.queue(MoveToColumn(cursor_col.min(max_cols) as u16))?;
        stdout.flush()?;
        Ok(())
    }
}

fn slice_from_width(s: &str, skip_cols: usize) -> (&str, usize) {
    let mut skipped = 0;
    for (idx, ch) in s.char_indices() {
        if skipped >= skip_cols {
            return (&s[idx..], skipped);
        }
        skipped += char_width(ch);
    }
    ("", skipped)
}

/// Computes terminal column display width (CJK wide characters = 2 columns, ASCII = 1 column).
pub fn display_width(s: &str) -> usize {
    s.chars().map(char_width).sum()
}

pub fn truncate_to_width(s: &str, max_cols: usize) -> String {
    let mut cols = 0;
    let mut out = String::new();
    for ch in s.chars() {
        let w = char_width(ch);
        if cols + w > max_cols {
            break;
        }
        cols += w;
        out.push(ch);
    }
    out
}

fn char_width(c: char) -> usize {
    let u = c as u32;
    if u < 0x20 || (0x7F..0xA0).contains(&u) {
        0
    } else if (0x1100..=0x115F).contains(&u)
        || (0x2E80..=0x303E).contains(&u)
        || (0x3040..=0xA4CF).contains(&u)
        || (0xAC00..=0xD7A3).contains(&u)
        || (0xF900..=0xFAFF).contains(&u)
        || (0xFE10..=0xFE6F).contains(&u)
        || (0xFF00..=0xFF60).contains(&u)
        || (0xFFE0..=0xFFE6).contains(&u)
        || (0x20000..=0x2FFFD).contains(&u)
    {
        2
    } else {
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::completer::CompletionState;
    use crate::repl::ReplEngine;
    use std::sync::{Arc, RwLock};

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn interactive_menu_cycling_selection_and_forward_tab_chaining() {
        let mut engine = ReplEngine::with_lang(Lang::Zh);
        engine
            .execute_line("load 'synthetic 'b", &mut Vec::new())
            .unwrap();

        let state = Arc::new(RwLock::new(CompletionState::default()));
        state.write().unwrap().sync_from_snapshot(
            engine.lang,
            engine.active_context,
            &engine.contexts,
        );
        let completer = ReplCompleter::new(Arc::clone(&state));
        let history = Vec::new();
        let mut session = LineSession::new();

        // 1. User types 'd' -> multiple commands start with 'd' (`diff`, `duplicates`, `dumpseg`, `describe`, `dumptype`, `dumpobj`)
        session.handle_key(key(KeyCode::Char('d')), &completer, &history);
        assert_eq!(session.buf, "d");
        assert!(session.menu.is_none());

        // 2. Press `<Tab>` -> opens menu at candidate [0] (`discover `)
        session.handle_key(key(KeyCode::Tab), &completer, &history);
        assert!(session.menu.is_some());
        assert_eq!(session.menu.as_ref().unwrap().selected, 0);
        assert_eq!(session.buf, "discover ");

        // 3. Press `<Tab>` repeatedly (or Down/BackTab) to cycle through candidates!
        session.handle_key(key(KeyCode::Tab), &completer, &history); // 1: diff
        assert_eq!(session.buf, "diff ");
        session.handle_key(key(KeyCode::Tab), &completer, &history); // 2: duplicates
        assert_eq!(session.buf, "duplicates ");
        session.handle_key(key(KeyCode::Tab), &completer, &history); // 3: dumpseg
        assert_eq!(session.buf, "dumpseg ");
        session.handle_key(key(KeyCode::BackTab), &completer, &history); // back to 2: duplicates
        assert_eq!(session.buf, "duplicates ");
        session.handle_key(key(KeyCode::Down), &completer, &history); // 3: dumpseg
        assert_eq!(session.buf, "dumpseg ");

        // 4. Press `<Enter>` to CONFIRM ("选定") `dumpseg ` — must NOT submit yet, just closes menu!
        let act = session.handle_key(key(KeyCode::Enter), &completer, &history);
        assert_eq!(act, StepAction::Continue);
        assert!(session.menu.is_none());
        assert_eq!(session.buf, "dumpseg ");

        // 5. Now press `<Tab>` AFTER confirming `dumpseg ` -> immediately completes NEXT argument (Segment/Object addresses)!
        session.handle_key(key(KeyCode::Tab), &completer, &history);
        assert!(session.menu.is_some());
        assert_eq!(session.buf, "dumpseg 0x10000000 ");

        // Switch to 3rd address candidate (`0x10000500` leaked shell) and confirm with Space (no double space!)
        session.handle_key(key(KeyCode::Tab), &completer, &history);
        session.handle_key(key(KeyCode::Tab), &completer, &history);
        assert_eq!(session.buf, "dumpseg 0x10000500 ");
        session.handle_key(key(KeyCode::Char(' ')), &completer, &history);
        assert!(session.menu.is_none());
        assert_eq!(session.buf, "dumpseg 0x10000500 ");

        // 6. Press `<Tab>` AGAIN -> immediately completes Arg 2 (`byte_len`: `32`, `64`, `128`...)!
        session.handle_key(key(KeyCode::Tab), &completer, &history);
        assert!(session.menu.is_some());
        assert_eq!(session.buf, "dumpseg 0x10000500 32 ");
        session.handle_key(key(KeyCode::Tab), &completer, &history); // cycle to `64 `
        assert_eq!(session.buf, "dumpseg 0x10000500 64 ");
        session.handle_key(key(KeyCode::Right), &completer, &history); // confirm `64 ` with Right-Arrow!
        assert!(session.menu.is_none());

        // 7. Press `<Enter>` when menu is closed -> SUBMITS the full command!
        let final_act = session.handle_key(key(KeyCode::Enter), &completer, &history);
        assert_eq!(
            final_act,
            StepAction::Submit("dumpseg 0x10000500 64 ".to_string())
        );
    }

    #[test]
    fn esc_cancels_menu_and_restores_original_text() {
        let state = Arc::new(RwLock::new(CompletionState::default()));
        let completer = ReplCompleter::new(state);
        let mut session = LineSession::new();

        session.handle_key(key(KeyCode::Char('s')), &completer, &[]);
        session.handle_key(key(KeyCode::Tab), &completer, &[]);
        assert_eq!(session.buf, "summary ");
        assert!(session.menu.is_some());

        session.handle_key(key(KeyCode::Esc), &completer, &[]);
        assert!(session.menu.is_none());
        assert_eq!(session.buf, "s");
    }
}

#[test]
fn ctrl_w_preserves_unicode_boundary() {
    for prefix in ["甲　","甲\u{a0}","a "] {
        let mut line = LineSession::new();
        line.buf = format!("{prefix}乙");
        line.cursor = line.buf.len();
        line.delete_prev_word();
        assert_eq!(line.buf,prefix);
        assert_eq!(line.cursor,prefix.len());
    }
}
