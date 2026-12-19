# Inyección de eventos en macOS

Este documento explica cómo `src/mac/inject.rs` convierte cada `Out` del
núcleo en eventos reales de macOS, de dónde sale cada número "mágico", qué se
ha comprobado de verdad y qué no.

## La idea en una frase

macOS representa cualquier entrada (ratón, teclado, scroll, tableta, gestos)
con un `CGEvent`: un **tipo de evento** más una tabla de **campos numerados**.
Nosotros creamos el evento, escribimos los campos con
`CGEventSetIntegerValueField` / `CGEventSetDoubleValueField` y lo entregamos
al sistema con `CGEventPost(kCGHIDEventTap, …)`. `kCGHIDEventTap` es el punto
de entrada más bajo: el sistema lo trata como si viniera de un dispositivo.

Los campos de ratón, scroll y tableta están documentados por Apple
(`CGEventTypes.h`). Los de los **gestos** (pellizco, giro, deslizar entre
escritorios) no: se conocen por ingeniería inversa. Como las funciones para
escribir campos aceptan cualquier número, se pueden usar igualmente.

## Organización del código

| Fichero | Qué hace |
|---|---|
| `src/mac/inject.rs` | `Injector`: qué campos lleva cada evento. |
| `src/mac/inject/cg.rs` | Las funciones de CoreGraphics declaradas a mano (`extern "C"`), y las privadas buscadas con `dlsym`. |
| `src/mac/inject/logic.rs` | Lógica pura con tests: fases, doble clic, atajos, recorte a pantallas, decisión de completar un deslizamiento. |
| `examples/event_probe.rs` | Sonda para comprobarlo todo (ver "Cómo probar"). |

No se ha añadido ninguna dependencia: bastan una docena de funciones C.

API pública: `Injector::new()`, `Injector::post(&mut self, &Out)`, y además
`Injector::has_permission()`, `Injector::with_options(Options)` (elegir gesto
real o plan B) e `Injector::capturing(Options)` + `take_captured()` (construir
los eventos sin postearlos, para pruebas).

## Permiso de Accesibilidad

`CGEventPost` solo funciona si el proceso tiene permiso en **Ajustes del
Sistema → Privacidad y seguridad → Accesibilidad**. Sin él no da error: macOS
simplemente tira los eventos. `Injector::has_permission()` lo consulta sin
mostrar ningún diálogo (`AXIsProcessTrusted()` y `CGPreflightPostEventAccess()`).
La app debería avisar al usuario cuando devuelva `false`.

## 1. Lápiz

### Proximidad (`Out::PenProximity`)

Evento de tipo `kCGEventTabletProximity` (24) con estos campos:

| Campo | Nº | Valor |
|---|---|---|
| `kCGTabletProximityEventVendorID` | 28 | `0x056A` (Wacom) |
| `kCGTabletProximityEventTabletID` | 29 | `0x0302` (Intuos PT S) |
| `kCGTabletProximityEventPointerID` / `DeviceID` | 30 / 31 | 1 = punta, 2 = goma |
| `kCGTabletProximityEventVendorPointerType` | 33 | `0x802` lápiz, `0x80A` goma (códigos de Wacom) |
| `kCGTabletProximityEventCapabilityMask` | 36 | `0x0447` = id + X + Y + botones + presión (`NX_TABLET_CAPABILITY_…` de `IOLLEvent.h`) |
| `kCGTabletProximityEventPointerType` | 37 | 1 = lápiz, 3 = goma (`NSPointingDeviceType`) |
| `kCGTabletProximityEventEnterProximity` | 38 | 1 al entrar, 0 al salir |

Las apps de dibujo usan este evento para saber qué herramienta es. El
`DeviceID` debe coincidir con el de los puntos que vienen después.

### Movimiento y botones (`Out::PenMove`, `Out::PenButton`)

Son eventos de **ratón normales** (así funcionan en cualquier app) a los que
se añade el subtipo "punto de tableta":

