use std::collections::HashMap;

use crossterm::event::{KeyCode, KeyModifiers};

use super::{actions::Action, bindings::KeyBinding};

pub fn create_default() -> HashMap<KeyBinding, Action> {
    let mut m = HashMap::new();

    // Navigation
    m.insert(KeyBinding::char('k'), Action::ScrollUp);
    m.insert(
        KeyBinding::new(KeyCode::Up, KeyModifiers::NONE),
        Action::ScrollUp,
    );
    m.insert(KeyBinding::char('j'), Action::ScrollDown);
    m.insert(
        KeyBinding::new(KeyCode::Down, KeyModifiers::NONE),
        Action::ScrollDown,
    );
    m.insert(
        KeyBinding::new(KeyCode::PageUp, KeyModifiers::NONE),
        Action::PageUp,
    );
    m.insert(
        KeyBinding::new(KeyCode::PageDown, KeyModifiers::NONE),
        Action::PageDown,
    );
    m.insert(
        KeyBinding::new(KeyCode::Home, KeyModifiers::NONE),
        Action::GotoStart,
    );
    m.insert(
        KeyBinding::new(KeyCode::End, KeyModifiers::NONE),
        Action::GotoEnd,
    );

    // View switching
    m.insert(KeyBinding::char('o'), Action::ToggleOutline);
    m.insert(KeyBinding::char('s'), Action::EnterSearch);
    m.insert(KeyBinding::char('S'), Action::ToggleSearchState);
    m.insert(KeyBinding::char('h'), Action::ToggleHelp);
    m.insert(
        KeyBinding::new(KeyCode::F(1), KeyModifiers::NONE),
        Action::ToggleHelp,
    );

    // Search navigation
    m.insert(KeyBinding::char('n'), Action::SearchNext);
    m.insert(KeyBinding::char('p'), Action::SearchPrevious);

    // Actions
    m.insert(KeyBinding::char('c'), Action::Copy);
    m.insert(KeyBinding::char('q'), Action::Quit);
    m.insert(KeyBinding::ctrl('c'), Action::Quit);
    m.insert(
        KeyBinding::new(KeyCode::Esc, KeyModifiers::NONE),
        Action::Escape,
    );
    m.insert(
        KeyBinding::new(KeyCode::Enter, KeyModifiers::NONE),
        Action::OutlineSelect,
    );

    // Search-mode input helpers (used in search mode)
    m.insert(
        KeyBinding::new(KeyCode::Backspace, KeyModifiers::NONE),
        Action::SearchDeleteChar,
    );
    m.insert(
        KeyBinding::new(KeyCode::F(2), KeyModifiers::NONE),
        Action::Copy,
    );

    m
}
