use std::collections::HashSet;

use gpui::{Focusable, KeyContext, KeyDownEvent, PlatformInput, TestAppContext};

use aven_host::config::{KeyEntry, KeysConfig};

use super::*;
use crate::adapter::{Detail, Reply, ReplyBody, TaskRow};
use crate::board::tests::{BoardWindow, snapshot};
use crate::dialogs::HELP;

fn contexts(names: &[&str]) -> Vec<KeyContext> {
    let context = |name: &&str| KeyContext::parse(name).unwrap();
    names.iter().map(context).collect()
}

/// The action the keys run in these contexts. Fails on keys that also start a
/// sequence, which would wait for the next key.
fn runs(keys: &str, places: &[&str], cx: &App) -> Vec<Box<dyn Action>> {
    let strokes: Vec<Keystroke> = keys
        .split(' ')
        .map(|stroke| Keystroke::parse_with_os(stroke, OS).unwrap())
        .collect();
    let keymap = cx.key_bindings();
    let (bindings, pending) = keymap
        .borrow()
        .bindings_for_input(&strokes, &contexts(places));
    assert!(!pending, "{keys} also starts a sequence");
    let actions = bindings.iter();
    actions
        .map(|binding| binding.action().boxed_clone())
        .collect()
}

#[gpui::test]
fn shortcuts_run_beside_the_letters_they_repeat(cx: &mut TestAppContext) {
    let check = |shortcut: &str, letters: &str, action: &dyn Action, cx: &App| {
        for keys in [shortcut, letters] {
            let ran = runs(keys, &["Aven"], cx);
            assert_eq!(ran.len(), 1, "{keys}");
            assert!(ran[0].partial_eq(action), "{keys} ran {}", ran[0].name());
        }
    };
    cx.update(|cx| {
        Keymap::default().install(cx);
        check(secondary!("f"), "/", &OpenSearch, cx);
        check(secondary!("p"), "g p", &PickProject, cx);
        check(secondary!("shift-p"), "e j", &ChangeProject, cx);
        check(secondary!("d"), "d", &MarkDone, cx);
        check(
            by_platform!("cmd-backspace", "delete"),
            "t shift-d",
            &DeleteTask,
            cx,
        );
        check(secondary!("b"), "g b", &ToggleSidebar, cx);
        check(secondary!("i"), "g d", &ToggleDetails, cx);
        check(secondary!("r"), "shift-s", &SyncNow, cx);
        check(by_platform!("e t", "f2"), "e t", &EditTitle, cx);
        check(by_platform!("?", "f1"), "shift-/", &OpenHelp, cx);
        check(
            secondary!("shift-f"),
            secondary!("shift-f"),
            &PickFilter,
            cx,
        );
        let views = ["q", "y", "i", "p", "x", "k", "e", "u", "d"];
        for (ix, (letter, view)) in views.into_iter().zip(VIEWS).enumerate() {
            let digit = format!("{}{}", secondary!(""), ix + 1);
            check(&digit, &format!("v {letter}"), &ShowView(view.0), cx);
        }
    });
}

#[gpui::test]
fn no_two_commands_share_a_key(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let keymap = Keymap::default();
        keymap.clone().install(cx);
        let mut names = HashSet::new();
        for command in &keymap.commands {
            assert!(names.insert(command.name), "{} twice", command.name);
            for keys in command.keys.iter().flat_map(Key::spellings) {
                let ran = runs(&keys, &["Aven"], cx);
                assert_eq!(ran.len(), 1, "{keys}");
                assert!(ran[0].partial_eq(&*command.action), "{keys}");
                for place in ["Aven Settings", "Aven Review", "Welcome"] {
                    assert!(runs(&keys, &[place], cx).len() <= 1, "{keys} in {place}");
                }
            }
        }
    });
}

