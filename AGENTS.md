# Rowlark

## Instalador al terminar

Antes de dar por terminado cualquier trabajo en este repositorio, genera el instalador local de macOS con los cambios del turno mediante `APPLE_SIGNING_IDENTITY=- ./scripts/package-macos.sh`.

Ejecuta `hdiutil verify` sobre el DMG recién generado en `target/release/bundle/dmg/` e incluye un enlace directo al archivo en la respuesta final.
