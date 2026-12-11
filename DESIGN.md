---
name: Rowlark
description: Cliente de bases de datos para macOS con explorador persistente y una cuadrícula compacta.
colors:
  primary: "#7448a6"
  primary-dark: "#c7a2ef"
  accent: "#6a4298"
  accent-dark: "#c9a7f1"
  accent-text: "#5b3488"
  accent-text-dark: "#dfc7fa"
  accent-on: "#fff"
  accent-on-dark: "#241735"
  surface: "#faf9fc"
  surface-dark: "#19171e"
  surface-deep: "#f5f2f8"
  surface-deep-dark: "#16141b"
  panel: "#f1eef5"
  panel-dark: "#201d26"
  titlebar: "#eeeaf2"
  titlebar-dark: "#24202b"
  raised: "#fff"
  raised-dark: "#292431"
  hover: "#eee9f4"
  hover-dark: "#292433"
  selected: "#e8def6"
  selected-dark: "#342a45"
  selection: "#dac6f5"
  selection-dark: "#49365f"
  input: "#faf8fc"
  input-dark: "#27222f"
  border: "#dfd9e7"
  border-dark: "#322c3b"
  border-strong: "#d3cada"
  border-strong-dark: "#493e54"
  text: "#231d2b"
  text-dark: "#f1edf6"
  text-secondary: "#51485e"
  text-secondary-dark: "#c9c0d3"
  text-muted: "#64596f"
  text-muted-dark: "#a99db5"
  muted-decor: "#84788e"
  muted-decor-dark: "#877a94"
  badge-green: "#e0efe8"
  badge-green-dark: "#243a32"
  green: "#256548"
  green-dark: "#9bd4b2"
  badge-blue: "#e3eaf9"
  badge-blue-dark: "#29364e"
  blue: "#365383"
  blue-dark: "#adcbfc"
  badge-yellow: "#f3ead7"
  badge-yellow-dark: "#3c3323"
  yellow: "#765520"
  yellow-dark: "#e0bc79"
  badge-red: "#f7e4ea"
  badge-red-dark: "#422b38"
  red: "#943d59"
  red-dark: "#e5a5ba"
typography:
  headline:
    fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif'
    fontSize: "27px"
    fontWeight: 660
    lineHeight: 1.05
    letterSpacing: "-.035em"
  title:
    fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif'
    fontSize: "15px"
    fontWeight: 650
    letterSpacing: "-.025em"
  body:
    fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif'
    fontSize: "13px"
    lineHeight: 1.45
  control:
    fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif'
    fontSize: "12px"
    fontWeight: 570
  cell:
    fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif'
    fontSize: "12px"
  label:
    fontFamily: '-apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif'
    fontSize: "11px"
    fontWeight: 600
  mono:
    fontFamily: '"SF Mono", ui-monospace, Menlo, Monaco, Consolas, monospace'
    fontSize: "11px"
rounded:
  segment-item: "5px"
  field: "6px"
  control: "7px"
  group: "8px"
  object-mark: "11px"
  dialog: "13px"
  pill: "20px"
spacing:
  xs: "4px"
  sm: "6px"
  md: "8px"
  lg: "12px"
  xl: "15px"
