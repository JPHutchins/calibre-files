# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
{
  lib,
  fetchurl,
  runCommand,
  mkShell,
  koreader,
  calibre,
  writeText,
  dejavu_fonts,
  python,
  uv,
  git,
}:

let
  koreaderMasterRev = "afff28b107a7ea4ab5867b5e65dd054987ca1d99";
  masterPluginFile =
    name: hash:
    fetchurl {
      url = "https://raw.githubusercontent.com/koreader/koreader/${koreaderMasterRev}/plugins/calibre.koplugin/${name}";
      inherit hash;
    };
  koreader-master-plugin =
    runCommand
      "koreader-${koreader.version}-calibre-koplugin-${builtins.substring 0 7 koreaderMasterRev}"
      { }
      ''
        mkdir -p $out/bin $out/lib
        cp -a ${koreader}/lib/koreader $out/lib/koreader
        chmod -R u+w $out/lib/koreader/plugins/calibre.koplugin
        cp ${masterPluginFile "wireless.lua" "sha256-n4Z9Rz/QkVjzMauknJEE8pRSFBXbjXzZA/VWxmXBiLc="} $out/lib/koreader/plugins/calibre.koplugin/wireless.lua
        cp ${masterPluginFile "extensions.lua" "sha256-c9POBZCin/HEEwhkkvEy+2v0eEUMKwmToAj2AnIlFj4="} $out/lib/koreader/plugins/calibre.koplugin/extensions.lua
        ln -s ../lib/koreader/koreader.sh $out/bin/.koreader-wrapped
        sed "s|${koreader}|$out|g" ${koreader}/bin/koreader > $out/bin/koreader
        chmod +x $out/bin/koreader
      '';
in
{
  koreader-stable = koreader;
  inherit koreader-master-plugin;
  shell = mkShell {
    packages = [
      python
      uv
      git
      calibre
    ];
    ORACLE_DEV_SHELL = "1";
    LANG = "C.UTF-8";
    LC_ALL = "C.UTF-8";
    FONTCONFIG_FILE = writeText "oracle-fonts.conf" ''
      <?xml version="1.0"?>
      <!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">
      <fontconfig>
        <dir>${dejavu_fonts}/share/fonts</dir>
      </fontconfig>
    '';
    ORACLE_KOREADER_STABLE = "${koreader}";
    ORACLE_KOREADER_MASTER_PLUGIN = "${koreader-master-plugin}";
    UV_PYTHON = lib.getExe python;
    UV_PYTHON_DOWNLOADS = "never";
    shellHook = ''
      oracle=$(git rev-parse --show-toplevel)/oracle
      [[ -f $oracle/tasks.py ]] || { echo "oracle: enter nix develop .#oracle from inside the calibre-files checkout" >&2; exit 1; }
      export UV_PROJECT=$oracle TZ=UTC
      uv sync --locked --quiet
      export PATH=$oracle/.venv/bin:$PATH
    '';
  };
}
