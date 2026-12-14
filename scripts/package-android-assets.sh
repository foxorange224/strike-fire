#!/usr/bin/env bash
# Prepara los assets que cargo-apk mete en el APK.
#
# Uso:
#   scripts/package-android-assets.sh
#   cargo apk build --release -p sf-client
#
# El árbol resultante es:
#   client/android-assets/assets/...  -> assets/assets/...
#   client/android-assets/mods/...    -> assets/mods/...
#   client/android-assets/manifest.txt
#
# `manifest.txt` enumera las rutas relativas. El cliente lo lee con
# AAssetManager y copia cada archivo al almacenamiento interno la primera vez
# que arranca (o cuando cambia el manifiesto).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DEST="$ROOT/client/android-assets"

# Se conserva `.gitignore`; solo se regeneran los árboles empaquetados.
rm -rf "$DEST/assets" "$DEST/mods" "$DEST/manifest.txt"
mkdir -p "$DEST/assets" "$DEST/mods"

if [[ -d "$ROOT/assets" ]]; then
    cp -a "$ROOT/assets/." "$DEST/assets/"
fi
if [[ -d "$ROOT/mods" ]]; then
    cp -a "$ROOT/mods/." "$DEST/mods/"
fi

# Las rutas del manifiesto son relativas a la raíz de assets del APK:
# `assets/music/...` y `mods/<id>/...`. Se enumeran solo esas dos raíces para
# no colar `.gitignore` ni otros archivos del staging.
(
    cd "$DEST"
    find assets mods -type f -printf '%p\n'
) | LC_ALL=C sort >"$DEST/manifest.txt"

count=$(wc -l <"$DEST/manifest.txt")
echo "android assets: $count archivos -> $DEST"
