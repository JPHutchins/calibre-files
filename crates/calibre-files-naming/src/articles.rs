// SPDX-License-Identifier: GPL-3.0-only
// SPDX-FileCopyrightText: 2010 Kovid Goyal <kovid@kovidgoyal.net>
// SPDX-FileCopyrightText: 2026 JP Hutchins
//
// Ported from calibre's resources/default_tweaks.py (per_language_title_sort_articles).

/// One alternative of a language's leading-article pattern.
pub(crate) enum Article {
    /// The word, then one or more spaces.
    Word(&'static str),
    /// The word with its apostrophe, and nothing after.
    Elided(&'static str),
    /// `De`, spaces, and optionally `La` and spaces.
    DeLa,
}

use Article::{DeLa, Elided, Word};

pub(crate) const ENGLISH: &[Article] = &[Word("A"), Word("The"), Word("An")];

const LANGUAGES: [(&str, &[Article]); 15] = [
    ("eng", ENGLISH),
    ("epo", &[Word("La"), Elided("L'"), Elided("L´")]),
    (
        "spa",
        &[
            Word("El"),
            Word("La"),
            Word("Lo"),
            Word("Los"),
            Word("Las"),
            Word("Un"),
            Word("Una"),
            Word("Unos"),
            Word("Unas"),
        ],
    ),
    (
        "fra",
        &[
            Word("Le"),
            Word("La"),
            Elided("L'"),
            Elided("L´"),
            Elided("L’"),
            Word("Les"),
            Word("Un"),
            Word("Une"),
            Word("Des"),
            DeLa,
            Elided("D'"),
            Elided("D´"),
            Elided("D’"),
        ],
    ),
    ("pol", &[]),
    (
        "ita",
        &[
            Word("Lo"),
            Word("Il"),
            Elided("L'"),
            Elided("L´"),
            Word("La"),
            Word("Gli"),
            Word("I"),
            Word("Le"),
            Word("Uno"),
            Word("Un"),
            Word("Una"),
            Elided("Un'"),
            Elided("Un´"),
            Word("Dei"),
            Word("Degli"),
            Word("Delle"),
            Word("Del"),
            Word("Della"),
            Word("Dello"),
            Elided("Dell'"),
            Elided("Dell´"),
        ],
    ),
    (
        "por",
        &[
            Word("A"),
            Word("O"),
            Word("Os"),
            Word("As"),
            Word("Um"),
            Word("Uns"),
            Word("Uma"),
            Word("Umas"),
        ],
    ),
    ("ron", &[Word("Un"), Word("O"), Word("Nişte")]),
    (
        "deu",
        &[
            Word("Der"),
            Word("Die"),
            Word("Das"),
            Word("Den"),
            Word("Ein"),
            Word("Eine"),
            Word("Einen"),
            Word("Dem"),
            Word("Des"),
            Word("Einem"),
            Word("Eines"),
        ],
    ),
    (
        "nld",
        &[
            Word("De"),
            Word("Het"),
            Word("Een"),
            Word("'n"),
            Word("'s"),
            Word("Ene"),
            Word("Ener"),
            Word("Enes"),
            Word("Den"),
            Word("Der"),
            Word("Des"),
            Word("'t"),
        ],
    ),
    (
        "swe",
        &[
            Word("En"),
            Word("Ett"),
            Word("Det"),
            Word("Den"),
            Word("De"),
        ],
    ),
    ("tur", &[Word("Bir")]),
    ("afr", &[Word("'n"), Word("Die")]),
    (
        "ell",
        &[
            Word("O"),
            Word("I"),
            Word("To"),
            Word("Ta"),
            Word("Tus"),
            Word("Tis"),
            Word("'Enas"),
            Word("'Mia"),
            Word("'Ena"),
            Word("'Enan"),
        ],
    ),
    ("hun", &[Word("A"), Word("Az"), Word("Egy")]),
];

pub(crate) fn for_language(code: &str) -> Option<&'static [Article]> {
    LANGUAGES
        .iter()
        .find(|(language, _)| *language == code)
        .map(|(_, articles)| *articles)
}
