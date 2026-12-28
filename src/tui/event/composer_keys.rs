//! The keys that reach the add-task composer's fields from anywhere in the
//! form. They are held with Ctrl or Alt because plain keys type text there.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::KeysConfig;
use crate::tui::authoring::AddTaskStep;

use super::key_remap::UNBIND;

/// Command name in `tui.keys`, field, and the default key held with Ctrl.
const FIELDS: [(&str, AddTaskStep, char); 6] = [
    ("composer-project", AddTaskStep::Project, 'p'),
    ("composer-status", AddTaskStep::Status, 't'),
    ("composer-priority", AddTaskStep::Priority, 'r'),
    ("composer-labels", AddTaskStep::Labels, 'l'),
    ("composer-schedule", AddTaskStep::Schedule, 'o'),
    ("composer-epic", AddTaskStep::Epic, 'y'),
];

/// Ctrl keys with a fixed meaning in the composer: quit, create more, create
/// with AI, create, paste an image, and the external editor prefix.
const RESERVED: [char; 6] = ['c', 'g', 'n', 's', 'v', 'x'];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct HeldKey {
    modifier: KeyModifiers,
    ch: char,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Binding {
    key: HeldKey,
    field: AddTaskStep,
    configured: bool,
}

/// The composer field keys in effect: the defaults, changed by `tui.keys`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ComposerKeys {
    bindings: Vec<Binding>,
}

impl Default for ComposerKeys {
    fn default() -> Self {
        Self {
            bindings: FIELDS
                .iter()
                .map(|(_, field, ch)| Binding {
                    key: HeldKey {
                        modifier: KeyModifiers::CONTROL,
                        ch: *ch,
                    },
                    field: *field,
                    configured: false,
                })
                .collect(),
        }
    }
}

impl ComposerKeys {
    /// Applies the composer entries of `tui.keys`, describing ignored ones in
    /// `problems`.
    pub(super) fn from_config(keys: &KeysConfig, problems: &mut Vec<String>) -> Self {
        let mut composer = Self::default();
        for entry in &keys.entries {
            if is_composer_entry(&entry.key, &entry.command)
                && let Err(reason) = composer.apply(&entry.key, &entry.command)
            {
                problems.push(format!("`{}`: {reason}", entry.key));
            }
        }
        composer
    }

    fn apply(&mut self, key: &str, command: &str) -> Result<(), String> {
        let key = parse_held_key(key)?;
        let field = if command == UNBIND {
            None
        } else {
            Some(
                field_named(command)
                    .ok_or_else(|| format!("{command} cannot use a Ctrl or Alt key"))?,
            )
        };
        if field.is_some()
            && self
                .bindings
                .iter()
                .any(|binding| binding.configured && binding.key == key)
        {
            return Err("another entry has the same key".to_string());
        }
        // Configured keys stay, so the order of the entries does not matter.
        self.bindings
            .retain(|binding| binding.configured || binding.key != key);
        if let Some(field) = field {
            self.bindings.push(Binding {
                key,
                field,
                configured: true,
            });
        }
        Ok(())
    }

    /// The field this key press reaches.
    pub(crate) fn field(&self, key: KeyEvent) -> Option<AddTaskStep> {
        self.bindings
            .iter()
            .find(|binding| {
                key.code == KeyCode::Char(binding.key.ch)
                    && key.modifiers.contains(binding.key.modifier)
            })
            .map(|binding| binding.field)
    }

    /// The key to show beside a field, such as `^P` or `Alt-s`.
    pub(crate) fn label(&self, field: AddTaskStep) -> Option<String> {
        self.bindings
            .iter()
            .filter(|binding| binding.field == field)
            .min_by_key(|binding| !binding.configured)
            .map(|binding| {
                if binding.key.modifier == KeyModifiers::ALT {
                    format!("Alt-{}", binding.key.ch)
                } else {
                    format!("^{}", binding.key.ch.to_ascii_uppercase())
                }
            })
    }
}

/// Whether an entry is for the composer rather than the list and detail.
pub(super) fn is_composer_entry(key: &str, command: &str) -> bool {
    split_modifier(key).is_some() || field_named(command).is_some()
}

fn field_named(command: &str) -> Option<AddTaskStep> {
    FIELDS
        .iter()
        .find(|(name, _, _)| *name == command)
        .map(|(_, field, _)| *field)
}