#[gpui::test]
fn text_fields_and_dialogs_keep_their_keys(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let keymap = Keymap::default();
        keymap.clone().install(cx);
        for command in &keymap.commands {
            for key in command.keys.iter().filter(|key| key.0.len() == 1) {
                let reaches = |places: &[&str]| {
                    let ran = runs(&key.spellings()[0], places, cx);
                    // Undo and copy are a text field's own commands too.
                    let ours = ran.iter().any(|ran| ran.partial_eq(&*command.action));
                    ours && !matches!(command.name, "undo" | "copy-task")
                };
                let everywhere = !key.types() && command.place.covers_text();
                assert_eq!(reaches(&["Aven", "TextInput"]), everywhere, "{key:?}");
                let app = !key.types() && command.place == Place::App;
                assert_eq!(reaches(&["Aven Overlay", "Dialog"]), app, "{key:?}");
            }
        }
        let text = &["Aven", "TextInput"];
        let deletes = runs("delete", text, cx);
        assert!(deletes[0].partial_eq(&input::Delete));
        #[cfg(target_os = "macos")]
        assert!(runs("cmd-backspace", text, cx)[0].partial_eq(&input::DeleteToLineStart));
    });
}

/// The key GPUI's macOS menu bar shows for an action: that of the first binding
/// that has no context or applies in Zed's workspace, or else of the first.
fn menu_key(action: &dyn Action, cx: &App) -> Option<Vec<Keystroke>> {
    let mut workspace = KeyContext::new_with_defaults(OperatingSystem::Mac);
    for name in ["Workspace", "Pane", "Editor"] {
        workspace.add(name);
    }
    let bound = cx.key_bindings();
    let bound = bound.borrow();
    let mut bindings = bound.bindings_for_action(action);
    let applies = |binding: &&KeyBinding| {
        let predicate = binding.predicate();
        predicate.is_none_or(|predicate| predicate.eval(std::slice::from_ref(&workspace)))
    };
    let first = bound.bindings_for_action(action).next();
    let binding = bindings.find(applies).or(first)?;
    let keys = binding.keystrokes().iter();
    Some(keys.map(|key| key.inner().clone()).collect())
}

#[gpui::test]
fn the_menu_bar_shows_the_key_the_app_shows(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for entries in [
            &[][..],
            &[("x", "add-task"), ("g j", "command"), ("f6", "settings")],
        ] {
            let keymap = Keymap::from_config(&config(entries));
            keymap.clone().install(cx);
            for command in &keymap.commands {
                let shown = command.keys.first().map(|key| key.0.clone());
                assert_eq!(menu_key(&*command.action, cx), shown, "{}", command.name);
            }
        }
        // The key that is not shown works everywhere as before.
        for places in [&["Aven", "TextInput"][..], &["Aven Overlay"], &["Welcome"]] {
            assert!(runs(secondary!("n"), places, cx)[0].partial_eq(&NewTask));
        }
    });
}

/// Super belongs to the desktop on Linux.
#[cfg(target_os = "linux")]
#[gpui::test]
fn linux_bindings_leave_super_to_the_desktop(cx: &mut TestAppContext) {
    cx.update(|cx| {
        Keymap::default().install(cx);
        for binding in cx.key_bindings().borrow().bindings() {
            let keys = binding.keystrokes();
            assert!(
                keys.iter().all(|key| !key.inner().modifiers.platform),
                "{keys:?}"
            );
        }
    });
}

#[gpui::test]
fn replaced_keys_take_effect_everywhere(cx: &mut TestAppContext) {
    cx.update(|cx| {
        Keymap::default().install(cx);
        let mut keymap = Keymap::default();
        for command in &mut keymap.commands {
            match command.name {
                "scope-project" => command.keys = vec![Key::parse("g j").unwrap()],
                "toggle-done" | "edit-priority" => command.keys.clear(),
                "move-down" => command.keys.truncate(2),
                _ => {}
            }
        }
        keymap.install(cx);
        assert!(runs("g j", &["Aven"], cx)[0].partial_eq(&PickProject));
        for old in ["g p", secondary!("p"), "d"] {
            assert!(runs(old, &["Aven"], cx).is_empty(), "{old}");
        }
        assert_eq!(shown(&PickProject, cx).as_deref(), Some("g j"));
        assert_eq!(shown(&MarkDone, cx), None);
        let bound = cx.key_bindings();
        let bound = bound.borrow();
        // A command without a key shows none in the menu bar.
        assert!(bound.bindings_for_action(&ChangePriority).next().is_none());
        drop(bound);
        let keymap = cx.global::<Keymap>();
        assert_eq!(keymap.help(&["scope-project"]), "g j");
        assert_eq!(keymap.help(&["edit-priority"]), "");
        assert_eq!(
            keymap.help(&["move-down", "move-up"]),
            "j or ↓ / k or ↑ or ["
        );
        let follow = keymap.continuations(&[Keystroke::parse("g").unwrap()]);
        assert!(follow.contains(&("j".to_string(), "Project")));
        assert!(follow.iter().all(|(key, _)| key != "p"));
        // The fixed keys stay.
        assert!(!runs("escape", &["Aven Overlay", "Dialog"], cx).is_empty());
    });
}

