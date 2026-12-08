# wallswitch

Minimalistischer Wallpaper-Wechsler für X11, in Rust.

Beim Start erscheint über dem Monitor mit dem Mauszeiger ein abgedunkeltes Overlay mit allen Wallpapern als Karussell, Bilder und Videos (Live-Wallpaper) gemischt. Das ausgewählte Video spielt direkt in der Karte als Live-Vorschau.

| Eingabe | Aktion |
|---|---|
| Mausrad / Pfeiltasten | auswählen |
| Leertaste / Klick auf die Karte | Wallpaper setzen (Fenster bleibt offen) |
| Enter | setzen und schließen |
| Esc / q / Rechtsklick | schließen |

## Bauen

```sh
cargo build --release
install -m755 target/release/wallswitch ~/.local/bin/
```

Laufzeit-Abhängigkeiten: `ffmpeg` (Video-Vorschau und -Thumbnails), `fc-match` (Schrift), ein Compositor für die Transparenz.

## Benutzung

```sh
wallswitch                      # ~/Pictures/Wallpapers
wallswitch ~/Bilder/Walls ...   # eigene Ordner (bis 3 Ebenen tief)
```

Unterstützt: jpg, jpeg, png, webp, mp4, webm, mkv, mov. Vorschaubilder werden in `~/.cache/wallswitch` zwischengespeichert.

## Setzen

Gesetzt wird über [Noctalia](https://github.com/noctalia-dev/noctalia-shell)/[Xoctalia](https://github.com/yanexxbat/xoctalia) und das Plugin Wallpaper Deck:

```sh
noctalia msg plugin ishan0121/wallpaper-deck:service all apply <datei>
```

Klappt das nicht, wird bei Bildern `noctalia msg wallpaper-set <datei>` genommen. Wer etwas anderes nutzt, passt `apply()` in `src/main.rs` an.

## Lizenz

GPL-3.0-or-later, siehe [LICENSE](LICENSE).
