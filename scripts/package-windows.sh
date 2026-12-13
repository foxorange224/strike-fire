#!/usr/bin/env bash
# Empaqueta el cliente y el servidor para Windows (GNU) en zips deterministas.
#
# Uso:
#   scripts/package-windows.sh                 # x86_64 e i686
#   scripts/package-windows.sh <triple> [zip]  # un solo target
#
# Variables:
#   SF_SKIP_BUILD=1   reutiliza los binarios ya compilados en target/<triple>/release
#   SOFTWARE_DIR=...  carpeta con Mesa/DLLs opcionales (por defecto
#                     target/windows-dist/software)
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

DIST="$ROOT/target/windows-dist"
SOFTWARE_DIR="${SOFTWARE_DIR:-$DIST/software}"

usage() {
    sed -n '2,11p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
}

if [[ "${1:-}" == "-h" || "${1:-}" == "--help" ]]; then
    usage
    exit 0
fi

if [[ $# -gt 2 || ( $# -eq 2 && -z "${1:-}" ) ]]; then
    usage
    exit 2
fi

if [[ -n "${1:-}" ]]; then
    targets=("$1")
else
    targets=(x86_64-pc-windows-gnu i686-pc-windows-gnu)
fi

if ! command -v python3 >/dev/null 2>&1; then
    echo "error: hace falta python3 para generar los zips" >&2
    exit 1
fi

for triple in "${targets[@]}"; do
    case "$triple" in
        x86_64-pc-windows-gnu)
            arch=x86_64
            cc=x86_64-w64-mingw32-gcc
            windres=x86_64-w64-mingw32-windres
            default_name=strike-fire-windows-x86_64.zip
            ;;
        i686-pc-windows-gnu)
            arch=x86
            cc=i686-w64-mingw32-gcc
            windres=i686-w64-mingw32-windres
            default_name=strike-fire-windows-x86.zip
            ;;
        *)
            echo "error: target no soportado: $triple" >&2
            exit 2
            ;;
    esac

    package_name="${2:-$default_name}"
    if [[ "$package_name" != *.zip ]]; then
        package_name="$package_name.zip"
    fi

    for tool in "$cc" "$windres"; do
        if ! command -v "$tool" >/dev/null 2>&1; then
            echo "error: falta $tool; instala mingw-w64" >&2
            exit 1
        fi
    done

    if [[ "${SF_SKIP_BUILD:-0}" != "1" ]]; then
        echo "==> Compilando $triple"
        cargo build --release --locked --target "$triple" -p sf-client -p sf-server
    fi

    release="$ROOT/target/$triple/release"
    for exe in sf-client.exe sf-server.exe; do
        if [[ ! -f "$release/$exe" ]]; then
            echo "error: falta $release/$exe" >&2
            exit 1
        fi
    done

    stage="$DIST/stage-$arch"
    rm -rf "$stage"
    mkdir -p "$stage"
    cp "$release/sf-client.exe" "$release/sf-server.exe" "$stage/"
    cp "$ROOT/README.md" "$stage/README.md"
    cp -a "$ROOT/mods" "$stage/mods"
    if [[ -d "$ROOT/assets" ]]; then
        cp -a "$ROOT/assets" "$stage/assets"
    fi
    if [[ -d "$SOFTWARE_DIR" ]]; then
        mkdir -p "$stage/software"
        cp -a "$SOFTWARE_DIR/." "$stage/software/"
    fi

    cat >"$stage/LEEME.txt" <<'EOF'
Strike Fire
===========

Windows 8.1 o superior, 64 bits (paquete x86_64) o 32 bits (paquete x86).
Instala el Universal C Runtime (KB2999226) si Windows 8.1 no lo tiene.

- sf-client.exe: cliente. Se puede abrir sin servidor (modo offline) o
  conectarse desde el menú Multijugador.
- sf-server.exe: servidor autoritativo UDP en el puerto 27015.
- mods/: mods incluidos. Cada mod es una carpeta con su mod.lua.
- README.md: documentación completa.
- software/: si existe, contiene Mesa/DLLs para el modo de render por software.

Los paquetes antiguos strike-fire-windows7-*.zip no son compatibles con esta
versión y ya no se actualizan.
EOF

    # Timestamps fijos y orden estable: el zip no cambia entre empaquetados
    # del mismo contenido. Se genera con python3 para no depender de `zip`.
    python3 - "$stage" "$DIST/$package_name" <<'PY'
import os
import sys
import zipfile

stage, archive = sys.argv[1], sys.argv[2]
tmp = archive + ".tmp"
with zipfile.ZipFile(tmp, "w", compression=zipfile.ZIP_DEFLATED, compresslevel=9) as zf:
    for root, dirs, files in os.walk(stage):
        dirs.sort()
        files.sort()
        for name in files:
            full = os.path.join(root, name)
            rel = os.path.relpath(full, stage).replace(os.sep, "/")
            info = zipfile.ZipInfo(rel, date_time=(1980, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            info.external_attr = 0o644 << 16
            with open(full, "rb") as fh:
                zf.writestr(info, fh.read())
os.replace(tmp, archive)
PY

    echo "==> $DIST/$package_name ($(du -h "$DIST/$package_name" | cut -f1))"
done
