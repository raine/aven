//! Applies `tui.keys` over the default keys of the built-in commands, and
//! rewrites hints written with default keys to the keys in effect.

use crossterm::event::KeyCode;

use crate::config::KeysConfig;

use super::command_catalog::{
    CommandCatalog, RoutingDomain, RuntimeCustomCommand, RuntimeKeySequence, binding_active,
    focus_policy_compatible, parse_key_sequence,
};
use super::composer_keys::{ComposerKeys, is_composer_entry};
use super::{BuiltInCommand, COMMANDS, CommandContext, shortcut_label};

pub(super) const UNBIND: &str = "none";

/// The keys in effect for one built-in command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BuiltInKeys {
    list: Vec<RuntimeKeySequence>,
    detail: Vec<RuntimeKeySequence>,
}

impl BuiltInKeys {
    fn defaults(spec: &BuiltInCommand) -> Self {
        let keys = |context| {
            spec.default_keys(context)
                .iter()
                .map(|key| RuntimeKeySequence {
                    codes: key.codes.to_vec(),
                    label: key.label.to_string(),
                    configured: false,
                })
                .collect()
        };
        Self {
            list: keys(CommandContext::Normal),
            detail: keys(CommandContext::Detail),
        }
    }

    pub(super) fn get(&self, context: CommandContext) -> &[RuntimeKeySequence] {
        match context {
            CommandContext::Normal => &self.list,
            CommandContext::Detail => &self.detail,
        }
    }

