use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::dialog::dialog_hint_line;
use crate::tui::theme::Theme;

pub(crate) const REMINDER_HINT_HEADLINE: &str =
    "Reminders can't appear: notifications are off for Aven";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ReminderHintView {
    NotAsked { retry_note: bool },
    Asking { frame: &'static str },
    Denied,
}

fn denied_guidance_sentence() -> String {
    let mut chars = crate::notification::DENIED_GUIDANCE.chars();
    match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    }
}

fn wrap_words(text: &str, max_width: usize) -> Vec<String> {
    if max_width == 0 {
        return vec![text.to_string()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_width = 0usize;
    for word in text.split_whitespace() {
        let word_width = word.width();
        if current.is_empty() {
            current.push_str(word);
            current_width = word_width;
        } else if current_width + 1 + word_width <= max_width {
            current.push(' ');
            current.push_str(word);
            current_width += 1 + word_width;
        } else {
            lines.push(current);
            current = word.to_string();
            current_width = word_width;
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

fn banner_lines(theme: &Theme, banner: &ReminderHintView, width: u16) -> Vec<Line<'static>> {
    let fill = theme.bg_panel;
    let accent = match banner {
        ReminderHintView::NotAsked { .. } | ReminderHintView::Denied => theme.warning,
        ReminderHintView::Asking { .. } => theme.info,
    };
    let stripe = Span::styled("▌", Style::new().fg(accent).bg(fill));
    let pad = Span::styled(" ", Style::new().bg(fill));
    let indent = Span::styled("   ", Style::new().bg(fill));
    let headline_style = Style::new()
        .fg(theme.fg)
        .bg(fill)
        .add_modifier(Modifier::BOLD);
    let body_style = theme.muted().bg(fill);

    // Reserve 5 columns for `"▌ ! "` + 1 trailing space.
    let content_width = usize::from(width.saturating_sub(5)).max(1);

    let (marker, headline) = match *banner {
        ReminderHintView::Asking { frame } => {
            (frame, "Choose Allow when macOS asks about notifications")
        }
        ReminderHintView::NotAsked { .. } | ReminderHintView::Denied => {
            ("!", REMINDER_HINT_HEADLINE)
        }
    };

    let mut lines = Vec::new();
    for (index, segment) in wrap_words(headline, content_width).into_iter().enumerate() {
        let prefix = if index == 0 { marker } else { " " };
        lines.push(Line::from(vec![
            stripe.clone(),
            pad.clone(),
            Span::styled(prefix.to_string(), Style::new().fg(accent).bg(fill)),
            pad.clone(),
            Span::styled(segment, headline_style),
        ]));
    }

    match *banner {
        ReminderHintView::NotAsked { retry_note } => {
            let mut action_spans = vec![stripe, indent];
            if retry_note {
                action_spans.push(Span::styled("No answer came.  ", body_style));
                action_spans.extend(
                    dialog_hint_line(theme, &[("Ctrl+N", "try again"), ("Esc", "dismiss")]).spans,
                );
            } else {
                action_spans.extend(
                    dialog_hint_line(
                        theme,
                        &[("Ctrl+N", "allow notifications"), ("Esc", "dismiss")],
                    )
                    .spans,
                );
            }
            lines.push(Line::from(action_spans));
        }
        ReminderHintView::Asking { .. } => {
            let mut action_spans = vec![stripe, indent];
            action_spans.extend(dialog_hint_line(theme, &[("Esc", "hide")]).spans);
            lines.push(Line::from(action_spans));
        }
        ReminderHintView::Denied => {
            let guidance = denied_guidance_sentence();
            let hints = dialog_hint_line(theme, &[("Esc", "dismiss")]);
            let hints_width = hints.width() + 2;
            let wrapped = wrap_words(&guidance, content_width);
            let last_index = wrapped.len().saturating_sub(1);
            let mut hints_inline = false;
            for (index, segment) in wrapped.into_iter().enumerate() {
                let mut spans = vec![stripe.clone(), indent.clone()];
                spans.push(Span::styled(segment.clone(), body_style));
                if index == last_index && segment.width() + hints_width <= content_width {
                    spans.push(Span::styled("  ", body_style));
                    spans.extend(hints.spans.clone());
                    hints_inline = true;
                }
                lines.push(Line::from(spans));
            }
            if !hints_inline {
                let mut action_spans = vec![stripe, indent];
                action_spans.extend(hints.spans);
                lines.push(Line::from(action_spans));
            }
        }
    }
    lines
}

pub(crate) fn reminder_hint_height(banner: Option<&ReminderHintView>, width: u16) -> u16 {
    let Some(banner) = banner else {
        return 0;
    };
    banner_lines(&Theme::dark(), banner, width).len() as u16
}

pub(super) fn render_reminder_hint(
    frame: &mut Frame,
    theme: &Theme,
    banner: &ReminderHintView,
    area: Rect,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let lines = banner_lines(theme, banner, area.width);
    frame.render_widget(Clear, area);
    frame.render_widget(
        Paragraph::new(lines).style(Style::new().fg(theme.fg).bg(theme.bg_panel)),
        area,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn rendered_rows(banner: &ReminderHintView, width: u16) -> Vec<String> {
        let height = reminder_hint_height(Some(banner), width);
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal
            .draw(|frame| {
                render_reminder_hint(frame, &Theme::dark(), banner, frame.area());
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn rendered_text(banner: &ReminderHintView, width: u16) -> String {
        rendered_rows(banner, width)
            .into_iter()
            .map(|row| row.trim_start_matches('▌').trim().to_string())
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn not_asked_banner_shows_headline_and_actions_at_narrow_width() {
        let text = rendered_text(&ReminderHintView::NotAsked { retry_note: false }, 70);
        assert!(text.contains(REMINDER_HINT_HEADLINE));
        assert!(text.contains("Ctrl+N allow notifications"));
        assert!(text.contains("Esc dismiss"));
    }

    #[test]
    fn denied_banner_wraps_settings_guidance_cleanly_at_narrow_and_wide_widths() {
        for width in [70, 100] {
            let text = rendered_text(&ReminderHintView::Denied, width);
            assert!(
                text.contains(REMINDER_HINT_HEADLINE),
                "width {width}: {text}"
            );
            assert!(
                text.contains("System Settings > Notifications > Aven"),
                "width {width}: {text}"
            );
            assert!(text.contains("Esc dismiss"), "width {width}: {text}");
        }
    }

    #[test]
    fn asking_banner_shows_spinner_and_hide_hint() {
        let text = rendered_text(&ReminderHintView::Asking { frame: "⠋" }, 70);
        assert!(text.contains("⠋"));
        assert!(text.contains("Choose Allow"));
        assert!(text.contains("Esc hide"));
    }
}
