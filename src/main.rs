// wallswitch: minimalistischer Wallpaper-Wechsler für X11.
// Mausrad/Pfeiltasten = auswählen, Leertaste = setzen, Enter = setzen + schließen, Esc/q/Rechtsklick = schließen.
// Gesetzt wird über das Wallpaper-Deck-Plugin von Xoctalia (Bilder nativ, Videos über vxwall).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use ab_glyph::{point, Font, FontVec, PxScale, ScaleFont};
use x11rb::connection::Connection;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event;
use x11rb::wrapper::ConnectionExt as _;

const IMAGE_EXT: &[&str] = &["jpg", "jpeg", "png", "webp"];
const VIDEO_EXT: &[&str] = &["mp4", "webm", "mkv", "mov"];
const DECK: &str = "ishan0121/wallpaper-deck:service";
const BG: u32 = 0xB0000000; // vormultipliziertes Schwarz, ~70 % deckend

struct Item {
    path: PathBuf,
    video: bool,
}

// ── Wallpaper finden ──────────────────────────────────────────────────────────

fn ext_of(p: &Path) -> String {
    p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

fn scan(dir: &Path, depth: u32, out: &mut Vec<Item>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if e.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        if p.is_dir() {
            if depth > 0 {
                scan(&p, depth - 1, out);
            }
            continue;
        }
        let ext = ext_of(&p);
        if IMAGE_EXT.contains(&ext.as_str()) || VIDEO_EXT.contains(&ext.as_str()) {
            out.push(Item { video: VIDEO_EXT.contains(&ext.as_str()), path: p });
        }
    }
}

fn msg_bin() -> &'static str {
    if Command::new("noctalia").arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok() {
        "noctalia"
    } else {
        "xoctalia"
    }
}

// Aktuelles Wallpaper: laufendes Video (video.json des Decks), sonst Xoctalias Bild.
fn current_wallpaper(home: &Path, msg: &str) -> Option<PathBuf> {
    let state = env::var_os("XDG_STATE_HOME").map(PathBuf::from).unwrap_or(home.join(".local/state"));
    if let Ok(s) = fs::read_to_string(state.join("xoctalia/plugins/data/ishan0121/wallpaper-deck/video.json")) {
        // {"*":"/pfad"} → der zweite String in Anführungszeichen
        if let Some(p) = s.split('"').nth(3) {
            return Some(PathBuf::from(p));
        }
    }
    let out = Command::new(msg).args(["msg", "wallpaper-get"]).output().ok()?;
    let p = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (!p.is_empty()).then(|| PathBuf::from(p))
}

fn apply(msg: &'static str, item: &Item) {
    let path = item.path.clone();
    let video = item.video;
    thread::spawn(move || {
        let ok = Command::new(msg)
            .args(["msg", "plugin", DECK, "all", "apply"])
            .arg(&path)
            .stdout(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok && !video {
            let _ = Command::new(msg).args(["msg", "wallpaper-set"]).arg(&path).status();
        }
    });
}

// ── Vorschaubilder ────────────────────────────────────────────────────────────

fn video_filter(w: u32, h: u32) -> String {
    format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h}")
}

fn bgra_to_px(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).map(|c| u32::from_le_bytes([c[0], c[1], c[2], 255])).collect()
}

fn px_to_bytes(px: &[u32]) -> Vec<u8> {
    px.iter().flat_map(|p| p.to_le_bytes()).collect()
}

