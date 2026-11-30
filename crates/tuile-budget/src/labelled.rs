// SPDX-License-Identifier: MIT OR Apache-2.0
// Copyright (c) lapoule.dev

//! Closed sets: the kinds the budget counts by and reports under a label.
//!
//! A pass of the step, a reason for an eviction, a kind of load: each is an
//! enum, never a string and never a bare index. The enum is the one place
//! its members, their order and their labels are written. An array counted
//! by a set has `COUNT` entries and is read at a member's `index()`; what is
//! published takes its label from `label()`.

/// A closed set the budget counts by and reports.
pub trait Labelled: Copy + Eq + 'static {
    /// Every member, in the order of the arrays counted by the set.
    const ALL: &'static [Self];

    /// The label the member is published under.
    fn label(self) -> &'static str;

    /// Its place in [`Labelled::ALL`].
    fn index(self) -> usize;

    /// The member published under `label`.
    fn from_label(label: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|m| m.label() == label)
    }
}

/// Declares a closed set: an enum, its members in order, each with its
/// label. The enum gets `COUNT`, `ALL`, `label()` and `index()` of its own,
/// usable where a constant is needed, and its [`Labelled`] implementation.
macro_rules! labelled {
    (
        $(#[$meta:meta])*
        $vis:vis enum $name:ident {
            $( $(#[$member_meta:meta])* $member:ident => $label:literal ),+ $(,)?
        }
    ) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        $vis enum $name {
            $( $(#[$member_meta])* $member ),+
        }

        impl $name {
            /// How many members: the length of an array counted by the set.
            pub const COUNT: usize = [$( Self::$member ),+].len();

            /// Every member, in index order.
            pub const ALL: [Self; Self::COUNT] = [$( Self::$member ),+];

            /// The label the member is published under.
            pub const fn label(self) -> &'static str {
                match self {
                    $( Self::$member => $label ),+
                }
            }

            /// Its place in `ALL`, and in an array counted by the set.
            pub const fn index(self) -> usize {
                // A fieldless enum's discriminant is its place in the list.
                self as usize
            }

            /// Every member's label, in index order.
            pub const fn labels() -> [&'static str; Self::COUNT] {
                [$( $label ),+]
            }
        }

        impl $crate::labelled::Labelled for $name {
            const ALL: &'static [Self] = &<$name>::ALL;

            fn label(self) -> &'static str {
                <$name>::label(self)
            }

            fn index(self) -> usize {
                <$name>::index(self)
            }
        }
    };
}

pub(crate) use labelled;

#[cfg(test)]
mod tests {
    use super::Labelled;

    labelled! {
        /// A set for the tests.
        enum Tide {
            /// Coming in.
            Flood => "flood",
            /// Slack.
            Slack => "slack",
            /// Going out.
            Ebb => "ebb",
        }
    }

    #[test]
    fn a_member_is_found_where_its_index_says() {
        assert_eq!(Tide::COUNT, 3);
        for (i, m) in Tide::ALL.iter().enumerate() {
            assert_eq!(m.index(), i);
            assert_eq!(<Tide as Labelled>::ALL[m.index()], *m);
        }
    }

    #[test]
    fn a_label_reads_back_to_its_member_and_no_other() {
        for m in Tide::ALL {
            assert_eq!(Tide::from_label(m.label()), Some(m));
        }
        assert_eq!(Tide::from_label("spring"), None);
        assert_eq!(Tide::labels(), ["flood", "slack", "ebb"]);
    }
}