- Tipo según los botones: `mouseMoved` (5) sin botones; `leftMouseDragged` (6),
  `rightMouseDragged` (7) u `otherMouseDragged` (27) con alguno; `…Down`/`…Up`
  para `PenButton`.
- `kCGMouseEventSubtype` (7) = `kCGEventMouseSubtypeTabletPoint` (1). Se
  escribe **antes** que los campos de tableta.
- `kCGTabletEventPointX/Y` (15, 16): posición repartida en 0..15200 × 0..9500.
- `kCGTabletEventPointButtons` (18): máscara de botones.
- `kCGTabletEventPointPressure` (19) y `kCGMouseEventPressure` (2): presión 0..1.
- `kCGTabletEventTiltX/Y` (20, 21): inclinación −1..1 (esta tableta da 0).
- `kCGTabletEventDeviceID` (24): 1 punta / 2 goma.
- `kCGMouseEventDeltaX/Y` (4, 5): diferencia con el punto anterior.
- `kCGMouseEventClickState` (1): contador de clics (ver abajo).

### Doble clic

macOS no cuenta los clics de los eventos sintéticos: cada evento lleva escrito
su `clickState` y las apps se fían. `ClickCounter` (en `logic.rs`) cuenta: dos
pulsaciones del mismo botón a menos de `NSEvent.doubleClickInterval` segundos
(el ajuste del usuario) y a menos de 6 puntos = 2; una tercera = 3. El soltar
y el arrastre heredan la cuenta de su pulsación.

## 2. Ratón desde el táctil

- `Out::MoveRel`: se lee la posición actual (`CGEventCreate(NULL)` +
  `CGEventGetLocation`), se suma el delta, se recorta al interior de la
  pantalla más cercana y se postea `mouseMoved` (o `…Dragged` si `buttons`
  tiene bits) con `kCGMouseEventDeltaX/Y`.
  - *Detalle*: `CGEventPost` no espera a que el sistema mueva el puntero. Si
    llegan dos `MoveRel` muy seguidos y la posición leída aún es la de antes,
    se usa la posición pedida la vez anterior para no perder movimiento.
  - *Por qué "pantalla más cercana" y no "unión de pantallas"*: con pantallas
    de distinto tamaño la unión tiene huecos donde no hay pantalla.
- `Out::Button`: pulsar/soltar donde esté el puntero, con `clicks` como
  `clickState`.

## 3. Scroll (`Out::Scroll`)

`CGEventCreateScrollWheelEvent2` en píxeles, más estos campos:

| Campo | Nº | Valor |
|---|---|---|
| `kCGScrollWheelEventIsContinuous` | 88 | 1 (scroll "de trackpad", da `hasPreciseScrollingDeltas`) |
| `kCGScrollWheelEventPointDeltaAxis1/2` | 96 / 97 | píxeles enteros (vertical / horizontal) |
| `kCGScrollWheelEventFixedPtDeltaAxis1/2` | 93 / 94 | "líneas" con decimales = píxeles / 10 |
| `kCGScrollWheelEventDeltaAxis1/2` | 11 / 12 | líneas enteras (apps antiguas) |
| `kCGScrollWheelEventScrollPhase` | 99 | MayBegin 128, Began 1, Changed 2, Ended 4, Cancelled 8 |
| `kCGScrollWheelEventMomentumPhase` | 123 | 0 con dedos; inercia: Begin 1, Continue 2, End 3 |

- Los píxeles son enteros, así que el resto decimal se guarda para el
  siguiente evento (`Carry`): un scroll lento no se pierde.
- Signo: positivo en `Out` = positivo en el evento = `scrollingDeltaY`
  positivo. No se invierte nada.
- Las **fases** son lo que da el rebote elástico: la app sabe cuándo hay
  dedos apoyados (fase) y cuándo es inercia (momentum). Nunca van las dos a la vez.
