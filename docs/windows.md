# Intuos Driver para Windows 11

Es el mismo controlador que en macOS, compilado para Windows. El lápiz funciona como un lápiz de Windows con presión. El táctil funciona como un touchpad con gestos, y los 4 botones de la tableta se pueden configurar. El código de los gestos es el mismo en los dos sistemas. Solo cambia la parte que habla con el sistema, que está en `src/win/` (en macOS, `src/mac/`).

## Instalar

1. Descarga `Intuos-Driver-Windows.zip`. Lo genera GitHub Actions: pestaña **Actions** → la última ejecución → **Artifacts**.
2. Descomprímelo donde quieras, por ejemplo en `Documentos\Intuos Driver`.
3. Abre `Intuos Driver.exe`.
   - Windows SmartScreen puede avisar de que es un programa sin firmar. Pulsa «Más información» → «Ejecutar de todas formas».
4. Aparece un icono en la **bandeja del sistema**, junto al reloj. Si no lo ves, puede estar escondido dentro de la flecha «^». Con el botón derecho se abre el menú: pausar, Ajustes, abrir al iniciar sesión y salir.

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
| Salir | Menú de la bandeja → Salir | La tableta vuelve a su modo de fábrica |

## Diferencias con macOS

- **Gestos:** Windows no deja que un programa normal haga de touchpad de precisión; para eso hace falta un driver del núcleo firmado por Microsoft. Por eso los gestos se traducen a lo que Windows sí deja:
  - el scroll es rueda del ratón de alta resolución;
  - el pellizco es Ctrl + rueda;
  - los tres dedos son atajos de teclado: Win+Ctrl+←/→, Win+Tab y Win+D.

  Girar con dos dedos no hace nada en Windows.
- **Apps como administrador:** Windows no deja inyectar eventos en ventanas de programas abiertos «como administrador» (UIPI). Sobre esas ventanas, el lápiz y los gestos no funcionan.
- **Pizarra:** si algún día se compila Pizarra para Windows, el controlador le cede la tableta igual que en macOS (busca el proceso `pizarra.exe`).
- **Al salir** la tableta recibe su modo de fábrica, pero no se reinicia su conexión USB, porque en Windows eso exige permisos de administrador.
