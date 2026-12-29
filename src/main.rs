//! spinfetch: fastfetch con su logo girando mientras sigues usando la terminal.
//!
//! Uso:   spinfetch [segundos_por_vuelta] [opciones de fastfetch]
//! Parar: spinfetch --stop

use std::f64::consts::TAU;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Write};
use std::os::unix::process::{parent_id, CommandExt};
use std::path::PathBuf;
use std::process::{exit, Command, Stdio};
use std::thread;
use std::time::Duration;

const FPS: f64 = 20.0;

#[derive(Clone)]
struct Cell {
    c: char,
    style: String, // secuencias SGR activas
}

type Logo = Vec<Vec<Option<Cell>>>;

/// Invierte los caracteres al ver el logo por detrás.
fn mirror(c: char) -> char {
    const PAIRS: &str = "()[]{}<>/\\`'bdpq▌▐▖▗▘▝▙▟▛▜▞▚╱╲┌┐└┘╔╗╚╝╭╮╰╯├┤◢◣◤◥";
    // Braille: intercambia las dos columnas de puntos
    let u = c as u32;
    if (0x2800..=0x28ff).contains(&u) {
        let b = u - 0x2800;
        let m = ((b & 0x07) << 3) | ((b & 0x38) >> 3) | ((b & 0x40) << 1) | ((b & 0x80) >> 1);
        return char::from_u32(0x2800 + m).unwrap_or(c);
    }
    let p: Vec<char> = PAIRS.chars().collect();
    p.iter().position(|&x| x == c).map_or(c, |i| p[i ^ 1])
}

/// Gira el logo como un bloque con grosor: en cada columna gana lo más cercano.
fn rotate(row: &[Option<Cell>], width: usize, angle: f64) -> String {
    const LAYERS: i32 = 2; // capas a cada lado del centro
    const STEP: f64 = 0.75; // separación entre capas, en columnas
    let (sin, cos) = angle.sin_cos();
    let center = (width as f64 - 1.0) / 2.0;
    // (profundidad, celda, atenuada)
    let mut out: Vec<Option<(f64, Cell, bool)>> = vec![None; width];
    for (x, cell) in row.iter().enumerate() {
        let Some(cell) = cell else { continue };
        let dx = x as f64 - center;
        for layer in -LAYERS..=LAYERS {
            let z = f64::from(layer) * STEP;
            let col = (center + dx * cos + z * sin).round();
            if col < 0.0 || col >= width as f64 {
                continue;
            }
            let col = col as usize;
            let depth = z * cos - dx * sin;
            if out[col].as_ref().is_some_and(|o| o.0 <= depth) {
                continue;
            }
            let mut cell = cell.clone();
            if cos < 0.0 {
                cell.c = mirror(cell.c);
            }
            // El canto y la mitad que se aleja se ven apagados
            let dim = layer.abs() < LAYERS || depth > width as f64 * 0.12;
            out[col] = Some((depth, cell, dim));
        }
    }
    out.iter()
        .map(|cell| match cell {
            Some((_, c, dim)) => {
                let shade = if *dim { "\x1b[22;2m" } else { "" };
                format!("{}{shade}{}\x1b[0m", c.style, c.c)
            }
            None => " ".to_string(),
        })
        .collect()
}

fn has_background(style: &str) -> bool {
    style.split(['\x1b', '[', ';', 'm']).any(|p| {
        p.parse::<u16>()
            .is_ok_and(|n| (40..=48).contains(&n) || (100..=107).contains(&n))
    })
}