    fn get_mut(&mut self, context: CommandContext) -> &mut Vec<RuntimeKeySequence> {
        match context {
            CommandContext::Normal => &mut self.list,
            CommandContext::Detail => &mut self.detail,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RemappedKeys {
    /// Parallel to `COMMANDS`.
    pub(super) commands: Vec<BuiltInKeys>,
    pub(super) composer: ComposerKeys,
    /// Sequences set to `none`.
    pub(super) unbound: Vec<Vec<KeyCode>>,
    /// Ignored entries, one line each.
    pub(super) problems: Vec<String>,
}

struct Entry {
    label: String,
    codes: Vec<KeyCode>,
    /// Index into `COMMANDS`, or `None` to unbind.
    command: Option<usize>,
}

pub(super) fn remap_built_in_keys(
    keys: &KeysConfig,
    custom: &[RuntimeCustomCommand],
) -> RemappedKeys {
    let mut problems = keys.problems.clone();
    let composer = ComposerKeys::from_config(keys, &mut problems);
    let mut entries = Vec::<Entry>::new();
    for entry in &keys.entries {
        if is_composer_entry(&entry.key, &entry.command) {
            continue;
        }
        match parse_entry(&entry.key, &entry.command) {
            Err(reason) => problems.push(format!("`{}`: {reason}", entry.key)),
            // An unbound key can be bound again, so only two bindings conflict.
            Ok(parsed)
                if parsed.command.is_some()
                    && entries
                        .iter()
                        .any(|other| other.command.is_some() && other.codes == parsed.codes) =>
            {
                problems.push(format!("`{}`: another entry has the same key", entry.key));
            }
            Ok(parsed) => entries.push(parsed),
        }
    }
    entries.retain(|entry| {
        let owner = custom_owner(entry, custom);
        if let Some(owner) = owner {
            problems.push(format!(
                "`{}`: the custom command {owner} uses this key",
                entry.label
            ));
        }
        owner.is_none()
    });
    // Unbinding a prefix clears the way for a binding under it, and the reverse,
    // so only two bindings can conflict.
    let bindings = entries
        .iter()
        .filter(|entry| entry.command.is_some())
        .map(|entry| (entry.codes.clone(), entry.label.clone()))
        .collect::<Vec<_>>();
    entries.retain(|entry| {
        let longer = bindings.iter().find(|(codes, _)| {
            entry.command.is_some()
                && codes.len() > entry.codes.len()
                && codes.starts_with(&entry.codes)
        });
        if let Some((_, longer)) = longer {
            problems.push(format!(
                "`{}`: another entry, `{longer}`, starts with this key",
                entry.label
            ));
        }
        longer.is_none()
    });

    let mut commands = COMMANDS
        .iter()
        .map(BuiltInKeys::defaults)
        .collect::<Vec<_>>();
    let mut unbound = Vec::new();
    for entry in entries {
        match entry.command {
            Some(index) => bind(&mut commands, index, &entry),
            // Configured keys stay, so the order of the entries does not matter.
            None => {
                for command in &mut commands {
                    for context in [CommandContext::Normal, CommandContext::Detail] {
                        command
                            .get_mut(context)
                            .retain(|key| key.configured || !key.codes.starts_with(&entry.codes));
                    }
                }
                unbound.push(entry.codes);
            }
        }
    }
    RemappedKeys {
        commands,
        composer,
        unbound,
        problems,
    }
}

fn parse_entry(key: &str, command: &str) -> Result<Entry, String> {
    let codes = parse_key_sequence(key)?;
    let command = if command == UNBIND {
        None
    } else {
        let index = COMMANDS.iter().position(|spec| spec.name == command);
        Some(index.ok_or_else(
            || match COMMANDS.iter().find(|spec| spec.aliases.contains(&command)) {
                Some(spec) => format!("{command} is an alias; use {}", spec.name),
                None => format!("there is no built-in command named {command}"),
            },
        )?)
    };
    Ok(Entry {
        label: shortcut_label(&codes),
        codes,
        command,
    })
}

/// The custom command that already uses this key where the entry would apply.
fn custom_owner<'a>(entry: &Entry, custom: &'a [RuntimeCustomCommand]) -> Option<&'a str> {
    let spec = &COMMANDS[entry.command?];
    [CommandContext::Normal, CommandContext::Detail]
        .into_iter()
        .filter(|context| spec.is_available(*context))
        .find_map(|context| {
            custom.iter().find(|command| {
                command
                    .keys(context)
                    .iter()
                    .any(|key| overlaps(&key.codes, &entry.codes))
            })
        })
        .map(RuntimeCustomCommand::name)
}

/// Gives the key to the command wherever it is available, taking it from the
/// default bindings that could answer the same key press.
fn bind(commands: &mut [BuiltInKeys], index: usize, entry: &Entry) {
    let spec = &COMMANDS[index];
    for context in [CommandContext::Normal, CommandContext::Detail] {
        if !spec.is_available(context) {
            continue;
        }
        for (other, keys) in COMMANDS.iter().zip(commands.iter_mut()) {
            if RoutingDomain::ALL.into_iter().any(|domain| {
                domain.command_context() == context && active(spec, domain) && active(other, domain)
            }) {
                keys.get_mut(context)
                    .retain(|key| key.configured || !overlaps(&key.codes, &entry.codes));
            }
        }
        commands[index].get_mut(context).push(RuntimeKeySequence {
            codes: entry.codes.clone(),
            label: entry.label.clone(),
            configured: true,
        });
    }
}

/// Whether one sequence is the other or starts it, so both cannot be typed.
fn overlaps(left: &[KeyCode], right: &[KeyCode]) -> bool {
    left.starts_with(right) || right.starts_with(left)
}

fn active(spec: &BuiltInCommand, domain: RoutingDomain) -> bool {
    spec.is_available(domain.command_context())
        && focus_policy_compatible(spec.detail_focus(), domain, None)
}

impl CommandCatalog {
    /// Translates one key of a hint, written as the default key, to the key in
    /// effect in `domain`. Returns `None` when nothing answers to it anymore.
    ///
    /// The text may be a command's key, a prefix that opens a group of
    /// commands, or a key the screen handles itself.
    pub(crate) fn key_hint(&self, domain: RoutingDomain, default: &str) -> Option<String> {
        self.key_hints(domain, default, false).into_iter().next()
    }