#[test]
fn spellings_of_one_key_are_equal() {
    for (one, other) in [("t D", "t shift-d"), ("!", "shift-1"), ("?", "shift-/")] {
        assert_eq!(Key::parse(one), Key::parse(other));
    }
    assert_ne!(Key::parse("d"), Key::parse("D"));
    assert_eq!(Key::parse(""), None);
}

#[test]
fn keys_read_as_the_platform_writes_them() {
    for (keys, mac, linux) in [
        ("cmd-shift-p", "⇧⌘P", "Shift+Super+P"),
        ("ctrl-shift-p", "⌃⇧P", "Ctrl+Shift+P"),
        ("ctrl-enter", "⌃↩", "Ctrl+↩"),
        ("cmd-backspace", "⌘⌫", "Super+Backspace"),
        ("t shift-d", "t D", "t D"),
        ("shift-/", "?", "?"),
        ("f1", "F1", "F1"),
        ("space", "Space", "Space"),
    ] {
        assert_eq!(Key::parse(keys).unwrap().label(), by_platform!(mac, linux));
    }
}

#[test]
fn the_help_lists_every_command() {
    let keymap = Keymap::default();
    let lines = HELP.iter().flat_map(|(_, lines)| lines.iter());
    let listed: HashSet<&str> = lines.flat_map(|line| line.1.iter().copied()).collect();
    let commands = keymap.commands.iter();
    assert_eq!(listed, commands.map(|command| command.name).collect());
    assert_eq!(
        keymap.help(&["search"]),
        by_platform!("⌘F or /", "Ctrl+F or /")
    );
    assert_eq!(
        keymap.help(&["move-down", "move-up"]),
        "j / k or ↓ / ↑ or ] / ["
    );
}

fn detail(row: TaskRow) -> Detail {
    Detail {
        task_id: row.id.clone(),
        row,
        description: String::new(),
        available_at: None,
        due_on: None,
        project: String::new(),
        notes: Vec::new(),
        images: Vec::new(),
        epic: None,
        blocked_by: Vec::new(),
        blocks: Vec::new(),
        related: Vec::new(),
        metadata: Vec::new(),
        children: Vec::new(),
        conflicts: Vec::new(),
    }
}

/// Presses a key the way macOS does before it asks the menu bar, and says
/// whether the menu bar would get it.
fn left_for_menus(window: &mut BoardWindow, keys: &'static str) -> bool {
    let keystroke = Keystroke::parse(keys).unwrap().with_simulated_ime();
    let event = PlatformInput::KeyDown(KeyDownEvent {
        keystroke,
        is_held: false,
        prefer_character_input: false,
    });
    let result = window
        .cx
        .update(|window, cx| window.dispatch_event(event, cx).propagate);
    window.cx.run_until_parked();
    result
}

#[gpui::test]
fn menu_shortcuts_stop_at_text_fields_dialogs_and_menus(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(2), 1200., cx);
    window.cx.simulate_keystrokes("j");
    let board = window.window;
    let entries = [(secondary!("j"), "sync"), ("f6", "toggle-theme")];
    send_keys(&mut window, &entries);
    let keys = [
        secondary!("j"),
        "f6",
        secondary!("d"),
        secondary!("b"),
        secondary!("z"),
        secondary!("1"),
        secondary!("r"),
        by_platform!("cmd-backspace", "delete"),
    ];
    let check = |window: &mut BoardWindow, place: &str| {
        while window.requests.try_recv().is_ok() {}
        for key in keys {
            assert!(!left_for_menus(window, key), "{key} left {place}");
        }
        assert!(
            window.requests.try_recv().is_err(),
            "a change behind {place}"
        );
    };

    window.cx.simulate_keystrokes("?");
    check(&mut window, "the help");
    window.cx.simulate_keystrokes("escape");

    window.cx.simulate_keystrokes("s");
    board
        .update(&mut window.cx, |root, _, _| assert!(root.menu.is_some()))
        .unwrap();
    check(&mut window, "a menu");
    window.cx.simulate_keystrokes("escape");

    board
        .update(&mut window.cx, |root, window, cx| {
            let note = root.note.focus_handle(cx);
            root.details_open = true;
            let row = root.session.target_row().unwrap().clone();
            root.session.detail = Some(detail(row));
            window.focus(&note, cx);
            cx.notify();
        })
        .unwrap();
    window.cx.run_until_parked();
    while window.requests.try_recv().is_ok() {}
    window.cx.simulate_input("ab");
    window.cx.simulate_keystrokes("left delete");
    window
        .cx
        .simulate_keystrokes(by_platform!("cmd-backspace", "ctrl-backspace"));
    let text = board
        .update(&mut window.cx, |root, _, cx| {
            root.note.read(cx).text().to_string()
        })
        .unwrap();
    assert_eq!(text, "");
    assert!(window.requests.try_recv().is_err(), "deleting text");
    window.cx.simulate_input("ab");
    check(&mut window, "a text field");
    // Keys that belong to macOS and to text still pass.
    assert!(left_for_menus(&mut window, "cmd-`"));
    assert!(left_for_menus(&mut window, "d"));
}

