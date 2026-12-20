# Intuos Driver para Windows 11

Es el mismo controlador que en macOS, compilado para Windows. El lápiz funciona como un lápiz de Windows con presión. El táctil funciona como un touchpad con gestos, y los 4 botones de la tableta se pueden configurar. El código de los gestos es el mismo en los dos sistemas. Solo cambia la parte que habla con el sistema, que está en `src/win/` (en macOS, `src/mac/`).

## Compilar e instalar (en el propio Windows)

1. Instala las **Build Tools de Visual Studio** con la carga «Desarrollo para el escritorio con C++». Rust las usa para enlazar.
2. Instala **Rust** desde <https://rustup.rs> con las opciones por defecto.
3. Descarga el proyecto. Puede ser con `git clone https://github.com/py-qwerty/intuos-mac-driver` o con el botón «Code → Download ZIP» de GitHub.
4. En una terminal (PowerShell), dentro de la carpeta del proyecto:

   ```powershell
   cargo test
   cargo build --release
   powershell -ExecutionPolicy Bypass -File scripts/package-windows.ps1
   ```

   Queda `dist/Intuos Driver/Intuos Driver.exe` (y el mismo contenido en `dist/Intuos-Driver-Windows.zip`).
5. Abre `Intuos Driver.exe`. Aparece un icono en la **bandeja del sistema**, junto al reloj; si no lo ves, puede estar dentro de la flecha «^». Con el botón derecho se abre el menú: pausar, Ajustes, abrir al iniciar sesión y salir.

Para ver mensajes de error mientras pruebas, ejecuta la versión de depuración desde la terminal: `cargo run`. Esa versión sí muestra la consola.

No hace falta dar ningún permiso, a diferencia de macOS.

> **Si tienes instalado el driver oficial de Wacom**, ciérralo o desinstálalo antes. Los dos a la vez se pelearían por la tableta.

## Lista de pruebas

| Qué | Cómo probarlo | Qué debería pasar |
|---|---|---|
| Lápiz | Pasar el lápiz por encima sin tocar | La flecha lo sigue |
| Presión | Dibujar en Paint, Whiteboard o Krita apretando más o menos | El trazo es más grueso con más presión |
| Botones del lápiz | Botón inferior / superior | Clic derecho / clic central |
| Goma | Dar la vuelta al lápiz en una app de dibujo | Borra (si la app lo admite) |
| Un dedo | Mover | El puntero se mueve, más rápido cuanto más rápido mueves |
| Toque | Tocar y levantar | Clic (dos toques seguidos = doble clic) |
| Tocar y arrastrar | Toque y enseguida apoyar y mover | Arrastra (por ejemplo, una ventana) |
| Dos dedos | Mover arriba y abajo | Desplazamiento suave, que sigue un poco al soltar |
| Toque con dos dedos | Tocar con dos dedos | Clic derecho |
| Pellizcar | Separar o juntar dos dedos en Edge o en Fotos | Zoom (Windows lo hace como Ctrl + rueda) |
| Tres dedos ← → | Deslizar | Cambia de escritorio virtual |
| Tres dedos ↑ | Deslizar | Vista de tareas |
| Tres dedos ↓ | Deslizar | Mostrar el escritorio |
| Botones de la tableta | Pulsar cada uno | Hacen lo elegido en Ajustes → Botones (el detector muestra cuál es cuál) |
| Pintar en pantalla | Botón 1 de la tableta (o menú de la bandeja → Pintar en pantalla) | Marco de color en la pantalla y barra de herramientas arriba; el lápiz dibuja encima de todo y no hace clic en las apps |
| Herramientas | Tocar los iconos de la barra con el lápiz | Lápiz, fluorescente, láser (se desvanece), flecha, recuadro animado, foco (oscurece alrededor del lápiz) |
| Botones del lápiz al pintar | Mantener el inferior y arrastrar / el superior y arrastrar | Flecha / goma |
| Botones de la tableta al pintar | 2 / 3 / 4 (corto y largo) | Recuadro / grosor / deshacer y borrar todo |
| Captura | Icono de la cámara | PNG en *Imágenes ▸ Capturas de pantalla* (sin la barra ni el marco) y la imagen en el portapapeles (pegar en Paint o Word) |
| Zoom de pantalla | Probar con la escala de Windows al 100 % y al 150 % | La barra y los trazos se ven del mismo tamaño relativo |
| Salir del modo pintar | Botón 1 otra vez, o la ✕ de la barra | Desaparece todo y el lápiz vuelve a hacer clic |
| Salir | Menú de la bandeja → Salir | La tableta vuelve a su modo de fábrica |

## Diferencias con macOS

- **Gestos:** Windows no deja que un programa normal haga de touchpad de precisión; para eso hace falta un driver del núcleo firmado por Microsoft. Por eso los gestos se traducen a lo que Windows sí deja:
  - el scroll es rueda del ratón de alta resolución;
  - el pellizco es Ctrl + rueda;
  - los tres dedos son atajos de teclado: Win+Ctrl+←/→, Win+Tab y Win+D.

  Girar con dos dedos no hace nada en Windows.
- **Apps como administrador:** Windows no deja inyectar eventos en ventanas de programas abiertos «como administrador» (UIPI). Sobre esas ventanas, el lápiz y los gestos no funcionan.
- **Pizarra:** si algún día se compila Pizarra para Windows, el controlador le cede la tableta igual que en macOS mientras su ventana tenga el foco (mira si la ventana al frente es del proceso `pizarra.exe`).
- **Pintar en pantalla:** se dibuja con una ventana transparente por pantalla, siempre encima, que deja pasar los clics. La barra usa los iconos de [Lucide](https://lucide.dev) (en macOS, los símbolos del sistema). La captura no pide permisos y se guarda en *Imágenes ▸ Capturas de pantalla*. Las ventanas con contenido protegido (algunos vídeos) pueden salir en negro en la captura.
- **Al salir** la tableta recibe su modo de fábrica, pero no se reinicia su conexión USB, porque en Windows eso exige permisos de administrador.
