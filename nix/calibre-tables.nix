# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
{
  lib,
  runCommand,
  calibre,
  script,
}:

runCommand "calibre-tables-${calibre.version}"
  {
    nativeBuildInputs = [ calibre ];
    meta = {
      description = "calibre's unihandecode, ISO 639 and decimal-digit tables, dumped by its own interpreter";
      license = with lib.licenses; [
        gpl3Only
        mit
      ];
    };
  }
  ''
    export HOME=$TMPDIR CALIBRE_CONFIG_DIRECTORY=$TMPDIR/calibre LANG=C.UTF-8
    calibre-debug -e ${script} $out
    [[ -s $out/unihandecode.tsv && -s $out/iso639.tsv && -s $out/decimal.tsv ]]
  ''