#[gpui::test]
fn menu_shortcuts_stop_behind_a_dialog_of_the_welcome(cx: &mut TestAppContext) {
    let mut welcome = snapshot(0);
    welcome.welcome = true;
    let mut window = BoardWindow::open(welcome, 1200., cx);
    let board = window.window;
    board
        .update(&mut window.cx, |root, _, cx| {
            // A playing intro takes every key.
            root.intro.skip();
            cx.notify();
        })
        .unwrap();
    window.cx.run_until_parked();
    let entries = [(secondary!("y"), "sync"), ("f6", "toggle-theme")];
    send_keys(&mut window, &entries);
    board
        .update(&mut window.cx, |root, window, cx| {
            assert!(root.welcome.is_some());
            root.open_sync(&OpenSync, window, cx);
        })
        .unwrap();
    window.cx.run_until_parked();
    for key in [secondary!("y"), "f6"] {
        assert!(!left_for_menus(&mut window, key), "{key}");
    }
    assert!(left_for_menus(&mut window, "cmd-`"));
}

/// macOS gives Ctrl+Space the character it would type.
#[gpui::test]
fn a_key_with_a_character_still_reaches_the_menu_bar(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let pressed = Keystroke {
            key_char: Some(" ".to_string()),
            ..Keystroke::parse("ctrl-space").unwrap()
        };
        for (command, stops) in [("command", false), ("add-task", false), ("sync", true)] {
            Keymap::from_config(&config(&[("ctrl-space", command)])).install(cx);
            assert_eq!(stops_at_window(&pressed, cx), stops, "{command}");
        }
    });
}

#[gpui::test]
fn the_hint_on_a_recurring_row_follows_the_keys(cx: &mut TestAppContext) {
    let mut recurring = snapshot(1);
    recurring.view.query = TaskQuery::Recurring;
    let mut window = BoardWindow::open(recurring, 1200., cx);
    let board = window.window;
    for (entries, hint) in [
        (&[][..], "Press ↩ to open an occurrence"),
        (
            &[("enter", "none"), ("O", "detail")],
            "Press O to open an occurrence",
        ),
        (&[("enter", "none")], "Open an occurrence instead"),
    ] {
        send_keys(&mut window, entries);
        let toast = board.update(&mut window.cx, |root, window, cx| {
            root.toggle_mark(&ToggleMark, window, cx);
            root.session.toast().cloned()
        });
        let detail = toast.unwrap().unwrap().detail;
        assert_eq!(detail.as_deref(), Some(hint));
    }
}

#[gpui::test]
fn a_shortcut_after_the_start_of_a_sequence_runs_once(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(2), 1200., cx);
    window.cx.simulate_keystrokes("g");
    window.cx.simulate_keystrokes(secondary!("p"));
    let board = window.window;
    board
        .update(&mut window.cx, |root, _, _| {
            assert!(root.menu.is_some());
            assert!(root.session.toast().is_none());
        })
        .unwrap();
    window.cx.simulate_keystrokes("escape");
    board
        .update(&mut window.cx, |root, _, _| assert!(root.menu.is_none()))
        .unwrap();
}

fn config(entries: &[(&str, &str)]) -> KeysConfig {
    let entries = entries.iter().map(|(key, command)| KeyEntry {
        key: key.to_string(),
        command: command.to_string(),
    });
    KeysConfig {
        entries: entries.collect(),
        problems: Vec::new(),
    }
}

