# Inyección de eventos en Windows

Este documento explica cómo `src/win/inject.rs` convierte cada `Out` del
núcleo en eventos reales de Windows, por qué se ha elegido cada técnica, qué
limitaciones tiene y en qué se diferencia de macOS (`docs/inyeccion.md`).

> **Estado:** el código se ha escrito en un Mac. La lógica y el traductor
> están probados con tests; las llamadas a Windows se han comprobado contra
> las declaraciones del crate `windows-sys`, pero **todavía no se ha ejecutado
> en un Windows real**. Al final hay una lista de lo que falta por probar.

## La idea en una frase

En macOS todo es un `CGEvent`. En Windows hay **dos puertas** distintas para
meter eventos en el sistema, y usamos las dos:

| Puerta | Para qué | Desde cuándo existe |
|---|---|---|
| `SendInput` | Ratón (mover, botones, rueda) y teclado | Siempre |
| `InjectSyntheticPointerInput` | Lápiz de verdad, con presión | Windows 10 versión 1809 |

Las dos son funciones de `user32.dll`. Lo que inyectan entra por abajo del
todo, así que las apps lo reciben como si viniera de un dispositivo real.

## Organización del código

| Fichero | Qué hace | ¿Compila en el Mac? |
|---|---|---|
| `src/win/inject.rs` | `Injector`: la cara pública (`new`, `post`…). | Solo la parte sin Windows |
| `src/win/inject/logic.rs` | Lógica pura con tests: atajos, tabla de teclas Mac → Windows, acumuladores, regla del deslizamiento, coordenadas, estados del lápiz. | Sí |
| `src/win/inject/driver.rs` | El traductor: recibe un `Out` y decide qué órdenes mandar. No llama a Windows; habla con un "backend". Con tests. | Sí |
| `src/win/inject/sys.rs` | El backend de verdad: las llamadas a Windows. Lo único con `unsafe`. | No |

¿Por qué tanta separación? Porque así casi todo se puede probar sin Windows.
`driver.rs` no sabe si al otro lado está Windows o un backend de mentira que
solo apunta lo que le piden; los tests usan el de mentira y comprueban cosas
como "un pellizco manda Ctrl, rueda y *siempre* suelta Ctrl".

API pública: `Injector::new()`, `Injector::post(&mut self, &Out)`,
`has_permission()` (también como `Injector::has_permission()`), y además
`Injector::with_options(Options)`, `Injector::keep_alive()`,
`Injector::pen_is_native()` e `Injector::release_all()`.

Dependencia: el crate oficial de Microsoft `windows-sys` (la versión "cruda":
solo declaraciones). Se declara solo para Windows en `Cargo.toml`, con las
partes ("features") que hacen falta.

## Permisos y la barrera de los administradores (UIPI)

En Windows **no hay que pedir ningún permiso** para inyectar eventos; por eso
`has_permission()` devuelve siempre `true` (existe para que el resto del
programa sea igual que en macOS).

La única barrera se llama **UIPI** (*User Interface Privilege Isolation*): un
programa normal no puede inyectar eventos en ventanas de un programa que se
ejecuta **como administrador**. En la práctica: si la ventana de delante es
el Administrador de tareas, un instalador o un juego lanzado "como
administrador", el lápiz y los gestos dejan de funcionar *sobre esa ventana*
(y vuelven al cambiar a otra). Windows no da error en `SendInput`; en el
lápiz sí, y el controlador lo avisa una vez por la consola.

Soluciones posibles (ninguna hecha): ejecutar el controlador como
administrador, o firmarlo e instalarlo con el permiso especial `uiAccess`.

