#!/bin/sh
# Compila el controlador en modo release y lo empaqueta como
# «dist/Intuos Driver.app» (macOS), firmado "ad-hoc".
#
# Uso:  scripts/bundle.sh
#
# ¿Por qué un .app y no el ejecutable suelto? Porque macOS asocia el permiso
# de Accesibilidad y «Abrir al iniciar sesión» a una app con identificador y
# firma, no a un fichero cualquiera.
set -e
cd "$(dirname "$0")/.."

NAME="Intuos Driver"
BIN=intuos-mac-driver
ID=io.github.py-qwerty.intuos-mac-driver
# La versión se lee de Cargo.toml (la primera línea «version = "…"»).
VERSION=$(sed -n 's/^version *= *"\(.*\)"/\1/p' Cargo.toml | head -1)
APP="dist/$NAME.app"

cargo build --release

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "target/release/$BIN" "$APP/Contents/MacOS/$BIN"

# --- Icono: el propio programa lo dibuja (1024 px) y aquí se reduce a los
# tamaños que pide macOS y se convierte a .icns. ---
ICONSET=$(mktemp -d)/AppIcon.iconset
mkdir -p "$ICONSET"
"target/release/$BIN" --icono "$ICONSET/icon_512x512@2x.png"
for size in 16 32 128 256 512; do
  double=$((size * 2))
  sips -z "$size" "$size" "$ICONSET/icon_512x512@2x.png" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  if [ "$size" != 512 ]; then
    sips -z "$double" "$double" "$ICONSET/icon_512x512@2x.png" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
  fi
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$ICONSET")"

# --- Info.plist: la "ficha" de la app. LSUIElement = sin icono en el Dock
# (solo vive en la barra de menús). ---
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>$NAME</string>
  <key>CFBundleDisplayName</key><string>$NAME</string>
  <key>CFBundleIdentifier</key><string>$ID</string>
  <key>CFBundleExecutable</key><string>$BIN</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleDevelopmentRegion</key><string>es</string>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

# --- Firma "ad-hoc" (sin certificado): basta para que macOS trate la app
# como una unidad y le pueda asociar el permiso de Accesibilidad. ---
codesign --force --deep -s - "$APP"

echo "Listo: $APP"
echo "Recuerda: al ser una firma ad-hoc, cada vez que recompiles macOS la verá"
echo "como una app distinta y habrá que quitar y volver a dar el permiso de"
echo "Accesibilidad (mira el README)."