/// The keys in effect that start with `start`, with their commands.
fn under(keymap: &Keymap, start: &str) -> Vec<(String, &'static str)> {
    let start = Key::parse(start).unwrap();
    let commands = keymap.commands.iter();
    commands
        .flat_map(|command| command.keys.iter().map(move |key| (key, command.name)))
        .filter(|(key, _)| key.0.starts_with(&start.0))
        .map(|(key, name)| (key.label(), name))
        .collect()
}

fn keys_of(keymap: &Keymap, name: &str) -> Vec<String> {
    let keys = keymap.named(name).unwrap().keys.iter();
    keys.map(Key::label).collect()
}

#[test]
fn an_entry_changes_one_key_and_shows_first() {
    let keymap = Keymap::from_config(&config(&[("g j", "scope-project"), ("g p", "none")]));
    assert!(keymap.problems.is_empty());
    let shortcut = by_platform!("⌘P", "Ctrl+P");
    assert_eq!(keys_of(&keymap, "scope-project"), ["g j", shortcut]);

    // It takes the key from its command, and the first of several is shown.
    let keymap = Keymap::from_config(&config(&[("x", "toggle-theme"), ("d", "toggle-theme")]));
    assert_eq!(keys_of(&keymap, "toggle-theme"), ["x", "d"]);
    assert!(keys_of(&keymap, "toggle-canceled").is_empty());
    assert_eq!(
        keys_of(&keymap, "toggle-done"),
        [by_platform!("⌘D", "Ctrl+D")]
    );

    // A default key of the same command moves to the front.
    let keymap = Keymap::from_config(&config(&[("g p", "scope-project")]));
    assert_eq!(keys_of(&keymap, "scope-project"), ["g p", shortcut]);
}

#[test]
fn a_key_and_a_sequence_it_starts_replace_each_other() {
    let keymap = Keymap::from_config(&config(&[("g", "first"), ("d j", "sync")]));
    assert!(keymap.problems.is_empty());
    assert_eq!(under(&keymap, "g"), [("g".to_string(), "first")]);
    assert_eq!(under(&keymap, "d"), [("d j".to_string(), "sync")]);
}

#[test]
fn an_unbound_prefix_keeps_only_the_bindings_under_it_in_either_order() {
    let (none, bind) = (("g", "none"), ("g j", "scope-project"));
    for entries in [[none, bind], [bind, none]] {
        let keymap = Keymap::from_config(&config(&entries));
        assert!(keymap.problems.is_empty(), "{:?}", keymap.problems);
        assert_eq!(under(&keymap, "g"), [("g j".to_string(), "scope-project")]);
    }
    let keymap = Keymap::from_config(&config(&[("shift-1", "search"), ("!", "none")]));
    assert!(keymap.problems.is_empty());
    assert_eq!(under(&keymap, "!"), [("!".to_string(), "search")]);
}

#[test]
fn the_shorter_of_two_overlapping_bindings_is_reported_and_changes_nothing() {
    let (short, long) = (("g", "first"), ("g j", "scope-project"));
    for entries in [[short, long], [long, short]] {
        let keymap = Keymap::from_config(&config(&entries));
        assert_eq!(
            keymap.problems,
            ["`g`: another entry, `g j`, starts with this key"]
        );
        assert!(under(&keymap, "g").contains(&("g a".to_string(), "scope-all")));
        assert!(under(&keymap, "g").contains(&("g j".to_string(), "scope-project")));
    }
}

#[test]
fn bad_entries_are_reported_and_the_rest_apply() {
    let mut config = config(&[
        (secondary!("q"), "search"),
        (secondary!("w"), "none"),
        ("g f11", by_platform!("nothing-here", "search")),
        ("g z", "no-such-command"),
        ("entr", "search"),
        ("hyper-x", "search"),
        ("ctrl-", "search"),
        ("shift", "search"),
        ("a->b", "search"),
        ("", "search"),
        ("t shift-d", "first"),
        ("t D", "sync"),
        ("g j", "scope-project"),
    ]);
    config.problems.push("`x`: from the file".to_string());
    let keymap = Keymap::from_config(&config);
    assert_eq!(keymap.problems.len(), 12, "{:#?}", keymap.problems);
    let about = |key: &str| {
        let start = format!("`{key}`: ");
        let mut problems = keymap.problems.iter();
        problems
            .find_map(|problem| problem.strip_prefix(&start))
            .unwrap()
    };
    assert_eq!(about(secondary!("q")), "this key cannot be changed");
    assert_eq!(about(secondary!("w")), "this key cannot be changed");
    assert_eq!(about("g z"), "there is no command named no-such-command");
    assert_eq!(about("entr"), "this is not a key");
    assert_eq!(about("t D"), "another entry has the same key");
    assert_eq!(keys_of(&keymap, "scope-project")[0], "g j");
    assert_eq!(keys_of(&keymap, "first")[0], "t D");
}