Otros sitios donde no se puede inyectar: la pantalla de bloqueo y el aviso
de "¿Quieres permitir que esta aplicación haga cambios?" (el "escritorio
seguro"). Tampoco se pueden inyectar Ctrl+Alt+Supr ni Win+L.

## Coordenadas

`Out` usa coordenadas con el origen arriba a la izquierda de la pantalla
principal. En Windows el núcleo trabajará en **píxeles físicos** del
"escritorio virtual" (el rectángulo que envuelve todas las pantallas), porque
el proceso se declarará *DPI-aware per-monitor v2*. Eso significa "sé que cada
pantalla puede tener una escala distinta; dame píxeles de verdad, no los
escales por mí". Así, `x` e `y` se pasan tal cual.

Si hay una pantalla a la izquierda o encima de la principal, sus coordenadas
son **negativas**. Es normal.

### Coordenadas "normalizadas" de `SendInput`

El lápiz sintético acepta píxeles. `SendInput`, para posiciones absolutas, no:
quiere un número de **0 a 65535**, donde 0 es el borde izquierdo (o superior)
del escritorio virtual y 65535 el derecho (o inferior). Se usan las banderas
`MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK` (sin la segunda, el 0..65535
sería solo la pantalla principal).

Windows deshace la cuenta con una división entera, así que hay que tener
cuidado con los redondeos para acabar en el píxel exacto. La función
`VirtualScreen::normalize` apunta al *centro* del píxel:

```
normalizado = (píxel − origen + 0,5) × 65536 / tamaño
```

Hay un test que comprueba que, deshaciendo la cuenta como Windows, se vuelve
al mismo píxel en varios tamaños de escritorio.

## 1. Lápiz

### La técnica: un lápiz sintético

Al arrancar se crea un dispositivo de mentira:

```
CreateSyntheticPointerDevice(PT_PEN, 1, POINTER_FEEDBACK_DEFAULT)
```

(`PT_PEN` = es un lápiz; `1` = un solo contacto a la vez;
`POINTER_FEEDBACK_DEFAULT` = que Windows muestre su indicador de lápiz).
Después, cada "fotograma" del lápiz se manda con
`InjectSyntheticPointerInput`, que recibe una estructura `POINTER_TYPE_INFO`
con dentro una `POINTER_PEN_INFO`:

| Campo | Valor |
|---|---|
| `pointerInfo.pointerType` | `PT_PEN` |
| `pointerInfo.pointerFlags` | El estado (tabla siguiente) |
| `pointerInfo.ptPixelLocation` | `x`, `y` en píxeles |
| `penMask` | `PEN_MASK_PRESSURE \| PEN_MASK_TILT_X \| PEN_MASK_TILT_Y` ("estos campos llevan dato") |
| `pressure` | 0..1024 (la presión 0..1 de `Out` × 1024) |
| `tiltX`, `tiltY` | Inclinación en grados, −90..90 (la CTH-480 no la mide: siempre 0) |
| `penFlags` | Goma y botón lateral (más abajo) |

El resto de campos se dejan a cero y los rellena Windows.

¿Por qué así y no como un ratón? Porque de esta forma las apps reciben un
lápiz **de verdad** (mensajes `WM_POINTER`, Windows Ink): hay presión, la
goma borra, y funciona en Krita, OneNote, la Recortes, el navegador, etc. Con
un ratón solo habría clics.

### Estados

| Lo que pasa | `pointerFlags` |
|---|---|
| Flotando cerca (*hover*) | `INRANGE \| UPDATE` |
| La punta toca | `INRANGE \| INCONTACT \| DOWN` |
| Trazo (sigue tocando) | `INRANGE \| INCONTACT \| UPDATE` |
| La punta se levanta | `UP` |
| Se aleja estando flotando | `UPDATE` (sin `INRANGE`) |

Un detalle: `UP` sin `INRANGE` significa para Windows "se levanta **y** se va
de rango". El lápiz en realidad sigue flotando, pero no importa: el siguiente
movimiento manda un *hover* y vuelve a entrar. Se ha preferido así porque es
la combinación más usada y probada por otros programas.

Si el núcleo manda un toque sin haber mandado antes un movimiento, se añade
un *hover* justo antes, para que Windows vea llegar el lápiz.

Todo esto lo decide `PenTracker` (en `logic.rs`), que es una pequeña máquina
de estados con tests.

### La goma

Con el otro extremo del lápiz, un lápiz real marca `PEN_FLAG_INVERTED`
("está al revés") mientras flota y añade `PEN_FLAG_ERASER` ("borrando")
cuando toca. Se hace igual. Las apps de dibujo cambian solas a la goma.

### Los botones laterales (decisión)

Windows tiene su propia idea del botón lateral (`PEN_FLAG_BARREL`): *por sí
solo no hace nada*; solo convierte el siguiente toque en un clic derecho. Eso
es distinto de lo que hace el controlador de Wacom (y nuestro controlador en
macOS), donde pulsar el botón lateral **flotando** ya es un clic derecho.

Para que se comporte igual que en macOS se ha decidido:

- **Botón lateral pulsado mientras el lápiz flota** → se manda como **botón
  de ratón** con `SendInput`, en la posición del lápiz. Mientras siga
  pulsado, el lápiz entero funciona en "modo ratón": moverlo arrastra con ese
  botón y la punta es el botón izquierdo. Antes de empezar se retira el lápiz
  sintético (para que no haya dos punteros a la vez), y vuelve solo al
  soltar. Es lo más predecible: clic derecho, clic central y arrastres con
  ellos funcionan en todas las apps.
- **Botón lateral derecho pulsado a mitad de un trazo** → no se cambia de
  modo; se marca `PEN_FLAG_BARREL` en el propio trazo, que es lo que haría un
  lápiz de verdad. Otros botones (central, 4, 5) a mitad de un trazo se
  ignoran.

Si un botón lateral está configurado como atajo (deshacer, etc.), no pasa por
aquí: llega como `Out::Action`.

### Mantener vivo el lápiz (`keep_alive`)

El núcleo no manda nada mientras el lápiz está quieto (no repite posiciones
iguales). Pero Windows puede dar por perdido un puntero inyectado que deja de
actualizarse: con el **táctil** inyectado lo hace seguro; con el lápiz no
está documentado. Por si acaso existe `Injector::keep_alive()`: repite el
último fotograma si han pasado 50 ms sin novedades. **Hay que llamarlo en
cada vuelta del bucle del motor** (cuesta casi nada: si no hay lápiz en
pantalla no hace nada). Importa, por ejemplo, para "mantener pulsado" con el
lápiz quieto.

### Plan B: sin lápiz sintético

En un Windows anterior a la versión 1809 esas funciones no existen. Por eso
no se enlazan de la forma normal (el programa no arrancaría), sino que se
buscan por su nombre al arrancar con `GetProcAddress`. Si no están, o si
crear el dispositivo falla, el lápiz funciona como un **ratón absoluto**:
`SendInput` con la posición normalizada, la punta como botón izquierdo y los
laterales como sus botones. Funciona en todas partes, pero **sin presión ni
goma**.

También se pasa al plan B si el dispositivo se creó pero las tres primeras
inyecciones fallan sin que ninguna haya funcionado. Si ya ha funcionado
alguna vez, un fallo suelto (por ejemplo, por UIPI) no cambia de plan: solo
se "olvida" el estado del lápiz y el siguiente evento empieza de cero.

`Injector::pen_is_native()` dice cuál de los dos se está usando.

## 2. Ratón (táctil)

### Mover (`Out::MoveRel`)

Lo evidente sería el movimiento relativo de `SendInput`
(`MOUSEEVENTF_MOVE`), pero tiene una trampa: Windows le aplica **su propia
aceleración** ("Mejorar la precisión del puntero"), y el núcleo ya trae la
suya. Dos aceleraciones encima dan un puntero impredecible.

Solución: no decir "muévete 3 a la derecha" sino "ve a la posición X":

1. Se suman los decimales pendientes (acumulador `Carry`): si el núcleo pide
   0,4 px tres veces, al tercero se mueve 1 px.
2. `GetCursorPos` dice dónde está el puntero.
3. Se suma el desplazamiento, se recorta al escritorio virtual y se manda
   como posición absoluta normalizada.

Un arrastre no necesita nada especial: el botón ya está pulsado por un
`Out::Button` anterior y Windows lo sabe.

Limitación: los juegos que "capturan" el ratón leen el movimiento relativo
crudo, y una posición absoluta les sirve de poco. Para un controlador de
tableta no importa.

### Botones (`Out::Button`)

`SendInput` con `MOUSEEVENTF_LEFTDOWN`/`LEFTUP`, `RIGHT…`, `MIDDLE…`. Los
botones 4 y 5 (atrás/adelante) comparten bandera, `MOUSEEVENTF_XDOWN`/`XUP`,
y se distinguen por `mouseData`: `XBUTTON1` o `XBUTTON2`.

El campo `clicks` se ignora. En macOS hay que decirle al sistema "este es el
segundo clic"; en Windows **lo cuenta él solo**: dos pulsaciones seguidas en
el mismo sitio y dentro del tiempo de doble clic son un doble clic.

## 3. Scroll

### La técnica

`SendInput` con `MOUSEEVENTF_WHEEL` (vertical) o `MOUSEEVENTF_HWHEEL`
(horizontal). La cantidad va en `mouseData` y se mide en unidades de rueda:
**120 unidades = un "clic"** de una rueda clásica (`WHEEL_DELTA`), que suele
desplazar 3 líneas.

Las ruedas y touchpads modernos mandan valores **más pequeños que 120** para
que el scroll sea suave, y las apps modernas lo entienden. Hacemos lo mismo:

- Los puntos de `Out` se convierten a unidades con una escala
  (`Options::wheel_units_per_point`; por defecto 2,4: **50 puntos = 120
  unidades**).
- Se acumulan los decimales y se manda en cuanto hay al menos 1 unidad
  entera.

Si alguna app antigua se comporta raro con valores pequeños (algunas hacen
un salto entero por cada evento, sea del tamaño que sea), se puede poner
`Options::wheel_step = 120`: entonces solo se mandan clics enteros.

### Fases e inercia

Windows no tiene fases de scroll. Las de `Out` solo se usan para saber cuándo
empieza un gesto nuevo (`MayBegin`/`Began`) y tirar los decimales que
quedaran del anterior. La inercia la calcula el núcleo y llega como más
`Scroll` (con `phase: None`), que se mandan igual. Consecuencia: en Windows
no hay "rebote elástico" al llegar al final, porque eso lo hacían las apps de
macOS con las fases.

### Signos (comprobado en los tests)

| `Out` | Significa | Windows |
|---|---|---|
| `dy > 0` | El contenido baja (dedos hacia abajo) | `WHEEL` **positivo** (rueda hacia delante: la vista sube = el contenido baja). Mismo signo. |
| `dx > 0` | El contenido va a la derecha | `HWHEEL` **negativo**. En Windows `HWHEEL` positivo = desplazar a la derecha (la vista va a la derecha = el contenido a la izquierda). Signo contrario. |

## 4. Pellizco y giro

### Pellizco (`Out::Magnify`) → Ctrl + rueda

Windows no tiene un evento de "pellizco de touchpad" que un programa pueda
inyectar. Lo estándar, y lo que hacen los propios touchpads de precisión con
las apps clásicas, es **Ctrl + rueda**: casi todo lo que hace zoom en Windows
lo entiende (navegadores, Office, visores de imágenes, editores…).

- Se acumula `delta` (0,01 = +1 %). Por cada **10 %** acumulado se manda un
  clic de rueda entero (120) con Ctrl pulsado; el resto se guarda. Acercar =
  rueda positiva. El 10 % es `Options::zoom_per_notch`.
- Aquí se mandan clics enteros (no valores pequeños) porque muchas apps dan
  un paso de zoom por cada evento, sin mirar su tamaño.
- **Ctrl** se pulsa justo antes del primer clic de rueda (un pellizco
  diminuto ni toca el teclado), se mantiene durante el gesto y **se suelta
  siempre** al terminar: en `Ended`, en `Cancelled`, si llega cualquier otro
  evento a mitad (para no convertirlo en Ctrl+clic) y si se destruye el
  inyector. Una tecla Ctrl "atascada" sería muy molesta, así que hay tests
  para los cuatro casos.

Diferencia con macOS: allí el zoom sigue a los dedos de forma continua; aquí
va a saltos del tamaño que decida cada app.

### Giro (`Out::Rotate`)

Se ignora. Windows no tiene gesto de giro inyectable ni un atajo universal
equivalente.

## 5. Deslizar con tres dedos (`Out::DockSwipe`)

En macOS la animación sigue a los dedos. En Windows eso no se puede hacer
desde un programa, así que se espera a que el gesto termine (`Ended`) y, si
"se completa", se manda el atajo equivalente a lo que hace el touchpad de
Windows 11:

| Dedos | `progress` | Windows 11 | Atajo |
|---|---|---|---|
| ← | horizontal, negativo | Escritorio de la **derecha** | Win+Ctrl+→ |
| → | horizontal, positivo | Escritorio de la izquierda | Win+Ctrl+← |
| ↑ | vertical, negativo | Vista de tareas | Win+Tab |
| ↓ | vertical, positivo | Mostrar el escritorio | Win+D |

La regla de "se completa" es la misma que en macOS (`swipe_completes`): se ha
recorrido más de la mitad (`|progress| > 0,5`) o se soltó con un "latigazo" a
favor (velocidad > 1,5); un latigazo en contra lo cancela. `Cancelled` no
hace nada. Si el evento final llega con `progress` 0, se usa el último que se
vio en un `Changed`.

## 6. Acciones (`Out::Action`)

`Mouse(b)` pulsa y suelta el botón `b` siguiendo a `down`. Las demás se
disparan una vez, al pulsar:

| Acción | Atajo en Windows | Nota |
|---|---|---|
| `Undo` | Ctrl+Z | |
| `Redo` | Ctrl+Y | |
| `Copy` / `Paste` | Ctrl+C / Ctrl+V | |
| `Back` / `Forward` | Alt+← / Alt+→ | |
| `ZoomIn` / `ZoomOut` | Ctrl + tecla del `+` / del `−` | `VK_OEM_PLUS` / `VK_OEM_MINUS` |
| `MissionControl` | Win+Tab | Vista de tareas |
| `AppExpose` | Win+Tab | No hay equivalente exacto de "ventanas de esta app" |
| `ShowDesktop` | Win+D | |
| `Launchpad` | Tecla Win sola | Menú Inicio |
| `SpaceLeft` / `SpaceRight` | Win+Ctrl+← / Win+Ctrl+→ | |
| `NotificationCenter` | Win+N | Windows 11 |
| `TogglePause`, `Nothing` | — | `TogglePause` lo gestiona la app |

### Cómo se pulsa un atajo

Con `SendInput` de teclado, una pulsación por cada tecla que baja o sube, y
todas en una sola llamada para que nada se cuele en medio. El orden es el de
una mano: bajan los modificadores (Win, Ctrl, Alt, Mayús), baja y sube la
tecla, y suben los modificadores **en orden inverso**.

Dos detalles:

- **Teclas extendidas** (`KEYEVENTF_EXTENDEDKEY`): las flechas, Inicio, Fin,
  Supr… y la tecla Win llevan esa marca. Viene del teclado original de IBM,
  donde las flechas solo existían en el teclado numérico; sin la marca
  Windows puede entender "4 del teclado numérico" en vez de "flecha
  izquierda", y Win+Ctrl+← no cambiaría de escritorio.
- Además de la tecla virtual se manda su *scan code* (con `MapVirtualKeyW`),
  porque algunas apps solo miran ese.

### Atajos personalizados (`Action::Keys`)

El campo `key` guarda un código de tecla de **macOS** (`kVK_…`), porque el
ajuste se creó allí. `mac_key_to_vk` lo traduce con una tabla: letras,
números, signos de un teclado de EE. UU., flechas, F1–F12, espacio, retorno,
tabulador, escape, borrar, suprimir, inicio/fin y página arriba/abajo. Si la
tecla no está en la tabla, no se hace nada.

Los modificadores siguen la convención habitual Mac → Windows:

| En el ajuste | En Windows |
|---|---|
| `cmd` (⌘) | **Ctrl** (⌘C es Ctrl+C) |
| `ctrl` (⌃) | Ctrl (si están los dos, Ctrl se pulsa una vez) |
| `alt` (⌥) | Alt |
| `shift` (⇧) | Mayús |

Así un atajo guardado como ⌘⇧Z ("rehacer" en Mac) se convierte en
Ctrl+Mayús+Z, que también es "rehacer" en muchas apps de Windows.

## Diferencias con macOS, de un vistazo

| | macOS | Windows |
|---|---|---|
| Permiso | Accesibilidad | Ninguno (pero UIPI con apps de administrador) |
| Lápiz | `CGEvent` de ratón con campos de tableta | Lápiz sintético (`WM_POINTER`), o ratón como plan B |
| Doble clic | Lo contamos nosotros | Lo cuenta Windows |
| Scroll | Píxeles, con fases e inercia marcadas | Unidades de rueda; sin fases |
| Pellizco | Gesto real, continuo | Ctrl + rueda, a saltos |
| Giro | Gesto real | No hay |
| Tres dedos | La animación sigue a los dedos | Atajo al soltar |
| Mover el puntero | Posición absoluta | Posición absoluta normalizada (0..65535) |

## Qué está comprobado y qué no

Comprobado (en el Mac):

- Los tests de `logic.rs` y `driver.rs` pasan (27 tests): atajos, tabla de
  teclas, acumuladores, signos del scroll, regla del deslizamiento,
  coordenadas, estados del lápiz, Ctrl del zoom, plan B.
- `sys.rs` pasa la comprobación de tipos contra `windows-sys` 0.61.2 (nombres
  de funciones, estructuras, uniones y constantes). Además `sys.rs` comprueba
  al compilar que las constantes copiadas en `logic.rs` (banderas y teclas)
  coinciden con las oficiales.

**Sin comprobar** (hace falta un Windows real, con la tableta):

1. Que el lápiz sintético dibuja con presión en apps de verdad (Krita,
   OneNote, navegador) y que la goma se reconoce.
2. Que las combinaciones de `pointerFlags` elegidas se aceptan tal cual (si
   `InjectSyntheticPointerInput` devolviera error, probar a añadir
   `POINTER_FLAG_FIRSTBUTTON` al tocar, o `POINTER_FLAG_NEW` al entrar).
3. Si un lápiz quieto necesita de verdad `keep_alive` y si 50 ms es un buen
   intervalo.
4. El cambio a "modo ratón" con los botones laterales (que no parpadee el
   puntero al pasar de lápiz a ratón y vuelta).
5. Que la fórmula de coordenadas normalizadas acierta el píxel exacto con
   varias pantallas y escalas distintas, y que `GetCursorPos` ya refleja el
   movimiento anterior cuando llega el siguiente (si no, el puntero iría a
   tirones y habría que recordar la última posición pedida, como en macOS).
6. La sensación del scroll (escala 2,4) y del zoom (10 % por clic).
7. Los atajos con la tecla Win (Vista de tareas, escritorios, Win+N).
