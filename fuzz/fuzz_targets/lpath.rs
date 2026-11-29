// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 JP Hutchins

#![no_main]

libfuzzer_sys::fuzz_target!(|candidate: &[u8]| calibre_files_fuzz::lpath(candidate));