#[test]
fn keys_read_in_every_documented_form() {
    for key in [
        "1",
        "-",
        "ctrl--",
        "ctrl-1",
        "alt-x",
        "F2",
        "f24",
        "PageUp",
        "ctrl-alt-shift-tab",
        "ä",
        "g >",
    ] {
        assert!(Key::parse(key).is_some(), "{key}");
    }
    for key in ["f0", "f01", "f25", "fn-a", "ctrl+p", "-a", "ctrl--a", "esc"] {
        assert!(Key::parse(key).is_none(), "{key}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn linux_skips_cmd_entries_without_a_message() {
    let entries = [
        ("cmd-p", "none"),
        ("cmd-q", "search"),
        ("g cmd-j", "no-such-command"),
        ("j", "none"),
    ];
    let keymap = Keymap::from_config(&config(&entries));
    assert!(keymap.problems.is_empty(), "{:?}", keymap.problems);
    assert_eq!(keys_of(&keymap, "scope-project"), ["Ctrl+P", "g p"]);
    assert_eq!(keys_of(&keymap, "move-down"), ["↓", "]"]);
}

#[gpui::test]
fn two_spellings_unbind_the_same_key(cx: &mut TestAppContext) {
    cx.update(|cx| {
        for spelling in ["t D", "t shift-d"] {
            Keymap::from_config(&config(&[(spelling, "none")])).install(cx);
            assert!(runs("t shift-d", &["Aven"], cx).is_empty());
        }
        for spelling in ["!", "shift-1"] {
            Keymap::from_config(&config(&[(spelling, "none")])).install(cx);
            assert!(runs("!", &["Aven"], cx).is_empty());
            assert!(runs("shift-1", &["Aven"], cx).is_empty());
            assert!(runs("shift-1", &["Aven Review"], cx)[0].partial_eq(&ReviewPriority));
        }
    });
}

/// Fixed keys win over a command moved onto them, and never wait for a
/// sequence that starts with them.
#[gpui::test]
fn moved_commands_leave_fixed_keys_alone(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let entries = [
            ("d", "toast-action"),
            ("escape", "sync-now"),
            ("a", "help"),
            ("ctrl-c", "command"),
            ("ctrl-a", "add-task"),
        ];
        Keymap::from_config(&config(&entries)).install(cx);
        let first = |keys: &str, places: &[&str]| runs(keys, places, cx).remove(0);
        assert!(first("d", &["Aven Review"]).partial_eq(&ReviewDecide('d')));
        assert!(first("escape", &["Aven Settings"]).partial_eq(&CloseSettings));
        assert!(first("a", &["Welcome"]).partial_eq(&FocusWelcome));
        let text = &["Aven", "TextInput"];
        #[cfg(target_os = "linux")]
        assert!(first("ctrl-c", text).partial_eq(&input::Copy));
        assert_eq!(
            first("ctrl-a", text).name().split(':').next(),
            Some("text_input")
        );

        let entries = [
            ("d d", "toast-action"),
            ("escape x", "sync-now"),
            ("a b", "help"),
            ("ctrl-a x", "command"),
            ("ctrl-e x", "add-task"),
        ];
        Keymap::from_config(&config(&entries)).install(cx);
        // `runs` fails on a key that waits.
        runs("d", &["Aven Review"], cx);
        runs("escape", &["Aven Settings"], cx);
        runs("a", &["Welcome"], cx);
        runs("ctrl-a", text, cx);
        runs("ctrl-e", text, cx);
    });
}

fn send_keys(window: &mut BoardWindow, entries: &[(&str, &str)]) {
    let body = ReplyBody::Keys(config(entries));
    window.replies.send(Reply { request: 0, body }).unwrap();
    window.cx.run_until_parked();
}