    /// The keys to show for `default`: every key of its command when `all` is
    /// set, otherwise at most one.
    fn key_hints(&self, domain: RoutingDomain, default: &str, all: bool) -> Vec<String> {
        if default == "Pg" {
            let paging = [KeyCode::PageUp, KeyCode::PageDown];
            return if paging
                .iter()
                .any(|code| self.reassigns(domain, None, &[*code]))
            {
                Vec::new()
            } else {
                vec![default.to_string()]
            };
        }
        let codes = match default {
            "←" => vec![KeyCode::Left],
            "→" => vec![KeyCode::Right],
            _ => match parse_key_sequence(default) {
                Ok(codes) => codes,
                Err(_) => return vec![default.to_string()],
            },
        };
        let context = domain.command_context();
        let owner = COMMANDS.iter().position(|spec| {
            active(spec, domain)
                && spec
                    .default_keys(context)
                    .iter()
                    .any(|key| key.codes == codes)
        });
        if let Some(command) = owner.and_then(|index| self.command(index)) {
            let keys = command.keys(context);
            let bound = keys.iter().any(|key| key.codes == codes);
            let configured = keys.iter().filter(|key| key.configured);
            if all && configured.clone().next().is_some() {
                return bound
                    .then(|| default.to_string())
                    .into_iter()
                    .chain(configured.map(|key| key.label.clone()))
                    .collect();
            }
            return if bound && configured.count() == 0 {
                vec![default.to_string()]
            } else {
                command
                    .preferred_key(context)
                    .map(str::to_string)
                    .into_iter()
                    .collect()
            };
        }
        let opens_group = |keys: &[KeyCode]| keys.len() > codes.len() && keys.starts_with(&codes);
        let available = if COMMANDS.iter().any(|spec| {
            active(spec, domain)
                && spec
                    .default_keys(context)
                    .iter()
                    .any(|key| opens_group(key.codes))
        }) {
            self.commands(context).iter().any(|command| {
                binding_active(command, domain, None)
                    && command
                        .keys(context)
                        .iter()
                        .any(|key| opens_group(&key.codes))
            })
        } else {
            !self.reassigns(domain, None, &codes)
        };
        available.then(|| default.to_string()).into_iter().collect()
    }

    /// Translates a hint that lists default keys, such as `s/e p` or `j/k Pg`,
    /// with its label. Keys that no longer do anything are dropped, along with
    /// their part of a label that has one part per key.
    pub(crate) fn hint(
        &self,
        domain: RoutingDomain,
        keys: &str,
        label: &str,
    ) -> Option<(String, String)> {
        self.hint_with(domain, keys, label, false)
    }

    /// Like [`Self::hint`], with every key of each command.
    pub(crate) fn full_hint(
        &self,
        domain: RoutingDomain,
        keys: &str,
        label: &str,
    ) -> Option<(String, String)> {
        self.hint_with(domain, keys, label, true)
    }

    fn hint_with(
        &self,
        domain: RoutingDomain,
        keys: &str,
        label: &str,
        all: bool,
    ) -> Option<(String, String)> {
        let parts = keys.split('/').map(str::trim).collect::<Vec<_>>();
        let translated = parts
            .iter()
            .map(|part| self.hint_part(domain, part, all))
            .collect::<Vec<_>>();
        let separator = |text: &str| if text.contains(" / ") { " / " } else { "/" };
        let labels = label.split('/').map(str::trim).collect::<Vec<_>>();
        let label = if labels.len() == parts.len() {
            let kept = labels
                .iter()
                .zip(&translated)
                .filter(|(_, keys)| !keys.is_empty())
                .map(|(label, _)| *label)
                .collect::<Vec<_>>()
                .join(separator(label));
            // The first part carries the words the others share, as in
            // `set status / done`.
            match labels[0].rsplit_once(' ') {
                Some((shared, _)) if translated[0].is_empty() => format!("{shared} {kept}"),
                _ => kept,
            }
        } else {
            label.to_string()
        };
        let mut shown = Vec::new();
        for key in translated.into_iter().flatten() {
            if !shown.contains(&key) {
                shown.push(key);
            }
        }
        (!shown.is_empty()).then(|| (shown.join(separator(keys)), label))
    }

