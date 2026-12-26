use std::collections::HashSet;

use gpui::{Focusable, KeyContext, KeyDownEvent, PlatformInput, TestAppContext};

use super::*;
use crate::adapter::{Detail, TaskRow};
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
                    // Undo is a text field's own command too.
                    let ours = ran.iter().any(|ran| ran.partial_eq(&*command.action));
                    ours && command.name != "undo"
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

/// GPUI's macOS menu bar shows an action's first binding.
#[gpui::test]
fn the_menu_bar_shows_the_key_the_app_shows(cx: &mut TestAppContext) {
    cx.update(|cx| {
        let keymap = Keymap::default();
        keymap.clone().install(cx);
        let bound = cx.key_bindings();
        let bound = bound.borrow();
        for command in &keymap.commands {
            let first = bound.bindings_for_action(&*command.action).next();
            let first = first.map(|binding| {
                let keys = binding.keystrokes().iter();
                keys.map(|key| key.inner().clone()).collect::<Vec<_>>()
            });
            let shown = command.keys.first().map(|key| key.0.clone());
            assert_eq!(first, shown, "{}", command.name);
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
fn the_help_lists_every_command_that_has_a_key() {
    let keymap = Keymap::default();
    let lines = HELP.iter().flat_map(|(_, lines)| lines.iter());
    let listed: HashSet<&str> = lines.flat_map(|line| line.1.iter().copied()).collect();
    let bound = keymap.commands.iter().filter(|it| !it.keys.is_empty());
    assert_eq!(listed, bound.map(|command| command.name).collect());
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
    let keys = [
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
