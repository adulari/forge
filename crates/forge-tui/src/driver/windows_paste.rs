//! Legacy Windows consoles can deliver clipboard text as a burst of ordinary key
//! events rather than Event::Paste. Coalesce multiline bursts before any Enter
//! reaches the composer. Bracketed paste remains authoritative when available.
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use std::{collections::VecDeque, io, time::Duration};

const BURST_GAP: Duration = Duration::from_millis(20);

#[derive(Default)]
pub(super) struct Input {
    pending: VecDeque<Event>,
}

fn text_key(event: &Event) -> Option<char> {
    let Event::Key(key) = event else {
        return None;
    };
    if key.kind != KeyEventKind::Press
        || !(key.modifiers - KeyModifiers::SHIFT).is_empty()
    {
        return None;
    }
    match key.code {
        KeyCode::Char(c) if !c.is_control() => Some(c),
        KeyCode::Enter if key.modifiers.is_empty() => Some('\n'),
        KeyCode::Tab if key.modifiers.is_empty() => Some('\t'),
        _ => None,
    }
}

fn multiline(events: &[Event]) -> Option<String> {
    let text: String = events.iter().filter_map(text_key).collect();
    // A solitary Enter must always remain an explicit submit.
    (text.contains('\n') && text.chars().count() > 1).then_some(text)
}

impl Input {
    pub(super) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(super) fn next(&mut self) -> io::Result<Option<Event>> {
        if let Some(event) = self.pending.pop_front() {
            return Ok(Some(event));
        }
        if !event::poll(Duration::ZERO)? {
            return Ok(None);
        }
        let first = event::read()?;
        if text_key(&first).is_none() {
            return Ok(Some(first));
        }
        let mut burst = vec![first];
        let mut boundary = None;
        while event::poll(BURST_GAP)? {
            let next = event::read()?;
            if text_key(&next).is_some() {
                burst.push(next);
            } else if matches!(&next, Event::Key(k) if k.kind == KeyEventKind::Release && matches!(k.code, KeyCode::Char(_) | KeyCode::Enter | KeyCode::Tab) && (k.modifiers - KeyModifiers::SHIFT).is_empty()) {
                // Native console paste may include matching key-up records.
                burst.push(next);
            } else {
                boundary = Some(next);
                break;
            }
        }
        if let Some(text) = multiline(&burst) {
            self.pending.extend(boundary);
            return Ok(Some(Event::Paste(text)));
        }
        self.pending.extend(burst);
        self.pending.extend(boundary);
        Ok(self.pending.pop_front())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crossterm::event::KeyEvent;

    fn keys(text: &str) -> Vec<Event> {
        text.chars()
            .map(|c| Event::Key(KeyEvent::new(
                match c {
                    '\n' => KeyCode::Enter,
                    '\t' => KeyCode::Tab,
                    c => KeyCode::Char(c),
                },
                KeyModifiers::NONE,
            )))
            .collect()
    }

    #[test]
    fn multiline_paste_preserves_blank_lines_unicode_and_trailing_newline() {
        let text = "primera\n\nsegunda ñ\n\tfinal\n";
        assert_eq!(multiline(&keys(text)).as_deref(), Some(text));
    }

    #[test]
    fn standalone_enter_and_plain_typing_are_not_paste() {
        assert_eq!(multiline(&keys("\n")), None);
        assert_eq!(multiline(&keys("hello")), None);
    }

    #[test]
    fn key_release_does_not_duplicate_text() {
        let mut events = keys("a\nb");
        events.insert(1, Event::Key(KeyEvent::new_with_kind(
            KeyCode::Char('a'), KeyModifiers::NONE, KeyEventKind::Release,
        )));
        assert_eq!(multiline(&events).as_deref(), Some("a\nb"));
    }
}