fn video_frame(path: &Path, w: u32, h: u32, seek: &str) -> Option<Vec<u32>> {
    let out = Command::new("ffmpeg")
        .args(["-loglevel", "error", "-nostdin", "-ss", seek, "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-an", "-vf", &video_filter(w, h), "-pix_fmt", "bgra", "-f", "rawvideo", "-"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    (out.stdout.len() == (w * h * 4) as usize).then(|| bgra_to_px(&out.stdout))
}

fn make_thumb(item: &Item, w: u32, h: u32, cache: &Path) -> Option<Vec<u32>> {
    let meta = fs::metadata(&item.path).ok()?;
    let mut hs = DefaultHasher::new();
    (&item.path, meta.len(), meta.modified().ok(), w, h).hash(&mut hs);
    let file = cache.join(format!("{:016x}.bgra", hs.finish()));
    if let Ok(b) = fs::read(&file) {
        if b.len() == (w * h * 4) as usize {
            return Some(bgra_to_px(&b));
        }
    }
    let px = if item.video {
        video_frame(&item.path, w, h, "1").or_else(|| video_frame(&item.path, w, h, "0"))?
    } else {
        let img = image::open(&item.path).ok()?;
        let img = img.resize_to_fill(w, h, image::imageops::FilterType::Triangle).to_rgba8();
        img.pixels()
            .map(|p| {
                let a = p[3] as u32;
                let [r, g, b] = [p[0] as u32 * a / 255, p[1] as u32 * a / 255, p[2] as u32 * a / 255];
                0xff00_0000 | r << 16 | g << 8 | b
            })
            .collect()
    };
    let _ = fs::write(&file, px_to_bytes(&px));
    Some(px)
}

// ── Live-Vorschau (ffmpeg dekodiert in Kartengröße, Endlosschleife) ──────────

struct Player {
    child: Child,
    frame: Arc<Mutex<(u64, Vec<u32>)>>,
}

impl Player {
    fn start(path: &Path, w: u32, h: u32) -> Option<Player> {
        let mut child = Command::new("ffmpeg")
            .args(["-loglevel", "error", "-nostdin", "-stream_loop", "-1", "-re", "-i"])
            .arg(path)
            .args(["-an", "-vf", &video_filter(w, h), "-pix_fmt", "bgra", "-f", "rawvideo", "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut out = child.stdout.take()?;
        let frame = Arc::new(Mutex::new((0u64, Vec::new())));
        let f = frame.clone();
        thread::spawn(move || {
            let mut buf = vec![0u8; (w * h * 4) as usize];
            while out.read_exact(&mut buf).is_ok() {
                let px = bgra_to_px(&buf);
                let mut g = f.lock().unwrap();
                g.0 += 1;
                g.1 = px;
            }
        });
        Some(Player { child, frame })
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ── Zeichnen (Puffer in vormultipliziertem ARGB) ─────────────────────────────

struct Canvas {
    w: i32,
    h: i32,
    px: Vec<u32>,
}

#[derive(Clone, Copy)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Rect {
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
}

#[inline]
fn blend(dst: &mut u32, src: u32, a: u32) {
    // src deckend (Alpha 255), a = 0..=255
    let inv = 255 - a;
    let ch = |s: u32, d: u32, sh: u32| (((s >> sh & 255) * a + (d >> sh & 255) * inv) / 255) << sh;
    *dst = ch(src, *dst, 24) | ch(src, *dst, 16) | ch(src, *dst, 8) | ch(src, *dst, 0);
}

#[inline]
fn dim(c: u32, f: u32) -> u32 {
    let ch = |sh: u32| ((c >> sh & 255) * f / 255) << sh;
    0xff00_0000 | ch(16) | ch(8) | ch(0)
}

// Abdeckung einer abgerundeten Ecke (Kantenglättung) für Pixel (lx, ly) in einem w×h-Rechteck mit Radius r.
#[inline]
fn corner(lx: f32, ly: f32, w: f32, h: f32, r: f32) -> f32 {
    let cx = if lx < r { r } else if lx > w - r { w - r } else { return 1.0 };
    let cy = if ly < r { r } else if ly > h - r { h - r } else { return 1.0 };
    let d = ((lx - cx).powi(2) + (ly - cy).powi(2)).sqrt();
    (r - d + 0.5).clamp(0.0, 1.0)
}

impl Canvas {
    // src (sw×sh) skaliert nach r, abgerundet, abgedunkelt (shade 0..255), mit Deckkraft alpha (0..1).
    // src = None: Platzhalter-Fläche.
    fn card(&mut self, src: Option<(&[u32], i32, i32)>, r: Rect, radius: f32, shade: u32, alpha: f32) {
        let x0 = r.x.max(0);
        let x1 = (r.x + r.w).min(self.w);
        let y0 = r.y.max(0);
        let y1 = (r.y + r.h).min(self.h);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let xs: Vec<usize> = match src {
            Some((_, sw, _)) => (x0..x1).map(|x| ((x - r.x) as i64 * sw as i64 / r.w as i64) as usize).collect(),
            None => Vec::new(),
        };
        for y in y0..y1 {
            let ly = (y - r.y) as f32 + 0.5;
            let row = (y * self.w) as usize;
            let srow = src.map(|(_, sw, sh)| ((y - r.y) as i64 * sh as i64 / r.h as i64) as usize * sw as usize);
            // schneller Pfad: deckende Zeile ohne Ecken → nur kopieren
            if let (Some((s, sw, _)), Some(sr), true) = (src, srow, alpha >= 0.999 && shade >= 255 && ly > radius && ly < r.h as f32 - radius) {
                let dst = &mut self.px[row + x0 as usize..row + x1 as usize];
                if sw == r.w {
                    let off = sr + (x0 - r.x) as usize;
                    dst.copy_from_slice(&s[off..off + dst.len()]);
                } else {
                    for (d, &sx) in dst.iter_mut().zip(&xs) {
                        *d = s[sr + sx];
                    }
                }
                continue;
            }
            for (i, x) in (x0..x1).enumerate() {
                let lx = (x - r.x) as f32 + 0.5;
                let cov = corner(lx, ly, r.w as f32, r.h as f32, radius);
                if cov <= 0.0 {
                    continue;
                }
                let c = match (src, srow) {
                    (Some((s, _, _)), Some(sr)) => s[sr + xs[i]],
                    _ => 0xff1c1c1f,
                };
                let a = (alpha * cov * 255.0) as u32;
                blend(&mut self.px[row + x as usize], dim(c, shade), a);
            }
        }
    }

    fn text(&mut self, font: &FontVec, size: f32, s: &str, cx: i32, baseline: i32, color: u32, alpha: f32) {
        let sf = font.as_scaled(PxScale::from(size));
        let mut width = 0.0;
        let mut prev = None;
        for c in s.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                width += sf.kern(p, id);
            }
            width += sf.h_advance(id);
            prev = Some(id);
        }
        let mut x = cx as f32 - width / 2.0;
        let mut prev = None;
        for c in s.chars() {
            let id = sf.glyph_id(c);
            if let Some(p) = prev {
                x += sf.kern(p, id);
            }
            let g = id.with_scale_and_position(sf.scale(), point(x, baseline as f32));
            x += sf.h_advance(id);
            prev = Some(id);
            let Some(og) = font.outline_glyph(g) else { continue };
            let b = og.px_bounds();
            og.draw(|gx, gy, cov| {
                let px = b.min.x as i32 + gx as i32;
                let py = b.min.y as i32 + gy as i32;
                if px >= 0 && py >= 0 && px < self.w && py < self.h {
                    blend(&mut self.px[(py * self.w + px) as usize], color, (cov * alpha * 255.0) as u32);
                }
            });
        }
    }
}

// ── X11 ───────────────────────────────────────────────────────────────────────

fn present<C: Connection>(conn: &C, win: Window, gc: Gcontext, cv: &Canvas, r: Rect) -> Result<(), Box<dyn std::error::Error>> {
    let x0 = r.x.max(0);
    let y0 = r.y.max(0);
    let x1 = (r.x + r.w).min(cv.w);
    let y1 = (r.y + r.h).min(cv.h);
    if x0 >= x1 || y0 >= y1 {
        return Ok(());
    }
    let w = (x1 - x0) as usize;
    let rows_per = ((conn.maximum_request_bytes() - 64) / (w * 4)).max(1);
    let mut y = y0;
    while y < y1 {
        let n = (rows_per as i32).min(y1 - y);
        let mut data = Vec::with_capacity(w * n as usize * 4);
        for yy in y..y + n {
            let s = (yy * cv.w + x0) as usize;
            for p in &cv.px[s..s + w] {
                data.extend_from_slice(&p.to_le_bytes());
            }
        }
        conn.put_image(ImageFormat::Z_PIXMAP, win, gc, w as u16, n as u16, x0 as i16, y as i16, 0, 32, &data)?;
        y += n;
    }
    conn.flush()?;
    Ok(())
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let home = PathBuf::from(env::var_os("HOME").ok_or("HOME fehlt")?);
    let mut dirs: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    if dirs.is_empty() {
        dirs.push(home.join("Pictures/Wallpapers"));
    }
    let mut items = Vec::new();
    for d in &dirs {
        scan(d, 3, &mut items);
    }
    if items.is_empty() {
        eprintln!("wallswitch: keine Wallpaper in {:?}", dirs);
        std::process::exit(1);
    }
    items.sort_by_key(|i| i.path.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    let msg = msg_bin();
    let mut current = current_wallpaper(&home, msg).and_then(|c| items.iter().position(|i| i.path == c));
    let mut sel = current.unwrap_or(0);
    let mut pos = sel as f32;

    // Fenster: rahmenlos (override-redirect) über dem Monitor mit dem Mauszeiger, 32 Bit für Transparenz
    let (conn, screen_num) = x11rb::connect(None)?;
    let screen = &conn.setup().roots[screen_num];
    let root = screen.root;
    let ptr = conn.query_pointer(root)?.reply()?;
    let mons = conn.randr_get_monitors(root, true)?.reply()?.monitors;
    let (mx, my, mw, mh) = mons
        .iter()
        .map(|m| (m.x as i32, m.y as i32, m.width as i32, m.height as i32))
        .find(|&(x, y, w, h)| (x..x + w).contains(&(ptr.root_x as i32)) && (y..y + h).contains(&(ptr.root_y as i32)))
        .unwrap_or((0, 0, screen.width_in_pixels as i32, screen.height_in_pixels as i32));
    let visual = screen
        .allowed_depths
        .iter()
        .filter(|d| d.depth == 32)
        .flat_map(|d| d.visuals.iter())
        .find(|v| v.class == VisualClass::TRUE_COLOR)
        .ok_or("kein 32-Bit-Visual")?
        .visual_id;
    let cmap = conn.generate_id()?;
    conn.create_colormap(ColormapAlloc::NONE, cmap, root, visual)?;
    let win = conn.generate_id()?;
    conn.create_window(
        32,
        win,
        root,
        mx as i16,
        my as i16,
        mw as u16,
        mh as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        visual,
        &CreateWindowAux::new()
            .background_pixel(0)
            .border_pixel(0)
            .colormap(cmap)
            .override_redirect(1)
            .event_mask(EventMask::EXPOSURE | EventMask::KEY_PRESS | EventMask::BUTTON_PRESS),
    )?;
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_NAME, AtomEnum::STRING, b"wallswitch")?;
    conn.change_property8(PropMode::REPLACE, win, AtomEnum::WM_CLASS, AtomEnum::STRING, b"wallswitch\0wallswitch\0")?;
    let gc = conn.generate_id()?;
    conn.create_gc(gc, win, &CreateGCAux::new())?;
    conn.map_window(win)?;
    conn.flush()?;

    // Tastatur + Maus greifen (wie rofi); der WM kann kurz noch selbst einen Grab halten
    let mut grabbed = false;
    for _ in 0..100 {
        let k = conn.grab_keyboard(true, win, x11rb::CURRENT_TIME, GrabMode::ASYNC, GrabMode::ASYNC)?.reply()?;
        if k.status == GrabStatus::SUCCESS {
            grabbed = true;
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    if !grabbed {
        return Err("Tastatur konnte nicht gegriffen werden".into());
    }
    for _ in 0..100 {
        let p = conn
            .grab_pointer(true, win, EventMask::BUTTON_PRESS, GrabMode::ASYNC, GrabMode::ASYNC, x11rb::NONE, x11rb::NONE, x11rb::CURRENT_TIME)?
            .reply()?;
        if p.status == GrabStatus::SUCCESS {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    let min_kc = conn.setup().min_keycode;
    let km = conn.get_keyboard_mapping(min_kc, conn.setup().max_keycode - min_kc + 1)?.reply()?;
    let keysym = |kc: u8| km.keysyms.get((kc - min_kc) as usize * km.keysyms_per_keycode as usize).copied().unwrap_or(0);

    // Kartengröße: halbe Monitorbreite, 16:9
    let cw = (mw as f32 * if mw < mh { 0.8 } else { 0.5 }).min(mh as f32 * 0.5 * 16.0 / 9.0).round() as i32;
    let ch = (cw as f32 * 9.0 / 16.0).round() as i32;

    // Vorschaubilder im Hintergrund laden (mit Cache)
    let cache = env::var_os("XDG_CACHE_HOME").map(PathBuf::from).unwrap_or(home.join(".cache")).join("wallswitch");
    let _ = fs::create_dir_all(&cache);
    let items = Arc::new(items);
    let mut thumbs: Vec<Option<Vec<u32>>> = vec![None; items.len()];
    let (tx, rx) = mpsc::channel();
    // Reihenfolge: vom ausgewählten aus nach außen, damit das Sichtbare zuerst kommt
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| (i as i64 - sel as i64).abs());
    let order = Arc::new(order);
    let next = Arc::new(AtomicUsize::new(0));
    let workers = thread::available_parallelism().map(|n| n.get()).unwrap_or(4).min(8);
    for _ in 0..workers {
        let (items, order, next, tx, cache) = (items.clone(), order.clone(), next.clone(), tx.clone(), cache.clone());
        thread::spawn(move || loop {
            let n = next.fetch_add(1, Ordering::Relaxed);
            let Some(&i) = order.get(n) else { break };
            if let Some(t) = make_thumb(&items[i], cw as u32, ch as u32, &cache) {
                if tx.send((i, t)).is_err() {
                    break;
                }
            }
        });
    }
    drop(tx);

    let font = Command::new("fc-match")
        .args(["-f", "%{file}", "sans:bold"])
        .output()
        .ok()
        .and_then(|o| fs::read(String::from_utf8_lossy(&o.stdout).trim()).ok())
        .and_then(|b| FontVec::try_from_vec(b).ok());

    let mut cv = Canvas { w: mw, h: mh, px: vec![BG; (mw * mh) as usize] };
    let mut player: Option<(usize, Player)> = None;
    let mut last_frame = 0u64;
    let mut rects: Vec<(usize, Rect)> = Vec::new();
    let mut dirty = true;
    let mut last = Instant::now();
    let n = items.len();

    'main: loop {
        // Eingaben
        while let Some(ev) = conn.poll_for_event()? {
            match ev {
                Event::Expose(_) => dirty = true,
                Event::KeyPress(e) => match keysym(e.detail) {
                    0xff1b | 0x71 => break 'main,                                // Esc, q
                    0x20 => {                                                    // Leertaste
                        apply(msg, &items[sel]);
                        current = Some(sel);
                        dirty = true;
                    }
                    0xff0d | 0xff8d => {                                         // Enter
                        apply(msg, &items[sel]);
                        break 'main;
                    }
                    0xff51 | 0xff52 | 0xff55 => sel = sel.saturating_sub(1),     // ← ↑ Bild↑
                    0xff53 | 0xff54 | 0xff56 => sel = (sel + 1).min(n - 1),      // → ↓ Bild↓
                    0xff50 => sel = 0,                                           // Pos1
                    0xff57 => sel = n - 1,                                       // Ende
                    _ => {}
                },
                Event::ButtonPress(e) => match e.detail {
                    4 | 6 => sel = sel.saturating_sub(1),
                    5 | 7 => sel = (sel + 1).min(n - 1),
                    3 => break 'main,
                    1 => match rects.iter().rev().find(|(_, r)| r.contains(e.event_x as i32, e.event_y as i32)) {
                        Some(&(i, _)) if i == sel => {
                            apply(msg, &items[sel]);
                            current = Some(sel);
                            dirty = true;
                        }
                        Some(&(i, _)) => sel = i,
                        None => break 'main,
                    },
                    _ => {}
                },
                _ => {}
            }
        }

        // neue Vorschaubilder
        while let Ok((i, t)) = rx.try_recv() {
            thumbs[i] = Some(t);
            dirty = true;
        }

        // Animation: pos gleitet zu sel
        let now = Instant::now();
        let dt = (now - last).as_secs_f32();
        last = now;
        let target = sel as f32;
        let moving = (target - pos).abs() > 0.001;
        if moving {
            pos += (target - pos) * (1.0 - (-dt * 14.0).exp());
            if (target - pos).abs() < 0.002 {
                pos = target;
            }
            dirty = true;
        }

        // Live-Vorschau für das ausgewählte Video, sobald die Auswahl steht
        if player.as_ref().is_some_and(|(i, _)| *i != sel) {
            player = None;
            dirty = true;
        }
        if player.is_none() && items[sel].video && (pos - target).abs() < 0.05 {
            player = Player::start(&items[sel].path, cw as u32, ch as u32).map(|p| (sel, p));
            last_frame = 0;
        }
        let mut frame_dirty = false;
        if let Some((_, p)) = &player {
            let id = p.frame.lock().unwrap().0;
            if id != last_frame {
                last_frame = id;
                frame_dirty = true;
            }
        }

        if dirty || frame_dirty {
            let frame = player.as_ref().map(|(_, p)| p.frame.lock().unwrap().1.clone()).filter(|f| !f.is_empty());
            // nur ein neuer Videoframe: bloß die ausgewählte Karte neu zeichnen (sie überlappt in Ruhe nichts)
            let partial = !dirty;
            if !partial {
                cv.px.fill(BG);
                rects.clear();
            }
            let cx = mw / 2;
            let cy = (mh as f32 * 0.46) as i32;
            // vom äußersten zum ausgewählten zeichnen, damit es oben liegt
            let lo = (pos.floor() as i64 - 4).max(0) as usize;
            let hi = ((pos.ceil() as i64 + 4) as usize).min(n - 1);
            let mut idx: Vec<usize> = (lo..=hi).collect();
            idx.sort_by(|a, b| (*b as f32 - pos).abs().total_cmp(&(*a as f32 - pos).abs()));
            let mut sel_rect = Rect { x: 0, y: 0, w: 0, h: 0 };
            for i in idx {
                let d = i as f32 - pos;
                let ad = d.abs();
                let scale = 1.0 - 0.32 * ad.min(1.0) - 0.1 * (ad - 1.0).clamp(0.0, 2.0);
                let off = if ad <= 1.0 { ad * cw as f32 * 0.9 } else { cw as f32 * 0.9 + (ad - 1.0) * cw as f32 * 0.62 };
                let x = cx as f32 + d.signum() * off;
                let (w, h) = (cw as f32 * scale, ch as f32 * scale);
                let r = Rect { x: (x - w / 2.0).round() as i32, y: (cy as f32 - h / 2.0).round() as i32, w: w.round() as i32, h: h.round() as i32 };
                let alpha = (3.4 - ad).clamp(0.0, 1.0);
                let shade = (255.0 * (1.0 - 0.55 * ad.min(1.0))) as u32;
                let radius = 16.0 * scale;
                if partial {
                    if i != sel {
                        continue;
                    }
                    for y in (r.y - 6).max(0)..(r.y + r.h + 6).min(mh) {
                        let row = (y * mw) as usize;
                        cv.px[row + (r.x - 6).max(0) as usize..row + (r.x + r.w + 6).min(mw) as usize].fill(BG);
                    }
                }
                if current == Some(i) {
                    let b = (3.0 * scale).max(2.0).round() as i32;
                    let rr = Rect { x: r.x - b, y: r.y - b, w: r.w + 2 * b, h: r.h + 2 * b };
                    cv.card(Some((&[0xffffffff], 1, 1)), rr, radius + b as f32, shade, alpha * 0.85);
                }
                let src = match (&frame, &thumbs[i]) {
                    (Some(f), _) if i == sel => Some((f.as_slice(), cw, ch)),
                    (_, Some(t)) => Some((t.as_slice(), cw, ch)),
                    _ => None,
                };
                cv.card(src, r, radius, shade, alpha);
                if items[i].video {
                    if let Some(font) = &font {
                        let fs = 13.0 * scale;
                        let bw = (46.0 * scale) as i32;
                        let bh = (22.0 * scale) as i32;
                        let br = Rect { x: r.x + (12.0 * scale) as i32, y: r.y + (12.0 * scale) as i32, w: bw, h: bh };
                        cv.card(Some((&[0xff000000], 1, 1)), br, bh as f32 / 2.0, 255, alpha * 0.55);
                        cv.text(font, fs, "LIVE", br.x + bw / 2, br.y + (bh as f32 * 0.7) as i32, dim(0xffffffff, shade), alpha);
                    }
                }
                if i == sel {
                    sel_rect = Rect { x: r.x - 6, y: r.y - 6, w: r.w + 12, h: r.h + 12 };
                }
                if !partial {
                    rects.push((i, r));
                }
            }
            if let (false, Some(font)) = (partial, &font) {
                let name = items[sel].path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let name = name.strip_suffix(".1920x1080").unwrap_or(&name);
                let ty = cy + ch / 2 + 44;
                cv.text(font, 24.0, name, cx, ty, 0xffffffff, 0.95);
                let info = format!("{} / {}{}", sel + 1, n, if current == Some(sel) { "  ·  aktiv" } else { "" });
                cv.text(font, 16.0, &info, cx, ty + 28, 0xffffffff, 0.55);
            }
            if dirty {
                present(&conn, win, gc, &cv, Rect { x: 0, y: 0, w: mw, h: mh })?;
            } else {
                present(&conn, win, gc, &cv, sel_rect)?;
            }
            dirty = false;
        }

        thread::sleep(Duration::from_millis(if moving || player.is_some() { 5 } else { 12 }));
    }

    drop(player);
    let _ = conn.ungrab_keyboard(x11rb::CURRENT_TIME);
    let _ = conn.ungrab_pointer(x11rb::CURRENT_TIME);
    let _ = conn.destroy_window(win);
    let _ = conn.flush();
    Ok(())
}