- Junto a cada scroll con fase se manda un evento de gesto "compañero"
  (tipo 29, campo 110 = 6 `kIOHIDEventTypeScroll`, deltas en 116/119, fase en
  132), como hace el trackpad real y como hace Mac Mouse Fix
  (`GestureScrollSimulator.m`). Sirve para deslizar entre páginas en Safari.

**Qué debe mandar el núcleo**: `MayBegin` (opcional) → `Began` → `Changed`… →
`Ended` (deltas 0), y luego, si hay inercia, `Momentum::Began` → `Continue`… →
`Ended` (deltas 0) con `phase: None`.

## 4. Gestos no documentados

Fuentes de los números:

- **WebKit**, `Tools/TestRunnerShared/spi/CoreGraphicsTestSPI.h`: nombres de
  los campos (`kCGEventGestureHIDType` = 110, `kCGEventGestureZoomValue` = 113,
  `kCGEventGestureRotationValue` = 114, `kCGEventGestureSwipeMotion` = 123,
  `kCGEventGestureSwipeProgress` = 124, `kCGEventGestureSwipeVelocityX/Y` =
  129/130, `kCGEventGesturePhase` = 132, `kCGSEventTypeField` = 55…), tipos
  `kCGSEventGesture` = 29 y `kCGSEventDockControl` = 30, y las fases
  (`kCGSGesturePhase…`: 1, 2, 4, 8, 128).
- **Mac Mouse Fix** (Noah Nuebling), `Helper/Core/Touch/TouchSimulator.m` y
  `GestureScrollSimulator.m`: qué campos hacen falta en la práctica y con qué
  valores. A su vez se basa en el trabajo de natevw ("Calftrail Touch",
  Sesamouse).
- `IOHIDEventType` (IOKit, `IOHIDEventTypes.h`): rotación 5, scroll 6, zoom 8,
  dock swipe 23.

### Pellizco (`Out::Magnify`) y giro (`Out::Rotate`)

Evento vacío (`CGEventCreate(NULL)`, que ya nace en la posición del puntero)
con tipo 29 y:

| | Campo 110 | Valor | Fase |
|---|---|---|---|
| Pellizco | 8 (zoom) | campo 113 = `delta` (0.01 = +1 %) | campo 132 |
| Giro | 5 (rotación) | campo 114 = grados (positivo = antihorario) | campo 132 |

AppKit los convierte en `NSEventTypeMagnify` (`magnification`) y
`NSEventTypeRotate` (`rotation`). Los valores son **incrementales** por evento.
`Phase::MayBegin` se ignora (estos gestos no la tienen). El gesto actúa sobre
la ventana que está bajo el puntero, sin necesidad de mandar la posición.

**Plan B del pellizco** (`Options.magnify = Fallback`): se acumula `delta` y
cada 0,18 se pulsa ⌘= o ⌘−. No es el modo por defecto.

### Deslizar con 3/4 dedos (`Out::DockSwipe`)

Contrato: `progress` es **acumulado** y sigue a los **dedos** (positivo =
derecha / abajo); 1.0 = un escritorio entero (horizontal) o Mission Control /
App Exposé abierto del todo (vertical). Dedos a la izquierda = escritorio de
la derecha; dedos arriba = Mission Control; abajo = App Exposé. Secuencia:
`Began` → `Changed`… → `Ended` (con `velocity`) o `Cancelled`.

Cada paso son **dos eventos**, igual que en Mac Mouse Fix:

1. Tipo 30 (`kCGSEventDockControl`), el que lee el Dock:
   - 110 = 23 (`kIOHIDEventTypeDockSwipe`)
   - 132 y 134 = fase
   - 124 = desplazamiento ("origin offset") y 135 = ese mismo valor como los
     bits de un `float` de 32 bits metidos en un entero
   - 123 y 165 = tipo (1 horizontal, 2 vertical); 119 y 139 = el tipo otra vez,
     codificado como `float` con esos bits
   - 136 = 1 (dirección "natural") y 41 = 33231 (constante de Mac Mouse Fix)
   - al terminar, 129 y 130 = velocidad de salida
