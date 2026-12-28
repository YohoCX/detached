#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Auto,
    Edits,
    Plan,
    Ask,
    Full,
}

impl Mode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Mode::Auto => "auto",
            Mode::Edits => "edits",
            Mode::Plan => "plan",
            Mode::Ask => "ask",
            Mode::Full => "full",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Mode::Auto => "Auto",
            Mode::Edits => "Edits",
            Mode::Plan => "Plan",
            Mode::Ask => "Manual",
            Mode::Full => "Full access",
        }
    }

    /// What the screen calls it.
    pub const fn name(self) -> &'static str {
        match self {
            Mode::Auto => "On its own",
            Mode::Edits => "Edits by itself",
            Mode::Plan => "Plans first",
            Mode::Ask => "Step by step",
            Mode::Full => "Never asks",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "auto" => Some(Mode::Auto),
            "edits" => Some(Mode::Edits),
            "plan" => Some(Mode::Plan),
            "ask" => Some(Mode::Ask),
            "full" => Some(Mode::Full),
            _ => None,
        }
    }
}