/// Convierte la salida coloreada de fastfetch en una rejilla de celdas recortada.
fn parse_logo(raw: &str) -> Logo {
    let mut logo: Logo = Vec::new();
    let mut style = String::new();
    for line in raw.lines() {
        let mut row = Vec::new();
        let mut chars = line.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                if chars.next() != Some('[') {
                    continue;
                }
                let mut params = String::new();
                for n in chars.by_ref() {
                    if ('@'..='~').contains(&n) {
                        match n {
                            'm' if params.is_empty() || params == "0" => style.clear(),
                            'm' => style += &format!("\x1b[{params}m"),
                            // avance del cursor: equivale a espacios
                            'C' => {
                                let k = params.parse().unwrap_or(1).min(500);
                                row.extend(std::iter::repeat_with(|| None).take(k));
                            }
                            _ => {}
                        }
                        break;
                    }
                    params.push(n);
                }
            } else if !c.is_control() {
                let visible = c != ' ' || has_background(&style);
                row.push(visible.then(|| Cell {
                    c,
                    style: style.clone(),
                }));
            }
        }
        logo.push(row);
    }

    // Recorta márgenes para que el eje de giro quede en el centro del dibujo
    let used = |r: &Vec<Option<Cell>>| r.iter().any(Option::is_some);
    while logo.last().is_some_and(|r| !used(r)) {
        logo.pop();
    }
    let blank = logo.iter().take_while(|r| !used(r)).count();
    logo.drain(..blank);
    let left = logo
        .iter()
        .filter_map(|r| r.iter().position(Option::is_some))
        .min()
        .unwrap_or(0);
    for row in &mut logo {
        let end = row.iter().rposition(Option::is_some).map_or(0, |i| i + 1);
        row.truncate(end);
        row.drain(..left.min(end));
    }
    logo
}

/// Quita las secuencias CSI que no son de color (las de color terminan en 'm').
fn keep_colors(raw: &str) -> String {
    let mut out = String::new();
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' || chars.peek() != Some(&'[') {
            out.push(c);
            continue;
        }
        let mut seq = String::from(c);
        for n in chars.by_ref() {
            seq.push(n);
            if n.is_ascii_alphabetic() {
                break;
            }
        }
        if seq.ends_with('m') {
            out.push_str(&seq);
        }
    }
    out
}

fn fastfetch(user: &[String], extra: &[&str]) -> String {
    let result = Command::new("fastfetch")
        .args(user)
        .args(extra)
        .args(["--pipe", "false"])
        .output();
    match result {
        Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).into_owned(),
        Ok(o) => {
            eprintln!("fastfetch falló: {}", String::from_utf8_lossy(&o.stderr).trim());
            exit(1);
        }
        Err(e) => {
            eprintln!("No se pudo ejecutar fastfetch: {e}");
            exit(1);
        }
    }
}

fn get_logo(user: &[String]) -> Logo {
    // Con solo el módulo "break", la salida es únicamente el logo
    let mut raw = fastfetch(user, &["--structure", "break"]);
    // Las imágenes (kitty, sixel, iterm) no se pueden girar: se usa el logo ASCII
    if ["\x1b_G", "\x1bP", "\x1b]1337"].iter().any(|m| raw.contains(m)) {
        raw = fastfetch(user, &["--structure", "break", "--logo-type", "builtin"]);
    }
    parse_logo(&raw)
}

fn get_info(user: &[String]) -> Vec<String> {
    keep_colors(&fastfetch(user, &["--logo", "none"]))
        .trim_end()
        .lines()
        .map(String::from)
        .collect()
}

fn term_rows() -> Option<usize> {
    let tty = File::open("/dev/tty").ok()?;
    let o = Command::new("stty").arg("size").stdin(tty).output().ok()?;
    String::from_utf8_lossy(&o.stdout)
        .split_whitespace()
        .next()?
        .parse()
        .ok()
        .filter(|&rows| rows > 0)
}

/// Un fotograma: una cadena por línea de pantalla.
fn render(logo: &Logo, info: &[String], angle: f64, height: usize) -> Vec<String> {
    let width = logo.iter().map(Vec::len).max().unwrap_or(0).max(1);
    (0..height)
        .map(|i| {
            let art = rotate(logo.get(i).map_or(&[][..], Vec::as_slice), width, angle);
            let text = info.get(i).map_or("", String::as_str);
            format!("{art}   {text}\x1b[0m")
        })
        .collect()
}

