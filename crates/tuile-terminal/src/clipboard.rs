// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! A link put on the person's own clipboard, by the terminal: over a remote
//! shell the machine that draws has a clipboard too, and it is not theirs.
//!
//! The sequence is OSC 52. A terminal that does not have it says nothing, so
//! it is sent only where the terminal is known to: it says so in its device
//! attributes, or gives a name that is known. Anywhere else the link is
//! printed, for the person to select.

use base64::Engine as _;

use crate::probe::Answers;

/// Terminals known to take the sequence as they come, by the name they
/// give. One that has it switched off by default is not among them.
const TAKERS: [&str; 4] = ["kitty", "ghostty", "WezTerm", "foot"];

/// Whether the terminal that gave `answers` takes the sequence.
pub(crate) fn takes_it(answers: &Answers) -> bool {
    let named = |name: &str| TAKERS.iter().any(|taker| name.contains(taker));
    answers.clipboard || answers.version.as_deref().is_some_and(named)
}

/// The sequence that puts `text` on the clipboard.
pub(crate) fn sequence(text: &str) -> Vec<u8> {
    let body = base64::engine::general_purpose::STANDARD.encode(text);
    format!("\x1b]52;c;{body}\x1b\\").into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::parse;

    /// The link goes by the sequence only to a terminal known to take it.
    #[test]
    fn only_a_terminal_known_to_take_it_is_sent_the_sequence() {
        assert!(takes_it(&parse(b"\x1b[?62;22;52c")), "its attributes");
        assert!(takes_it(&parse(b"\x1bP>|ghostty 1.2.0\x1b\\\x1b[?62;22c")));
        assert!(!takes_it(&parse(b"\x1bP>|tmux 3.4\x1b\\\x1b[?1;2;4c")));
        assert!(!takes_it(&Answers::default()), "one that says nothing");
        assert_eq!(sequence("tuile"), b"\x1b]52;c;dHVpbGU=\x1b\\");
    }
}
