# Intuos Driver para macOS y Windows

Controlador de **espacio de usuario** (una app normal, sin extensiones del
sistema) para la tableta **Wacom Intuos PT S** (CTH-480, USB `056A:0302`) en
macOS. Hace que la tableta funcione en todo el sistema:

- **Lápiz** = ratón absoluto con presión (y goma), para dibujar en cualquier app.
- **Táctil** = trackpad: mover el puntero, tocar para hacer clic, desplazarse
  con dos dedos (con inercia), pellizcar, girar y gestos de 3 y 4 dedos.
- **4 botones** de la tableta configurables (pintar en pantalla, deshacer,
  Mission Control…).
- **Pintar en pantalla** (macOS y Windows): con el **botón 1** dibujas encima de
  todo para enseñar cosas (lápiz, fluorescente, láser, flechas, recuadros
  animados, foco y captura al portapapeles), y con el mismo botón sales.

Vive en la **barra de menús** (no tiene icono en el Dock) y está escrito en Rust.

> **¿Windows 11?** El mismo controlador funciona también en Windows, con un icono
> en la bandeja del sistema. Para instalarlo y probarlo, lee
> [docs/windows.md](docs/windows.md). El código común (gestos, lápiz, ajustes,
> ventana) está en `src/` y `src/app/`; lo de cada sistema, en `src/mac/` y
> `src/win/`.

## Instalar

