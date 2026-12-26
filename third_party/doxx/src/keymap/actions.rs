#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    // Navigation
    ScrollUp,
    ScrollDown,
    PageUp,
    PageDown,
    GotoStart,
    GotoEnd,

    // View switching
    ToggleOutline,
    EnterSearch,
    ToggleHelp,
    ToggleSearchState,

    // Search navigation (active when results exist)
    SearchNext,
    SearchPrevious,

    // Actions
    Copy,
    Quit,
    Escape,

    // Outline-specific
    OutlineSelect,

    // Search-mode input
    SearchDeleteChar,
}