components:
  button-primary:
    backgroundColor: "{colors.primary}"
    textColor: "{colors.accent-on}"
    typography: "{typography.control}"
    rounded: "{rounded.control}"
    padding: "0 12px"
    height: "34px"
  button-primary-hover:
    backgroundColor: "{colors.accent}"
  button-secondary:
    backgroundColor: "{colors.input}"
    textColor: "{colors.text-secondary}"
    typography: "{typography.control}"
    rounded: "{rounded.control}"
    padding: "0 12px"
    height: "34px"
  button-secondary-hover:
    backgroundColor: "{colors.hover}"
    textColor: "{colors.text}"
  button-icon:
    textColor: "{colors.text-muted}"
    rounded: "{rounded.control}"
    height: "30px"
    width: "30px"
  button-danger:
    backgroundColor: "{colors.badge-red}"
    textColor: "{colors.red}"
    typography: "{typography.control}"
    rounded: "{rounded.control}"
    padding: "0 12px"
    height: "34px"
  search:
    backgroundColor: "{colors.surface-deep}"
    textColor: "{colors.text}"
    rounded: "{rounded.control}"
    padding: "0 7px 0 9px"
    height: "34px"
  input:
    backgroundColor: "{colors.input}"
    textColor: "{colors.text}"
    typography: "{typography.body}"
    rounded: "{rounded.field}"
    padding: "0 8px"
    height: "33px"
  tree-object:
    textColor: "{colors.text-secondary}"
    rounded: "{rounded.field}"
    padding: "0 8px"
    height: "30px"
  tree-object-selected:
    backgroundColor: "{colors.selected}"
    textColor: "{colors.accent-text}"
  segment:
    backgroundColor: "{colors.panel}"
    rounded: "{rounded.control}"
    padding: "2px"
  segment-active:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.text}"
    rounded: "{rounded.segment-item}"
    padding: "4px 8px"
  dialog:
    backgroundColor: "{colors.raised}"
    textColor: "{colors.text}"
    rounded: "{rounded.dialog}"
  grid-header:
    backgroundColor: "{colors.panel}"
    textColor: "{colors.text}"
    height: "37px"
  grid-row:
    textColor: "{colors.text-secondary}"
    typography: "{typography.cell}"
    height: "34px"
  grid-row-selected:
    backgroundColor: "{colors.selected}"
    textColor: "{colors.text}"
---

# Design System: Rowlark

## Overview

**Creative North Star: "Mesa de datos en lavanda"**

La cuadrícula es la superficie de trabajo. El explorador, las pestañas y el inspector rodean los datos con controles compactos y separaciones claras. El título identifica la tabla y los metadatos conservan un peso visual discreto.

El sistema combina capas ciruela desaturadas, tipografía del sistema y lavanda para señalar dónde está el usuario y qué acción tiene prioridad. El tema claro y el oscuro comparten jerarquía, densidad y asignación del color. La pluma geométrica ocupa un lugar fijo junto al nombre de Rowlark.

**Key Characteristics:**

- Explorador a la izquierda y cuadrícula como centro de la ventana.
- Selección lavanda, superficies ciruela y separadores finos.
- Numerales tabulares, claves monoespaciadas y estados con texto.

## Colors

La paleta se organiza en pares claro y oscuro. Cada clave con sufijo `-dark` es la contraparte oscura de su rol.

### Primary

- **Lavanda activa (`primary`, `accent`, `accent-on`).** Identifica el botón principal, su estado al pasar el puntero, el foco y la línea superior de la pestaña activa.
- **Tinta lavanda (`accent-text`).** Marca nombres de objetos seleccionados, claves primarias y acciones activas.
- **Lavanda de selección (`selected`, `selection`).** El primer tono llena filas, objetos y marcas seleccionadas. El segundo identifica la selección de texto.

### Neutral

- **Ciruela de fondo (`surface`, `surface-deep`, `panel`, `titlebar`).** Distingue contenido, alternancia de filas y barras de herramientas, explorador e inspector, y barras de ventana.
- **Superficies de control (`raised`, `input`, `hover`).** Fondo de diálogos y menús, fondo de campos y realce al pasar el puntero.
- **Tinta y divisiones (`text`, `text-secondary`, `text-muted`, `muted-decor`, `border`, `border-strong`).** Jerarquizan títulos, celdas, metadatos, iconos secundarios y límites de regiones.

### Estados

- **Verde, azul, ámbar y rosa (`green`, `blue`, `yellow`, `red`).** Se aplican con sus fondos `badge-*` a estados y avisos. Azul y ámbar distinguen también motores en el explorador. Ámbar marca claves y favoritos.

**Regla de selección lavanda.** Identifica la fila o el objeto activo con relleno tonal. Usa la línea de acento para la pestaña activa y el contorno para el foco de teclado.

## Typography

La tipografía de sistema mantiene una voz común en barras, formularios y celdas. La pila monoespaciada identifica valores y referencias que se leen carácter a carácter.