fn split_modifier(key: &str) -> Option<(KeyModifiers, &str)> {
    let key = key.trim();
    let (modifier, rest) = key.split_once(['-', '+'])?;
    match modifier.to_ascii_lowercase().as_str() {
        "ctrl" => Some((KeyModifiers::CONTROL, rest)),
        "alt" => Some((KeyModifiers::ALT, rest)),
        _ => None,
    }
}

fn parse_held_key(key: &str) -> Result<HeldKey, String> {
    let expected =
        || "composer keys are Ctrl or Alt with one character, such as ctrl-o".to_string();
    let (modifier, rest) = split_modifier(key).ok_or_else(expected)?;
    let mut chars = rest.chars();
    let (Some(ch), None) = (chars.next(), chars.next()) else {
        return Err(expected());
    };
    if modifier == KeyModifiers::ALT {
        return Ok(HeldKey { modifier, ch });
    }
    // Terminals do not tell Ctrl-P from Ctrl-p.
    let ch = ch.to_ascii_lowercase();
    if RESERVED.contains(&ch) {
        return Err(format!("the composer always uses Ctrl-{ch}"));
    }
    Ok(HeldKey { modifier, ch })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::KeyEntry;

    fn composer(entries: &[(&str, &str)]) -> (ComposerKeys, Vec<String>) {
        let keys = KeysConfig {
            entries: entries
                .iter()
                .map(|(key, command)| KeyEntry {
                    key: key.to_string(),
                    command: command.to_string(),
                })
                .collect(),
            problems: Vec::new(),
        };
        // Through the catalog, so list and detail parsing sees them too.
        let catalog = super::super::CommandCatalog::new(&keys, Vec::new());
        (
            catalog.composer_keys().clone(),
            catalog.key_problems().to_vec(),
        )
    }

    fn ctrl(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL)
    }

    fn alt(ch: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(ch), KeyModifiers::ALT)
    }

    #[test]
    fn a_binding_takes_the_key_and_leaves_the_commands_other_keys() {
        let (keys, problems) =
            composer(&[("Alt-s", "composer-schedule"), ("ctrl+P", "composer-epic")]);

        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(keys.field(alt('s')), Some(AddTaskStep::Schedule));
        assert_eq!(keys.field(ctrl('o')), Some(AddTaskStep::Schedule));
        assert_eq!(keys.label(AddTaskStep::Schedule).as_deref(), Some("Alt-s"));
        assert_eq!(keys.field(ctrl('p')), Some(AddTaskStep::Epic));
        assert_eq!(keys.label(AddTaskStep::Epic).as_deref(), Some("^P"));
        assert_eq!(keys.label(AddTaskStep::Project), None);
        assert_eq!(keys.field(KeyEvent::from(KeyCode::Char('s'))), None);
    }

    #[test]
    fn none_frees_a_key_in_either_order() {
        let unbind = ("ctrl-l", "none");
        let bind = ("ctrl-l", "composer-schedule");
        let (keys, _) = composer(&[unbind]);
        assert_eq!(keys.field(ctrl('l')), None);
        assert_eq!(keys.label(AddTaskStep::Labels), None);

        for entries in [[unbind, bind], [bind, unbind]] {
            let (keys, problems) = composer(&entries);
            assert!(problems.is_empty(), "{problems:?}");
            assert_eq!(keys.field(ctrl('l')), Some(AddTaskStep::Schedule));
        }
    }

    #[test]
    fn ignored_entries_are_reported_once_and_change_nothing() {
        for (key, command) in [
            ("ctrl-s", "composer-epic"),
            ("ctrl-x ctrl-e", "composer-epic"),
            ("ctrl-enter", "composer-epic"),
            ("e", "composer-epic"),
            ("ctrl-p", "quit"),
            ("ctrl-p", "no-such-command"),
        ] {
            let (keys, problems) = composer(&[(key, command)]);
            assert_eq!(problems.len(), 1, "{key}: {problems:?}");
            assert_eq!(keys, ComposerKeys::default(), "{key}: {command}");
        }

        let (keys, problems) =
            composer(&[("ctrl-o", "composer-epic"), ("Ctrl-O", "composer-labels")]);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(keys.field(ctrl('o')), Some(AddTaskStep::Epic));
    }
}