/// Escribe el fotograma en las primeras filas, sin ajuste de línea.
fn paint<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::from("\x1b[?7l");
    for (i, line) in lines.enumerate() {
        out += &format!("\x1b[{};1H\x1b[2K{line}", i + 1);
    }
    out + "\x1b[?7h"
}

/// Indica qué proceso de fondo anima la terminal de esta shell.
fn pid_file(shell: u32) -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    dir.join(format!("spinfetch-{shell}.pid"))
}

/// ¿Está la shell esperando en el prompt (sin ningún comando en primer plano)?
fn at_prompt(shell: u32) -> Option<bool> {
    let stat = fs::read_to_string(format!("/proc/{shell}/stat")).ok()?;
    let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
    Some(fields.get(2)? == fields.get(5)?) // pgrp == tpgid
}

/// Proceso de fondo: repite los fotogramas que recibe por la entrada estándar.
fn animate(shell: u32) -> io::Result<()> {
    let mut data = String::new();
    io::stdin().read_to_string(&mut data)?;
    let frames: Vec<&str> = data.split('\0').collect();
    let mut tty = OpenOptions::new().write(true).open("/dev/tty")?;
    let me = std::process::id().to_string();
    let file = pid_file(shell);
    let mut rows = term_rows().unwrap_or(24);
    for (n, frame) in frames.iter().cycle().enumerate() {
        thread::sleep(Duration::from_secs_f64(1.0 / FPS));
        // Otra instancia o --stop: terminar
        if fs::read_to_string(&file).ok().and_then(|t| t.lines().next().map(String::from)) != Some(me.clone()) {
            break;
        }
        // La shell ha muerto: terminar
        let Some(idle) = at_prompt(shell) else { break };
        // Con un comando en marcha (vim, htop...) no se dibuja nada
        if !idle {
            continue;
        }
        if n % 10 == 0 {
            rows = term_rows().unwrap_or(rows);
        }
        let height = frame.lines().count().min(rows.saturating_sub(6));
        // Guardar cursor, reservar la zona, dibujar y volver, en una sola escritura
        let out = format!(
            "\x1b7\x1b[{};{rows}r{}\x1b8",
            height + 1,
            paint(frame.lines().take(height))
        );
        if tty.write_all(out.as_bytes()).is_err() {
            break;
        }
    }
    Ok(())
}

