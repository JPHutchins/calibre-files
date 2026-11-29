# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 JP Hutchins
{
  description = "calibre-files wire oracle: real calibre and headless KOReader sessions";

  inputs.nixpkgs.url = "github:NixOS/nixpkgs/f4a03c008967841f2a0b3cb7c436fc6fc31671f6";

  outputs =
    { nixpkgs, ... }:
    let
      system = "x86_64-linux";
      pkgs = nixpkgs.legacyPackages.${system};
      python = pkgs.python315;
      koreaderMasterRev = "afff28b107a7ea4ab5867b5e65dd054987ca1d99";
      masterPluginFile =
        name: hash:
        pkgs.fetchurl {
          url = "https://raw.githubusercontent.com/koreader/koreader/${koreaderMasterRev}/plugins/calibre.koplugin/${name}";
          inherit hash;
        };
      koreader-master-plugin =
        pkgs.runCommand
          "koreader-${pkgs.koreader.version}-calibre-koplugin-${builtins.substring 0 7 koreaderMasterRev}"
          { }
          ''
            mkdir -p $out/bin $out/lib
            cp -a ${pkgs.koreader}/lib/koreader $out/lib/koreader
            chmod -R u+w $out/lib/koreader/plugins/calibre.koplugin
            cp ${masterPluginFile "wireless.lua" "sha256-n4Z9Rz/QkVjzMauknJEE8pRSFBXbjXzZA/VWxmXBiLc="} $out/lib/koreader/plugins/calibre.koplugin/wireless.lua
            cp ${masterPluginFile "extensions.lua" "sha256-c9POBZCin/HEEwhkkvEy+2v0eEUMKwmToAj2AnIlFj4="} $out/lib/koreader/plugins/calibre.koplugin/extensions.lua
            ln -s ../lib/koreader/koreader.sh $out/bin/.koreader-wrapped
            sed "s|${pkgs.koreader}|$out|g" ${pkgs.koreader}/bin/koreader > $out/bin/koreader
            chmod +x $out/bin/koreader
          '';
    in
    {
      packages.${system} = {
        koreader-stable = pkgs.koreader;
        inherit koreader-master-plugin;
      };

      devShells.${system}.default = pkgs.mkShell {
        packages = [
          python
          pkgs.uv
          pkgs.git
          pkgs.reuse
          pkgs.calibre
        ];
        ORACLE_DEV_SHELL = "1";
        ORACLE_KOREADER_STABLE = "${pkgs.koreader}";
        ORACLE_KOREADER_MASTER_PLUGIN = "${koreader-master-plugin}";
        UV_PYTHON = pkgs.lib.getExe python;
        UV_PYTHON_DOWNLOADS = "never";
        shellHook = ''
          oracle=$(git rev-parse --show-toplevel)/oracle
          [[ -f $oracle/tasks.py ]] || { echo "oracle: enter nix develop ./oracle from inside the calibre-files checkout" >&2; exit 1; }
          export UV_PROJECT=$oracle
          uv sync --locked --quiet
          export PATH=$oracle/.venv/bin:$PATH
        '';
      };
    };
}