#[gpui::test]
fn a_reload_replaces_every_key_and_ends_a_sequence(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(2), 1200., cx);
    let board = window.window;
    let opens_menu = |window: &mut BoardWindow, keys: &str| {
        window.cx.simulate_keystrokes(keys);
        let open = board
            .update(&mut window.cx, |root, _, _| root.menu.is_some())
            .unwrap();
        window.cx.simulate_keystrokes("escape");
        open
    };
    assert!(opens_menu(&mut window, "g p"));

    window.cx.simulate_keystrokes("g");
    let entries = [("g j", "scope-project"), (secondary!("p"), "none")];
    send_keys(&mut window, &entries);
    window
        .cx
        .update(|window, _| assert!(!window.has_pending_keystrokes()));
    // `g` is gone, so this `p` and `j` stand alone.
    assert!(!opens_menu(&mut window, "p"));
    assert!(!opens_menu(&mut window, "j"));
    assert!(opens_menu(&mut window, "g j"));
    assert!(!opens_menu(&mut window, secondary!("p")));

    // Text keys still work, in the field that had focus.
    let note = board
        .update(&mut window.cx, |root, window, cx| {
            root.details_open = true;
            let row = root.session.target_row().unwrap().clone();
            root.session.detail = Some(detail(row));
            window.focus(&root.note.focus_handle(cx), cx);
            cx.notify();
            root.note.clone()
        })
        .unwrap();
    window.cx.run_until_parked();
    window.cx.simulate_input("ab");
    send_keys(&mut window, &[]);
    window.cx.simulate_keystrokes("backspace");
    window.cx.simulate_input("g");
    let text = note.read_with(&window.cx, |note, _| note.text().to_string());
    assert_eq!(text, "ag");

    board
        .update(&mut window.cx, |root, window, cx| {
            window.focus(&root.focus.clone(), cx)
        })
        .unwrap();
    window.cx.run_until_parked();
    assert!(opens_menu(&mut window, "g p"));
    assert!(opens_menu(&mut window, secondary!("p")));
    assert!(!opens_menu(&mut window, "g j"));
}

#[gpui::test]
fn ignored_entries_share_a_toast_until_they_are_fixed(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(2), 1200., cx);
    let board = window.window;
    let shown = |window: &mut BoardWindow| {
        let toast = board.update(&mut window.cx, |root, _, _| root.session.toast().cloned());
        toast.unwrap().and_then(|toast| toast.detail)
    };
    send_keys(&mut window, &[("g z", "nothing"), ("entr", "search")]);
    let detail = shown(&mut window).unwrap();
    assert_eq!(detail.lines().count(), 2, "{detail}");
    send_keys(&mut window, &[("g z", "nothing")]);
    assert_eq!(shown(&mut window).unwrap().lines().count(), 1);
    send_keys(&mut window, &[("g z", "search")]);
    assert_eq!(shown(&mut window), None);
}

#[gpui::test]
fn unbound_commands_run_from_the_palette(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(2), 1200., cx);
    let board = window.window;
    send_keys(&mut window, &[(secondary!("i"), "none"), ("g d", "none")]);
    let open = |window: &mut BoardWindow| {
        board
            .update(&mut window.cx, |root, _, _| root.details_open)
            .unwrap()
    };
    let before = open(&mut window);
    window.cx.simulate_keystrokes("g d");
    window.cx.simulate_keystrokes(secondary!("i"));
    assert_eq!(open(&mut window), before);
    window.cx.simulate_keystrokes(":");
    window.cx.simulate_input("toggle inspector");
    window.cx.simulate_keystrokes("enter");
    window.cx.run_until_parked();
    assert_ne!(open(&mut window), before);
}

#[gpui::test]
fn a_command_on_a_composer_key_leaves_the_composer_alone(cx: &mut TestAppContext) {
    let mut window = BoardWindow::open(snapshot(2), 1200., cx);
    send_keys(&mut window, &[(secondary!("enter"), "add-task")]);
    window.cx.simulate_keystrokes(secondary!("enter"));
    window.cx.simulate_input("Written");
    while window.requests.try_recv().is_ok() {}
    window.cx.simulate_keystrokes(secondary!("enter"));
    let sent = window.requests.try_recv();
    assert!(sent.is_ok(), "the composer did not create the task");
}