fn main() -> io::Result<()> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_some_and(|a| a == "--animate") {
        let shell = args.get(1).and_then(|p| p.parse().ok());
        return shell.map_or(Ok(()), animate);
    }

    let shell = parent_id();
    if args.iter().any(|a| a == "--stop") {
        let _ = fs::remove_file(pid_file(shell));
        print!("\x1b7\x1b[r\x1b8"); // libera la zona reservada
        return io::stdout().flush();
    }

    // Integración con bash SIN redefinir clear:
    // un trap DEBUG detecta `clear` (incluso /usr/bin/clear o `command clear`) y
    // PROMPT_COMMAND baja el cursor a height+1 antes de pintar el prompt.
    // Ctrl+L se enlaza con `bind -x` (los macros de `bind` desactivan la tecla
    // en bash 5.2.37): limpia, baja el cursor y bash redibuja la línea en curso.
    if args.iter().any(|a| a == "--init") {
        println!(r#"_spinfetch_rows() {{"#);
        println!(r#"    local f="${{XDG_RUNTIME_DIR:-/tmp}}/spinfetch-$$.pid" pid h"#);
        println!(r#"    [[ -r $f ]] || return 1"#);
        println!(r#"    {{ IFS= read -r pid; IFS= read -r h; }} < "$f" || :"#);
        println!(r#"    [[ $pid =~ ^[0-9]+$ && $h =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null || return 1"#);
        println!(r#"    printf '%s\n' "$((h + 1))""#);
        println!(r#"}}"#);
        println!(r#"_spinfetch_down() {{ local r; r=$(_spinfetch_rows) || return 0; printf '\033[%s;1H' "$r"; }}"#);
        println!(r#"_spinfetch_ctrl_l() {{ printf '\033[2J\033[3J'; _spinfetch_down; }}"#);
        println!(r#"_spinfetch_debug() {{ case $BASH_COMMAND in *clear*) _spinfetch_clear_pending=1 ;; esac; }}"#);
        println!(r#"_spinfetch_prompt() {{"#);
        println!(r#"    [[ ${{_spinfetch_clear_pending:-0}} == 1 ]] || return 0"#);
        println!(r#"    _spinfetch_clear_pending=0"#);
        println!(r#"    _spinfetch_down"#);
        println!(r#"}}"#);
        println!(r#"[[ $- == *i* ]] && {{"#);
        println!(r#"    if [[ -z $(trap -p DEBUG) ]]; then"#);
        println!(r#"        trap '_spinfetch_debug' DEBUG"#);
        println!(r#"    else"#);
        println!(r#"        _spinfetch_t=$(trap -p DEBUG); _spinfetch_t=${{_spinfetch_t#*\'}}; _spinfetch_t=${{_spinfetch_t%\'}}"#);
        println!(r#"        trap "${{_spinfetch_t}}; _spinfetch_debug" DEBUG"#);
        println!(r#"    fi"#);
        println!(r#"    case ";$PROMPT_COMMAND;" in *";_spinfetch_prompt;"*) ;; *) PROMPT_COMMAND="_spinfetch_prompt${{PROMPT_COMMAND:+;$PROMPT_COMMAND}}" ;; esac"#);
        println!(r#"    bind -x '"\C-l": _spinfetch_ctrl_l'"#);
        println!(r#"}}"#);
        return Ok(());
    }
    if args.iter().any(|a| a == "--clear") {
        print!("\x1b[H\x1b[2J\x1b[3J");
        return io::stdout().flush();
    }

    // Un primer argumento numérico es la velocidad; el resto va a fastfetch
    let mut period = 4.0;
    if let Some(p) = args.first().and_then(|a| a.parse::<f64>().ok()) {
        if !p.is_finite() || p <= 0.0 {
            eprintln!("Los segundos por vuelta deben ser mayores que 0");
            exit(1);
        }
        period = p;
        args.remove(0);
    }
    let logo = get_logo(&args);
    let info = get_info(&args);
    let full = logo.len().max(info.len());

    let rows = term_rows();
    let (true, Some(rows)) = (io::stdout().is_terminal(), rows) else {
        for line in render(&logo, &info, 0.0, full) {
            println!("{line}");
        }
        return Ok(());
    };
    // Toda la salida de fastfetch (logo + info + bloques de color) queda en la
    // zona fija de arriba, dejando al menos 6 filas para escribir abajo.
    let height = full.min(rows.saturating_sub(6));

    let count = (period * FPS).round().clamp(8.0, 1200.0) as usize;
    let frames: Vec<String> = (0..count)
        .map(|i| render(&logo, &info, TAU * i as f64 / count as f64, height).join("\n"))
        .collect();

    // Limpia, dibuja toda la salida de fastfetch arriba y deja el cursor en
    // height+1: justo debajo de los bloques de colores de fastfetch.
    print!(
        "\x1b[r\x1b[H\x1b[2J\x1b[3J{}\x1b[{};{rows}r\x1b[{};1H",
        paint(frames[0].lines()),
        height + 1,
        height + 1
    );
    io::stdout().flush()?;

    let mut child = Command::new(std::env::current_exe()?)
        .arg("--animate")
        .arg(shell.to_string())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0) // así Ctrl+C no lo mata
        .spawn()?;
    // Línea 1: proceso que anima. Línea 2: filas fijas.
    let state = format!("{}\n{height}\n", child.id());
    fs::write(pid_file(shell), state)?;
    if let Some(mut pipe) = child.stdin.take() {
        pipe.write_all(frames.join("\0").as_bytes())?;
    }
    Ok(())
}