2. Tipo 29 "compañero" con el campo 41 = 33231.

Conversión de `progress` al desplazamiento del Dock:

- Horizontal: `offset = −progress × k`, con `k = 2` si hay 1 o 2 escritorios y
  `1 + 1/(n−1)` si hay `n` (fórmula medida por Mac Mouse Fix; `n` se lee con
  la función privada `CGSCopyManagedDisplaySpaces`). El signo se invierte
  porque el Dock mide "hacia el escritorio de la derecha" como positivo.
- Vertical: `offset = progress` (negativo = Mission Control).

Al terminar (`Ended`) el inyector decide (`logic::swipe_completes`): se
completa si `|progress| > 0.5` o si la velocidad en el sentido del gesto pasa
de 1.5; un latigazo en contra (< −1.5) lo cancela. Completar = fase `Ended`
(4); volver atrás = fase `Cancelled` (8).

Otros detalles:

- Si llega un `Changed` sin `Began`, se manda el `Began` que falta.
- El evento final se reenvía a los 0,2 s y 0,5 s: con el sistema cargado el
  Dock a veces lo pierde y la animación se queda a medias (el "stuck bug" de
  Mac Mouse Fix). Si empieza otro deslizamiento, el reenvío se anula.
- **macOS 27 y posteriores**: según las notas de Mac Mouse Fix, el Dock ya no
  lee estos campos sino un `IOHIDEvent` adjunto. Por eso
  `Options::for_this_mac()` elige ahí el plan B automáticamente.

**Plan B** (`Options.dock_swipe = Fallback`): no hay animación siguiendo a los
dedos; al llegar `Ended`, si el gesto se completa, se lanza la acción
equivalente: ⌃← / ⌃→ en horizontal, Mission Control / App Exposé en vertical.

## 5. Acciones (`Out::Action`)

- `Mouse(b)`: pulsar con `down = true` y soltar con `down = false`, donde esté
  el puntero.
- `TogglePause` y `Nothing`: el inyector no hace nada.
- El resto se dispara con `down = true` y se ignora con `down = false`.

### Atajos de teclado

`CGEventCreateKeyboardEvent` (tecla abajo y arriba) con los modificadores en
`CGEventSetFlags`; no hace falta "pulsar" ⌘ como tecla aparte.

| Acción | Atajo | Tecla virtual |
|---|---|---|
| Undo / Redo | ⌘Z / ⇧⌘Z | 6 |
| Copy / Paste | ⌘C / ⌘V | 8 / 9 |
| Back / Forward | ⌘[ / ⌘] | 33 / 30 |
| ZoomIn / ZoomOut | ⌘= / ⌘− | 24 / 27 |
| SpaceLeft / SpaceRight | ⌃← / ⌃→ | 123 / 124 |
| `Keys(k)` | lo que diga `k` | `k.key` |

Las flechas llevan además las flags "teclado numérico" y "Fn", como en un
teclado real. **Limitación**: los códigos son *posiciones* de un teclado ANSI.
En un teclado español, las teclas 33/30/24/27 producen otros caracteres, así
que ⌘[ / ⌘] y ⌘= / ⌘− pueden no coincidir con el atajo de la app; para esos
casos se puede usar `Action::Keys` con el código adecuado.

`SpaceLeft/Right` usan ⌃← / ⌃→, que deben estar activados en Ajustes del
Sistema → Teclado → Atajos de teclado → Mission Control. Alternativa
(`Options.space_actions = Native`): un deslizamiento sintético completo.

### Acciones de sistema

