# SpinFetch

![SpinFetch con el logo girando](assets/SpinFetch.png)

**`fastfetch`, pero con el logo girando sobre su eje vertical** mientras sigues
usando la terminal. Muestra el logo y la información del sistema donde lo ejecutes
(Debian, Arch, Fedora...), sin guardar ningún dato de una distro concreta: todo
se obtiene al momento de `fastfetch`, respetando tu configuración local.

El logo gira en 3D (con reverso y sombreado) en la zona superior fija de la
terminal, mientras escribes comandos normalmente debajo.

## Requisitos

- Linux
- `fastfetch` instalado y en el `PATH`
- `stty` (coreutils)
- bash (para la integración con `clear` y `Ctrl+L`)

## Instalación

```bash
git clone git@github.com:fir3desert/SpinFetch.git
cd SpinFetch
cargo install --path .
```

El binario queda en `~/.cargo/bin/spinfetch` (esa carpeta debe estar en el `PATH`).

Añade a `~/.bashrc` (una sola vez):

```bash
eval "$(spinfetch --init)"
```

Esto **no redefine `clear`**: instala un `trap DEBUG` y un `PROMPT_COMMAND` que
detectan `clear` (incluso `/usr/bin/clear` o `command clear`) y sitúan el cursor
justo debajo de la salida de fastfetch antes de pintar el prompt. `Ctrl+L` se
enlaza con `bind -x` para limpiar y redibujar la línea en curso en esa posición.
Si ya tenías cargado `~/.bashrc` antes de instalar, ejecuta `source ~/.bashrc` o
abre un terminal nuevo.

## Uso

```bash
spinfetch                  # fija el logo arriba y te devuelve el prompt
spinfetch 2                # una vuelta cada 2 s (por defecto, 4 s)
spinfetch --logo arch      # cualquier logo de fastfetch
spinfetch --stop           # parar y liberar la zona reservada
```

Toda la salida de fastfetch (logo, información y bloques de colores) queda en la
zona fija superior mediante `DECSTBM`, y el animador la repinta en segundo plano
mientras escribes comandos abajo. El texto se desplaza únicamente en las filas
inferiores.

## Licencia

MIT (ver [LICENSE](LICENSE)).
