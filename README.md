# wallswitch

A minimalist wallpaper switcher for X11, written in Rust.

On launch it opens a dimmed overlay on the monitor under the mouse pointer and shows all your wallpapers as a carousel: still images and videos (live wallpapers) mixed together. When a video is selected, it plays right inside its card as a live preview.

| Input | Action |
|---|---|
| Mouse wheel / arrow keys | select |
| Space / click on the selected card | set wallpaper (window stays open) |
| Enter | set and close |
| Esc / q / right click | close |

## Building

```sh
cargo build --release
install -m755 target/release/wallswitch ~/.local/bin/
```

Runtime dependencies: `ffmpeg` (video previews and thumbnails), `fc-match` (font lookup), and a compositor for transparency.

## Usage

```sh
wallswitch                       # ~/Pictures/Wallpapers
wallswitch ~/walls ~/more-walls  # custom folders (scanned up to 3 levels deep)
```

Supported formats: jpg, jpeg, png, webp, mp4, webm, mkv, mov. Thumbnails are cached in `~/.cache/wallswitch`.

## Setting the wallpaper

Wallpapers are applied through [Noctalia](https://github.com/noctalia-dev/noctalia-shell)/[Xoctalia](https://github.com/yanexxbat/xoctalia) and its Wallpaper Deck plugin:

```sh
noctalia msg plugin ishan0121/wallpaper-deck:service all apply <file>
```

If that fails, images fall back to `noctalia msg wallpaper-set <file>`. If you use something else, adjust `apply()` in `src/main.rs`.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE).