| Acción | Técnica | Por qué |
|---|---|---|
| MissionControl | `CoreDockSendNotification("com.apple.expose.awake")` | Es pedírselo directamente al Dock: no depende de qué atajo tenga el usuario ni del permiso de Accesibilidad. |
| AppExpose | `…("com.apple.expose.front.awake")` | Igual. |
| ShowDesktop | `…("com.apple.showdesktop.awake")` | Igual. |
| Launchpad | En macOS 26 abre `/System/Applications/Apps.app` (Launchpad ya no existe); en versiones anteriores, `Launchpad.app` o `com.apple.launchpad.toggle`. | |
| NotificationCenter | Clic en el reloj de la barra de menús (arriba a la derecha de la pantalla principal) y el puntero vuelve a su sitio. | No tiene atajo de fábrica ni notificación del Dock. |

`CoreDockSendNotification` es una función privada (framework
ApplicationServices). Se busca con `dlsym`; si un día desaparece, se abre
`/System/Applications/Mission Control.app` (con argumento `1` = escritorio,
`2` = ventanas de la app). Repetir la acción cierra lo que abrió.

## Cómo probar

```sh
# Sin permisos: construye los eventos y muestra cómo los lee AppKit.
cargo run --example event_probe -- --dry
cargo run --example event_probe -- --dry swipe-h spaces

# Con permiso de Accesibilidad: postea de verdad sobre una ventana que
# imprime los NSEvent que recibe.
cargo run --example event_probe -- --auto
cargo run --example event_probe -- --auto swipe-h      # va al escritorio vecino y vuelve
cargo run --example event_probe -- --auto swipe-v      # Mission Control y cerrar
cargo run --example event_probe -- --auto mission expose desktop spaces
cargo run --example event_probe                        # solo mirar eventos (p. ej. de un trackpad real)
```

## Qué está comprobado y qué no (macOS 26.6, 19-12-2026)

El proceso de pruebas **no tenía permiso de Accesibilidad**
(`AXIsProcessTrusted() = false`), así que `CGEventPost` no entregaba nada. Lo
que se pudo comprobar:

**Comprobado con AppKit** (`--dry`: el `CGEvent` construido se convierte con
`+[NSEvent eventWithCGEvent:]`, la misma conversión que hace AppKit al
recibirlo; también hay tests en `cargo test`):

- Proximidad: `tabletProximity`, `pointingDeviceType` 1/3, `vendorID` 0x056a,
  `capabilityMask` 0x0447, `isEnteringProximity`.
- Lápiz: eventos de ratón con `subtype = 1` (tabletPoint), `pressure` correcta
  (0.25 → 0.247, 1.0 → 1.000), `deviceID`, `buttonMask`, `clickCount` 1 → 2 en
  el doble toque.
- Ratón: `clickCount`, arrastre, botón central, deltas.
- Scroll: `phase` 32/1/4/8 (mayBegin/began/changed/ended en `NSEventPhase`),
  `momentumPhase` 1/4/8, `scrollingDelta` en píxeles y con el signo esperado,
  `hasPreciseScrollingDeltas = true`.
- Pellizco: `NSEventTypeMagnify` con `magnification` y `phase` correctas.
- Giro: `NSEventTypeRotate` con `rotation` y `phase` correctas.
- Teclas: `keyCode` y `modifierFlags`.

**Comprobado de verdad en pantalla** (no necesitan el permiso): Mission
Control, App Exposé y Mostrar escritorio con `CoreDockSendNotification`
(abrir y cerrar, verificado con capturas de pantalla).

**No comprobado** (necesita el permiso de Accesibilidad):

- Que los eventos posteados lleguen a las apps tal cual (la entrega; el
  contenido sí está comprobado).
- `DockSwipe` real: los campos se rellenan como en Mac Mouse Fix, pero no se
  ha visto al Dock reaccionar en este Mac, ni confirmado los signos ni la
  escala. Si no funcionase, `Options { dock_swipe: Fallback, .. }` activa el plan B.
- ⌃← / ⌃→ para cambiar de escritorio, el clic en el reloj para el Centro de
  notificaciones y abrir `Apps.app`.
- Rebote elástico y scroll suave en Safari/Chrome/Finder.

Cuando el proceso tenga el permiso, `event_probe --auto` y
`--auto swipe-h swipe-v spaces` lo comprueban en un minuto.
