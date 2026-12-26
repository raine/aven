//! Applies `desktop.keys` over the default keys.
use aven_host::config::{KeyEntry, KeysConfig};

use super::{Key, Keymap, symbol};
use crate::actions::fixed_key_bindings;

const UNBIND: &str = "none";

struct Entry {
    /// The key as the config writes it.
    text: String,
    key: Key,
    /// Index into the commands, or `None` to unbind.
    command: Option<usize>,
}

impl Key {
    /// Whether one key is the other or starts it, so both cannot be typed.
    fn overlaps(&self, other: &Self) -> bool {
        self.0.starts_with(&other.0) || other.0.starts_with(&self.0)
    }

    /// Whether a key of the system or the window is part of this one.
    fn is_fixed(&self) -> bool {
        fixed_key_bindings().iter().any(|binding| {
            let mut fixed = binding.keystrokes().iter().map(|key| key.inner().clone());
            binding.predicate().is_none() && fixed.any(|fixed| self.0.contains(&symbol(fixed)))
        })
    }
}

impl Keymap {
    /// The default keys with the user's entries applied. Entries that cannot
    /// apply are left out and listed in `problems`.
    pub fn from_config(config: &KeysConfig) -> Self {
        let mut keymap = Self::default();
        let mut problems = config.problems.clone();
        let mut unbound = Vec::new();
        let mut bound = Vec::<Entry>::new();
        for entry in &config.entries {
            match keymap.read(entry) {
                Err(reason) => problems.push(format!("`{}`: {reason}", entry.key)),
                Ok(None) => {}
                Ok(Some(entry)) if entry.command.is_none() => unbound.push(entry.key),
                Ok(Some(entry)) if bound.iter().any(|other| other.key == entry.key) => {
                    problems.push(format!("`{}`: another entry has the same key", entry.text));
                }
                Ok(Some(entry)) => bound.push(entry),
            }
        }
        let (bound, shorter): (Vec<_>, Vec<_>) = bound
            .iter()
            .map(|entry| {
                let mut others = bound.iter().filter(|other| other.key != entry.key);
                let longer = others.find(|other| other.key.0.starts_with(&entry.key.0));
                (entry, longer)
            })
            .partition(|(_, longer)| longer.is_none());
        for (entry, longer) in shorter {
            let longer = longer.map_or("", |longer| &longer.text);
            problems.push(format!(
                "`{}`: another entry, `{longer}`, starts with this key",
                entry.text
            ));
        }

        for command in &mut keymap.commands {
            command.keys.retain(|key| {
                let gone = unbound.iter().any(|unbound| key.0.starts_with(&unbound.0));
                !gone && !bound.iter().any(|(entry, _)| key.overlaps(&entry.key))
            });
        }
        // In front of the defaults, as the first key is the one shown.
        for (entry, _) in bound.iter().rev() {
            if let Some(command) = entry.command {
                keymap.commands[command].keys.insert(0, entry.key.clone());
            }
        }
        keymap.problems = problems;
        keymap
    }

    /// Reads an entry, or `None` for one that is meant for another system.
    fn read(&self, entry: &KeyEntry) -> Result<Option<Entry>, String> {
        let key = Key::parse(&entry.key).ok_or("this is not a key")?;
        if cfg!(target_os = "linux") && key.0.iter().any(|stroke| stroke.modifiers.platform) {
            return Ok(None);
        }
        if key.is_fixed() {
            return Err("this key cannot be changed".to_string());
        }
        let command = if entry.command == UNBIND {
            None
        } else {
            let mut commands = self.commands.iter();
            let index = commands.position(|command| command.name == entry.command);
            Some(index.ok_or_else(|| format!("there is no command named {}", entry.command))?)
        };
        Ok(Some(Entry {
            text: entry.key.clone(),
            key,
            command,
        }))
    }
}
