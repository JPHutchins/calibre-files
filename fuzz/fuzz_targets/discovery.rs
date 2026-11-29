// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![no_main]

libfuzzer_sys::fuzz_target!(|input: &[u8]| calibre_files_fuzz::discovery(input));