Hace falta macOS 13 o posterior y tener [Rust](https://rustup.rs) instalado.

```sh
scripts/bundle.sh
```

Eso compila en modo release y crea `dist/Intuos Driver.app`. Arrástrala a
`/Aplicaciones` (o déjala donde quieras) y ábrela. Aparecerá un icono de una
tableta con un lápiz en la barra de menús.

### Dar el permiso de Accesibilidad

La primera vez se abre una ventana que lo explica. En resumen:

1. Pulsa **«Abrir Ajustes del Sistema y dar el permiso»**.
2. En *Ajustes del Sistema ▸ Privacidad y seguridad ▸ Accesibilidad*, activa
   el interruptor de **Intuos Driver**.
3. Vuelve a la app: en cuanto detecta el permiso, empieza a funcionar sola.

¿Por qué hace falta? Porque el controlador "fabrica" movimientos del puntero,
clics, desplazamiento y gestos para todas las apps, y macOS solo deja hacer
eso a las apps que tú autorizas.

> **Tras recompilar puede hacer falta volver a dar el permiso.** La app se
> firma "ad-hoc" (sin certificado de desarrollador), así que macOS identifica
> cada compilación por su contenido exacto. Si recompilas y deja de funcionar
> (o sigue saliendo la ventana del permiso aunque el interruptor esté
> activado), quita **Intuos Driver** de la lista de Accesibilidad con el botón
> «−» y vuelve a añadirla. También vale este comando, que borra el permiso
> antiguo para que la app lo pida de nuevo:
>
> ```sh
> tccutil reset Accessibility io.github.py-qwerty.intuos-mac-driver
> ```

### El menú

| Elemento | Qué hace |
| --- | --- |
| *Estado* (primera línea) | Tableta conectada · Buscando la tableta… · En pausa · Cedida a Pizarra · Tableta ocupada por otra app · Falta el permiso de Accesibilidad |
| Pintar en pantalla | Entra o sale del modo pintar (lo mismo que el botón 1). |
| Pausar / Activar el controlador | En pausa la tableta vuelve a ser un ratón normal. El icono cambia a una tableta con el símbolo de pausa. |
| Ajustes… | Abre la ventana de Ajustes. Cerrarla solo la oculta. |
| Abrir al iniciar sesión | Arranca el controlador al encender el Mac. |
| Dar permiso de Accesibilidad… | Solo aparece si falta el permiso. |
| Salir | Suelta la tableta (la deja en modo ratón) y termina. |

### Ajustes

- **Lápiz**: pantalla a la que corresponde la tableta, mantener la proporción,
  zona de la tableta (un dibujo que se arrastra), botones laterales, curva de
  presión y umbral de clic.
- **Táctil**: velocidad, aceleración, toques, desplazamiento, inercia, gestos
  y rechazo de palma.
- **Botones de la tableta**: qué hace cada uno, con un **detector** que
  ilumina el botón que estás pulsando para saber cuál es cuál.
- **General**: ceder la tableta a Pizarra, abrir al iniciar sesión, pausa.

Los cambios se aplican al instante y se guardan solos en
`~/Library/Application Support/IntuosMacDriver/config.json`. Los atajos de
teclado a medida (`Keys`) de momento solo se pueden poner editando ese fichero.

### Pintar en pantalla

Pulsa el **botón 1** de la tableta (o elige *Pintar en pantalla* en el menú):
aparece un marco de color alrededor de la pantalla y lo que dibujes con el
lápiz se queda pintado **encima de todo** (apps, barra de menús, pantalla
completa). Sirve para enseñar cosas en una presentación, una clase o al
compartir pantalla. La punta **no hace clic** mientras pintas, pero el
puntero sigue al lápiz; el táctil funciona como siempre.

**Herramientas** (en la barra de arriba, que se pulsa con el lápiz):

| | Qué hace |
| --- | --- |
| Lápiz | Trazo con el grosor según la presión. |
| Fluorescente | Trazo ancho y semitransparente, para subrayar sin tapar. |
| Puntero láser | El trazo brilla y se desvanece solo al segundo: señalar sin tener que borrar. |
| Flecha | Arrastra desde el origen hasta lo que quieres señalar. |
| Recuadro | Arrastra de esquina a esquina: el borde se mueve y, al soltar, late dos veces. |
| Foco | Oscurece la pantalla salvo un círculo alrededor del lápiz. |
| Colores · grosor | Rojo, azul, verde y amarillo; fino, medio y grueso. |
| Deshacer · borrar todo | |
| Captura | Guarda un PNG de la pantalla con lo pintado (en macOS, donde guarda las capturas, normalmente el Escritorio; en Windows, en *Imágenes ▸ Capturas de pantalla*) y lo **copia al portapapeles**. |
| Salir | Como el botón 1. |

La barra se ve tenue cuando el lápiz está lejos y entera al acercarlo o al
cambiar algo (en Ajustes se puede hacer que solo aparezca entonces).

**Botones** mientras pintas:

| Botón | Qué hace |
| --- | --- |
| Lateral inferior del lápiz (mantener) | Dibujar flechas. |
| Lateral superior del lápiz (mantener) | Goma: borra lo que toques. |
| Botón 2 de la tableta | Recuadro (otra vez: vuelve a la herramienta de antes). |
| Botón 3 de la tableta | Grosor: fino → medio → grueso. |
| Botón 4 de la tableta | Deshacer; mantenido, borrar todo. |
| Botón 1 de la tableta | Salir (lo dibujado desaparece). |

También se sale solo al pausar el controlador o al cederle la tableta a
Pizarra. En *Ajustes ▸ Pintar en pantalla* se eligen el grosor y el color con
los que empieza y cuándo se ve la barra. La acción *Pintar en pantalla
(entrar / salir)* se puede poner en otro botón o en un botón del lápiz.

> **En macOS, la captura necesita el permiso de Grabación de pantalla.** La primera vez
> macOS lo pide (y se abre ese panel de Ajustes del Sistema): actívalo para
> **Intuos Driver** y vuelve a pulsar la cámara. Como con Accesibilidad, al
> recompilar puede hacer falta quitarlo y volver a darlo.

## Cómo funciona por dentro

La tableta tiene dos "interfaces" USB: una para el lápiz y otra para el táctil
y los botones. Al enchufarla está en **modo ratón** (macOS la ve como un ratón
corriente). El controlador la pasa a **modo Wacom** para recibir coordenadas
absolutas, presión y cada dedo por separado, lo traduce y se lo entrega a
macOS como eventos sintéticos. Al pausar o salir la deja **como recién
enchufada**: le manda el modo de fábrica (feature report `02 01`) y pide a macOS
que reinicie su conexión USB (`USBDeviceReEnumerate`, en `src/mac/usb_reset.c`),
que es lo mismo que desenchufarla y volver a enchufarla, pero por software y sin
permisos de administrador. Cuando la cede a Pizarra no la reinicia: Pizarra la
pone en su modo.

```
   Wacom Intuos PT S (USB)
     │ interfaz 0: lápiz            │ interfaz 1: táctil y botones
     ▼                              ▼
┌──────────────┐              ┌──────────────┐
│ hilo lector  │              │ hilo lector  │    mac/device.rs
│  (hid-if0)   │              │  (hid-if1)   │    (cada lectura bloquea,
└──────┬───────┘              └──────┬───────┘     por eso hay dos hilos)
       │        Packet (canal mpsc)  │
       └──────────────┬──────────────┘
                      ▼
            ┌───────────────────┐   cada paquete, o cada 8 ms si no llega nada
            │   hilo "motor"    │   mac/app.rs
            │                   │
            │  Engine::packet ──┼─► núcleo sin macOS: protocol, pen,
            │  Engine::tick     │   trackpad, buttons  →  lista de Out
            │                   │
            │  Injector::post ──┼─► mac/inject.rs: Out → CGEvent ─► macOS
            └─────────▲─────────┘
                      │  Shared: ajustes, pantallas, permiso, pausa,
                      │  «Pizarra con el foco», datos en vivo (atómicos y Mutex)
            ┌─────────┴─────────┐
            │  hilo principal   │   main.rs, mac/tray.rs, mac/ui.rs, mac/sys.rs
            │                   │
            │  · icono y menú de la barra de menús
            │  · ventana de Ajustes (egui)
            │  · "vigilante" (4 veces por segundo): permiso de Accesibilidad,
            │    pantallas, ¿Pizarra al frente?, guardar ajustes, poner el menú al día
            └───────────────────┘

   + un hilo que espera Ctrl+C / kill para hacer un apagado ordenado
```

Ideas clave:

- **El núcleo no sabe nada de macOS.** `Engine` recibe bytes y devuelve una
  lista de `Out` («mueve el puntero», «pulsa el botón»…). Por eso se puede
  probar con tests y con capturas reales (`captures/`) sin tocar el sistema.
- **Un solo sitio decide si se coge la tableta**: `Shared::should_run()`. Es
  cierto solo si hay permiso, no hay pausa y no se está cediendo a Pizarra.
  El motor mira ese valor en cada vuelta; cuando pasa a falso suelta todo lo
  que estuviera pulsado (`Engine::release_all`) y devuelve la tableta a modo
  ratón (`Control::set_wanted(false)`).
- **Apagado ordenado.** Al salir por el menú, con ⌘Q, con Ctrl+C / `kill`, al
  cerrar sesión o si el programa falla, se llama a `Shared::shutdown()`: suelta
  los botones, guarda los ajustes y deja la tableta en modo ratón. Así no hay
  que desenchufarla para que vuelva a funcionar.
- **La pantalla del lápiz** sale de `CGGetActiveDisplayList` y se vuelve a
  calcular cada segundo, por si conectas o mueves un monitor.

El protocolo USB está explicado en [`docs/protocolo.md`](docs/protocolo.md).

## Convivencia con Pizarra

Pizarra (`io.github.py-qwerty.pizarra`) es otra
app que usa esta misma tableta, y la abre **en exclusiva**. Las dos no pueden
tenerla a la vez, así que con «Ceder la tableta a Pizarra» activado (lo está
por defecto) se la queda la app que tiene el foco:

- cuando Pizarra pasa al frente, el controlador suelta la tableta y el menú
  dice **«Cedida a Pizarra»**;
- cuando cambias a otra app (o cierras Pizarra), Pizarra la suelta y el
  controlador la recupera: la tableta sigue funcionando como siempre aunque
  Pizarra siga abierta detrás.

El controlador se entera con el aviso de macOS «otra app ha pasado al frente»
(`NSWorkspaceDidActivateApplicationNotification`) y, por si acaso, lo
comprueba en cada tic del vigilante. Pizarra, por su parte, solo abre la
tableta mientras su ventana tiene el foco.

Si desactivas la opción y abres Pizarra, la que llegue segunda verá la tableta
ocupada (el menú dirá «Tableta ocupada por otra app»).

## Desarrollo

```sh
cargo test                       # tests del núcleo
cargo run -- --demo --ajustes    # ver la ventana de Ajustes sin tocar la tableta
cargo run -- --help              # todas las opciones
```

- `--sin-tableta`: no abre la tableta ni manda eventos.
- `--demo`: lo mismo y, además, no exige el permiso de Accesibilidad.
- `--ajustes`: abre la ventana de Ajustes al arrancar.

Con `cargo run` el permiso de Accesibilidad se le pide a la app desde la que
lo lanzas (Terminal, tu editor…), y «Abrir al iniciar sesión» no está
disponible: para eso hace falta el `.app`.

## Limitaciones

- Solo se ha hecho para la **Intuos PT S (CTH-480)**. Otros modelos usan otros
  identificadores y, a veces, otro protocolo.
- No puede funcionar a la vez que el controlador oficial de Wacom ni que otra
  app que abra la tableta en exclusiva.
- Los eventos son sintéticos: funcionan en las apps, pero no en sitios
  protegidos por macOS (la ventana de inicio de sesión, los diálogos de
  contraseña del sistema).
- La acción «Pausar / reanudar el controlador» puesta en un botón de la
  tableta sirve para **pausar**; para reanudar hay que usar el menú, porque en
  pausa la tableta está en modo ratón y sus botones no llegan al controlador.
- Sin certificado de desarrollador, el permiso de Accesibilidad hay que
  volver a darlo tras cada recompilación (ver arriba).
- Si el programa muere de golpe (`kill -9`, un corte de luz), no le da tiempo
  a devolver la tableta a modo ratón: desenchúfala y vuelve a enchufarla, o
  abre y cierra el controlador.

## Licencia

MIT. Ver [`LICENSE`](LICENSE).

Los iconos de la barra de pintar en Windows son de [Lucide](https://lucide.dev)
(licencia ISC, ver [`assets/icons/lucide/LICENSE`](assets/icons/lucide/LICENSE)).