    fn hint_part(&self, domain: RoutingDomain, part: &str, all: bool) -> Vec<String> {
        if parse_key_sequence(part).is_ok() {
            return self.key_hints(domain, part, all);
        }
        let words = part
            .split_whitespace()
            .filter_map(|word| self.key_hint(domain, word))
            .collect::<Vec<_>>();
        if words.is_empty() {
            Vec::new()
        } else {
            vec![words.join(" ")]
        }
    }

    /// `key label` hints joined with ` · `, for messages.
    pub(crate) fn hint_text(&self, domain: RoutingDomain, hints: &[(&str, &str)]) -> String {
        hints
            .iter()
            .filter_map(|(keys, label)| self.hint(domain, keys, label))
            .map(|(keys, label)| format!("{keys} {label}"))
            .collect::<Vec<_>>()
            .join(" · ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{CustomTuiCommandConfig, KeyEntry};
    use crate::tui::event::{Action, CatalogShortcutLookup, CommandHandler};
    use crate::tui::store::TaskQuery;

    fn keys(entries: &[(&str, &str)]) -> KeysConfig {
        KeysConfig {
            entries: entries
                .iter()
                .map(|(key, command)| KeyEntry {
                    key: key.to_string(),
                    command: command.to_string(),
                })
                .collect(),
            problems: Vec::new(),
        }
    }

    fn catalog(entries: &[(&str, &str)]) -> CommandCatalog {
        CommandCatalog::new(&keys(entries), Vec::new())
    }

    fn custom(list: &[&str], detail: &[&str]) -> CustomTuiCommandConfig {
        CustomTuiCommandConfig {
            name: "dispatch".to_string(),
            aliases: vec![],
            description: "dispatch".to_string(),
            program: "dispatch".into(),
            cwd: None,
            env: Default::default(),
            timeout_seconds: None,
            args: vec![],
            keys: list.iter().map(|key| key.to_string()).collect(),
            detail_keys: Some(detail.iter().map(|key| key.to_string()).collect()),
            target: crate::config::CustomTuiCommandTarget::None,
            execution: Default::default(),
            on_success: Default::default(),
        }
    }

    fn lookup(catalog: &CommandCatalog, domain: RoutingDomain, key: &str) -> CatalogShortcutLookup {
        catalog.resolve_shortcut_in_domain(domain, &parse_key_sequence(key).unwrap())
    }

    fn found(action: Action) -> CatalogShortcutLookup {
        CatalogShortcutLookup::Found(CommandHandler::BuiltIn(action))
    }

    const LIST: RoutingDomain = RoutingDomain::Normal;
    const DETAIL: RoutingDomain = RoutingDomain::DetailParent;
    const ATTACHMENT: RoutingDomain = RoutingDomain::DetailAttachment;

    #[test]
    fn no_entries_leave_every_default_key_and_label() {
        let catalog = CommandCatalog::default();
        assert!(catalog.key_problems().is_empty());
        for (index, spec) in COMMANDS.iter().enumerate() {
            for context in [CommandContext::Normal, CommandContext::Detail] {
                let labels = catalog
                    .command(index)
                    .unwrap()
                    .keys(context)
                    .iter()
                    .map(|key| key.label.as_str())
                    .collect::<Vec<_>>();
                let defaults = spec
                    .default_keys(context)
                    .iter()
                    .map(|key| key.label)
                    .collect::<Vec<_>>();
                assert_eq!(labels, defaults, "{}", spec.name);
            }
        }
    }

    #[test]
    fn binding_a_key_adds_it_and_takes_it_from_its_default_command() {
        let catalog = catalog(&[("x", "status-done"), ("X", "status-done")]);
        let done = found(Action::SetStatus(crate::choices::TaskStatus::Done));
        for domain in [LIST, DETAIL] {
            for key in ["x", "X", "d", "t d"] {
                assert_eq!(lookup(&catalog, domain, key), done, "{key}");
            }
            assert_eq!(
                lookup(&catalog, domain, "t x"),
                found(Action::SetStatus(crate::choices::TaskStatus::Canceled))
            );
        }
        assert!(catalog.key_problems().is_empty());
    }

    #[test]
    fn a_key_replaces_default_sequences_and_a_sequence_replaces_a_default_key() {
        let single = catalog(&[("g", "first")]);
        assert_eq!(lookup(&single, LIST, "g"), found(Action::First));
        assert_eq!(lookup(&single, LIST, "g a"), CatalogShortcutLookup::Missing);

        let sequence = catalog(&[("d j", "view-queue")]);
        assert_eq!(lookup(&sequence, LIST, "d"), CatalogShortcutLookup::Prefix);
        assert_eq!(
            lookup(&sequence, LIST, "d j"),
            found(Action::ShowView(TaskQuery::Queue))
        );
        // The command is list-only, so detail keeps the key.
        assert_eq!(
            lookup(&sequence, DETAIL, "d"),
            found(Action::SetStatus(crate::choices::TaskStatus::Done))
        );
    }

    #[test]
    fn none_unbinds_the_sequence_and_the_ones_it_starts_everywhere() {
        let catalog = catalog(&[("g", "none"), ("t r p", "none"), ("s", "none")]);
        for domain in [LIST, DETAIL] {
            assert_eq!(
                lookup(&catalog, domain, "g"),
                CatalogShortcutLookup::Missing
            );
            assert_eq!(
                lookup(&catalog, domain, "s"),
                CatalogShortcutLookup::Missing
            );
            assert_eq!(
                lookup(&catalog, domain, "t r p"),
                CatalogShortcutLookup::Missing
            );
            assert_eq!(
                lookup(&catalog, domain, "t r"),
                CatalogShortcutLookup::Prefix
            );
        }
        assert_eq!(
            lookup(&catalog, ATTACHMENT, "s"),
            CatalogShortcutLookup::Missing
        );
    }

    /// Every key sequence in effect that starts with `prefix`, with its command.
    fn keys_under(
        catalog: &CommandCatalog,
        context: CommandContext,
        prefix: &str,
    ) -> Vec<(String, String)> {
        let prefix = parse_key_sequence(prefix).unwrap();
        catalog
            .commands(context)
            .into_iter()
            .flat_map(|command| {
                command
                    .keys(context)
                    .iter()
                    .filter(|key| key.codes.starts_with(&prefix))
                    .map(|key| (key.label.clone(), command.name().to_string()))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn an_unbound_prefix_keeps_only_the_bindings_under_it_in_either_order() {
        let unbind = ("g", "none");
        let bind = ("g j", "scope-project");
        for entries in [[unbind, bind], [bind, unbind]] {
            let catalog = catalog(&entries);
            assert!(
                catalog.key_problems().is_empty(),
                "{:?}",
                catalog.key_problems()
            );
            assert_eq!(
                keys_under(&catalog, CommandContext::Normal, "g"),
                [("g j".to_string(), "scope-project".to_string())]
            );
            assert!(keys_under(&catalog, CommandContext::Detail, "g").is_empty());
            assert_eq!(
                lookup(&catalog, LIST, "g j"),
                found(Action::BeginScopeProject)
            );
        }
    }

    #[test]
    fn a_key_is_unbound_and_bound_again_in_either_order() {
        let (unbind, bind) = (("Enter", "none"), ("return", "search"));
        for entries in [[unbind, bind], [bind, unbind]] {
            let catalog = catalog(&entries);
            assert!(
                catalog.key_problems().is_empty(),
                "{:?}",
                catalog.key_problems()
            );
            assert_eq!(lookup(&catalog, LIST, "Enter"), found(Action::BeginSearch));
        }

        let catalog = catalog(&[("Enter", "search"), unbind, ("return", "quit")]);
        let problems = catalog.key_problems();
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("`return`: another entry has the same key"));
        assert_eq!(lookup(&catalog, LIST, "Enter"), found(Action::BeginSearch));
    }

    #[test]
    fn an_unbound_prefix_alone_leaves_no_key_under_it() {
        let catalog = catalog(&[("g", "none")]);
        assert!(catalog.key_problems().is_empty());
        for context in [CommandContext::Normal, CommandContext::Detail] {
            assert!(keys_under(&catalog, context, "g").is_empty());
        }
        assert_eq!(catalog.key_hint(LIST, "g"), None);
    }

    #[test]
    fn a_bound_key_and_an_unbound_sequence_under_it_do_not_conflict() {
        for entries in [
            [("g", "first"), ("g p", "none")],
            [("g p", "none"), ("g", "first")],
        ] {
            let catalog = catalog(&entries);
            assert!(catalog.key_problems().is_empty());
            assert_eq!(lookup(&catalog, LIST, "g"), found(Action::First));
        }
    }

    #[test]
    fn the_shorter_of_two_overlapping_bindings_is_reported_and_ignored() {
        let short = ("g", "first");
        let long = ("g j", "scope-project");
        for entries in [[short, long], [long, short]] {
            let catalog = catalog(&entries);
            let problems = catalog.key_problems();
            assert_eq!(problems.len(), 1, "{problems:?}");
            assert!(problems[0].starts_with("`g`: another entry, `g j`"));
            assert_eq!(
                lookup(&catalog, LIST, "g j"),
                found(Action::BeginScopeProject)
            );
            // The ignored entry clears nothing.
            assert_eq!(
                lookup(&catalog, LIST, "g p"),
                lookup(&CommandCatalog::default(), LIST, "g p")
            );
        }
    }

    #[test]
    fn custom_commands_keep_their_keys_under_an_unbound_prefix() {
        for entries in [
            &[("g", "none")][..],
            &[("g", "none"), ("g j", "scope-project")],
        ] {
            let catalog = CommandCatalog::new(&keys(entries), vec![custom(&["g z"], &["g z"])]);
            assert!(catalog.key_problems().is_empty());
            for domain in [LIST, DETAIL] {
                assert_eq!(
                    lookup(&catalog, domain, "g z"),
                    CatalogShortcutLookup::Found(CommandHandler::Custom(0))
                );
                assert_eq!(catalog.key_hint(domain, "g").as_deref(), Some("g"));
            }
            assert_eq!(
                keys_under(&catalog, CommandContext::Normal, "g").len(),
                entries.len()
            );
        }
    }

    #[test]
    fn detail_focus_decides_which_defaults_lose_a_key() {
        let catalog = catalog(&[("x", "attachment-save")]);
        assert_eq!(
            lookup(&catalog, ATTACHMENT, "x"),
            found(Action::SaveAttachment)
        );
        assert_eq!(
            lookup(&catalog, ATTACHMENT, "s"),
            found(Action::SaveAttachment)
        );
        for domain in [LIST, DETAIL] {
            assert_eq!(
                lookup(&catalog, domain, "x"),
                found(Action::SetStatus(crate::choices::TaskStatus::Canceled))
            );
        }
        assert!(!catalog.reassigns(DETAIL, None, &[KeyCode::Char('x')]));
        assert!(catalog.reassigns(ATTACHMENT, None, &[KeyCode::Char('x')]));
    }

    #[test]
    fn keyless_commands_take_a_key_where_they_are_available() {
        let catalog = catalog(&[("T", "theme"), ("A", "triage")]);
        for domain in [LIST, DETAIL] {
            assert_eq!(
                lookup(&catalog, domain, "T"),
                found(Action::ChooseAppearance)
            );
        }
        assert_eq!(lookup(&catalog, LIST, "A"), found(Action::BeginTriage));
        assert_eq!(
            lookup(&catalog, DETAIL, "A"),
            CatalogShortcutLookup::Missing
        );
    }

    #[test]
    fn bad_entries_are_reported_and_leave_the_others() {
        let catalog = catalog(&[
            ("g x", "scope-projekt"),
            ("C-x", "quit"),
            ("Esc", "quit"),
            ("b", "gist"),
            ("g j", "scope-project"),
            ("g  j", "quit"),
            ("z", "quit"),
            ("z a", "help"),
        ]);
        assert_eq!(
            lookup(&catalog, LIST, "g j"),
            found(Action::BeginScopeProject)
        );
        assert_eq!(lookup(&catalog, LIST, "z a"), found(Action::ToggleHelp));
        assert_eq!(lookup(&catalog, LIST, "z"), CatalogShortcutLookup::Prefix);
        let problems = catalog.key_problems();
        assert_eq!(problems.len(), 6, "{problems:?}");
        assert!(problems.iter().any(|line| line.contains("use create-gist")));
        assert!(problems.iter().any(|line| line.contains("`z a`, starts")));
    }

    #[test]
    fn a_custom_command_keeps_its_key_against_an_entry() {
        let list = CommandCatalog::new(
            &keys(&[
                ("z", "quit"),
                ("z d x", "help"),
                ("D", "add-note"),
                ("Q", "quit"),
            ]),
            vec![custom(&["z d"], &["D"])],
        );
        assert_eq!(list.key_problems().len(), 3, "{:?}", list.key_problems());
        assert_eq!(
            lookup(&list, LIST, "z d"),
            CatalogShortcutLookup::Found(CommandHandler::Custom(0))
        );
        assert_eq!(lookup(&list, LIST, "Q"), found(Action::Quit));

        // A list-only command does not meet a custom key used in detail.
        let detail = CommandCatalog::new(&keys(&[("D", "quit")]), vec![custom(&[], &["D"])]);
        assert!(detail.key_problems().is_empty());
    }

    #[test]
    fn hints_follow_the_keys_in_effect() {
        let catalog = catalog(&[
            ("g j", "scope-project"),
            ("s", "none"),
            ("d", "none"),
            ("t d", "none"),
            ("x", "none"),
            ("t x", "none"),
            ("n", "none"),
            ("J", "move-down"),
            ("q", "none"),
            ("v", "none"),
            ("Space", "refresh"),
        ]);
        let hint = |domain, keys: &str, label: &str| catalog.hint(domain, keys, label);
        let shown = |keys: &str, label: &str| Some((keys.to_string(), label.to_string()));

        assert_eq!(catalog.key_hint(LIST, "g p").as_deref(), Some("g j"));
        assert_eq!(
            hint(DETAIL, "s/e p", "status/priority"),
            shown("t s/e p", "status/priority")
        );
        assert_eq!(hint(DETAIL, "d/x", "done/cancel"), None);
        assert_eq!(hint(DETAIL, "s/d", "status/done"), shown("t s", "status"));
        assert_eq!(hint(LIST, "j/k", "move"), shown("J/k", "move"));
        // Detail scrolling is not a command, so it keeps its key.
        assert_eq!(hint(DETAIL, "j/k Pg", "scroll"), shown("j/k Pg", "scroll"));
        assert_eq!(hint(DETAIL, "q", "close"), None);
        assert_eq!(hint(LIST, "g/v/f/o", "menus"), shown("g/f/o", "menus"));
        assert_eq!(catalog.key_hint(LIST, "r").as_deref(), Some("Space"));
        assert_eq!(catalog.key_hint(LIST, "Space"), None);
        assert_eq!(catalog.key_hint(LIST, "?").as_deref(), Some("?"));
    }

    #[test]
    fn paging_hints_go_away_with_the_paging_keys() {
        let catalog = catalog(&[("PageDown", "status-done"), ("PageUp", "none")]);
        assert_eq!(
            catalog.hint(DETAIL, "j/k Pg", "scroll"),
            Some(("j/k".to_string(), "scroll".to_string()))
        );
    }

    #[test]
    fn a_shortened_label_keeps_the_words_its_parts_share() {
        let catalog = catalog(&[("s", "none"), ("t s", "none")]);
        assert_eq!(
            catalog.hint(DETAIL, "s / t d", "set focused task status / done"),
            Some(("t d".to_string(), "set focused task done".to_string()))
        );
    }
}