- **Titular.** El nombre del objeto usa la escala `headline` y se trunca con puntos suspensivos cuando falta espacio.
- **Marca.** Rowlark usa la escala `title`. Las cabeceras internas y los controles usan cuerpo compacto.
- **Datos y metadatos.** Texto de celdas a 12 px. Índices, claves, cifras y valores estructurados usan monoespaciada a 11 px. Tipos de columna y ciertos atajos usan 9 px.
- **Cifras.** Alineación a la derecha para valores numéricos. Numerales tabulares en la cuadrícula, la paginación y el tiempo de consulta.

## Layout

La ventana combina una barra de título (54 px), un área de trabajo flexible y una barra de estado (28 px). El explorador ocupa 244 px de ancho, con búsqueda fija y árbol desplazable. La zona de contenido crece, con pestañas de 40 px y desplazamiento horizontal cuando se acumulan.

La cuadrícula conserva un ancho mínimo de 650 px, una cabecera fija de 37 px y filas de 34 px. El inspector lateral ocupa hasta 275 px o el 36 % del contenido y tiene su propio desplazamiento. La selección de una fila muestra sus campos completos en el inspector.

A 950 px o menos, el explorador se estrecha a 210 px y se ocultan métricas secundarias de las consultas. A 780 px o menos, el explorador pasa a 190 px, se oculta la etiqueta de entorno en la cabecera SQL y se compacta Exportar.

## Elevation & Depth

La ventana usa capas tonales y bordes de 1 px para separar regiones. El diálogo modal combina la superficie elevada, un velo ciruela sobre la ventana y una sombra difusa. La línea interior superior de la pestaña activa indica selección.

**Regla de profundidad modal.** Reserva la sombra difusa exterior para el diálogo. En explorador, cuadrícula y menús, delimita cada región con tono o borde.

## Shapes

Los radios pequeños suavizan campos, botones y agrupaciones. Los diálogos y la marca del objeto usan radios mayores.

La pluma de la barra de título procede de una imagen generada con ImageGen. [PNG de la barra](src/assets/generated/rowlark-icon.png), [PNG del paquete](src-tauri/icons/icon.png), [ICNS de macOS](src-tauri/icons/icon.icns).

## Components

### Botones

El botón principal usa relleno lavanda y texto de alto contraste para acciones como guardar una conexión o ejecutar SQL. El secundario usa borde y fondo de campo. Las herramientas de icono tienen superficie transparente en reposo y etiqueta accesible. Al pasar el puntero cambia el tono y, según la variante, el borde o el texto. El foco de teclado tiene un contorno de 2 px. El estado deshabilitado reduce la opacidad. Las transiciones duran 140 ms y respetan la preferencia de movimiento reducido.

### Campos

Los campos de formulario tienen altura uniforme y fondo de entrada. La búsqueda del explorador reúne icono, campo y atajo en un contorno común, que toma color lavanda al recibir foco.

### Navegación

En el árbol, cada nivel de conexión, esquema y objeto se distingue por sangría e icono. El objeto activo mantiene fondo lavanda y texto reforzado. Las pestañas repiten icono y nombre. La activa toma el fondo del área de contenido y una línea lavanda superior. El selector Datos/Estructura usa un fondo elevado para la vista activa.

### Cuadrícula e inspector

La cabecera muestra nombre y tipo de columna. Las filas alternan dos superficies próximas y mantienen los divisores visibles. Los textos largos conservan una sola línea en la tabla. El inspector agrupa nombre, tipo y valor, con salto de línea para textos largos y formato monoespaciado para valores estructurados.

### Estados y diálogo

Los avisos aplican la misma familia de color a un icono y a un mensaje legible. El diálogo agrupa título, contenido y acciones con separadores, cabecera y pie fijos mientras se desplaza el formulario.

## Do's and Don'ts

### Do

- Usa el lavanda para selección, foco y acciones principales.
- Mantén la alineación de cifras entre filas y conserva el tipo junto al nombre de columna.
- Acompaña los colores de estado con texto visible.

### Don't

- Evita sombras o tarjetas entre la cuadrícula y sus controles.
- Evita expandir las filas para mostrar valores largos. Muéstralos completos en el inspector.
