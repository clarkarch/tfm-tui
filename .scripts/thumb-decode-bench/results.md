# Thumbnail decode benchmark

Machine: 2-core Linux, release profile. Output box 144x48 unless noted.
Fixtures come from `~/Pictures` with the other formats transcoded by `ffmpeg`.
Medians over 10 to 15 runs. "decode only" skips the final box-filter resize.

## PNG

| fixture | path | median |
|---|---|---|
| ui.png 3840x1080 | image (current) | 83.1 ms |
| | image decode only | 59.9 ms |
| | zune-png | 82.2 ms |
| | zune-png decode only | 59.5 ms |
| photoish.png 5760x2160 | image (current) | 174.4 ms |
| | image decode only | 146.5 ms |
| | zune-png | 161.2 ms |
| | zune-png decode only | 133.0 ms |

`zune-png` is equal on the flat UI screenshot and about 8% faster on the large
photographic PNG. The resize is 25 to 32 ms of the total on 12 MP sources.

## JPEG

| fixture | path | median |
|---|---|---|
| photo.jpg 5760x2160 | jpeg-decoder scaled (current) | 76.9 ms |
| | zune-jpeg scaled (1/8) | 50.3 ms |
| | zune-jpeg full | 149.9 ms |
| photo.jpg, box 400x240 | jpeg-decoder scaled | 79.7 ms |
| | zune-jpeg scaled | 53.5 ms |
| ui.jpg 3840x1080 | jpeg-decoder scaled | 25.7 ms |
| | zune-jpeg scaled | 23.4 ms |

Both scaled lanes decode at 1/8 for these sources, so the difference is the
decoder, not the scale choice. `zune-jpeg` 0.5.17 is about 35% faster on the
large photo and about 9% on the UI screenshot.

## WebP

| fixture | path | median |
|---|---|---|
| ui.webp 3840x1080 | image-webp (current) | 162.8 ms |
| | libwebp via `webp` crate | 67.8 ms |
| photo.webp 5760x2160 | image-webp | 548 ms |
| | libwebp | 388 ms |

libwebp is 2.4x faster on the UI capture and about 1.4x on the 12 MP one. It is
a C dependency (`libwebp-sys`).

## GIF, TIFF, BMP, SVG (no alternative measured)

| fixture | median full | median decode |
|---|---|---|
| ui.gif 3840x1080 | 75.0 ms | 53.9 ms |
| ui.tiff 3840x1080 | 54.2 ms | 30.9 ms |
| ui.bmp 3840x1080 | 43.8 ms | 40.4 ms |

`resvg` renders a 240x120 SVG into a 96x48 box in 0.15 ms. SVG is a capability
add, not a speed problem.

## Video keyframes

Every run seeks to 1 s and writes one PNG frame at a 144x48 box. Medians over 5
runs after a warm-up, on the same 2-core machine.

| fixture | seek only | `-skip_frame nokey` | speedup |
|---|---|---|---|
| mousetest-TTY.mp4 1920x1080 60 fps | 503 ms | 201 ms | 2.5x |
| mousetest-clean.mp4 1936x1360 60 fps | 634 ms | 227 ms | 2.8x |
| preview.mp4 1920x1080 90 fps | 241 ms | 185 ms | 1.3x |

The gain depends on the keyframe interval: a short GOP leaves the decoder little
to skip, while a long one saves most of the forward decode.

## Reproduce

```sh
cd .scripts/thumb-decode-bench
cargo run --release -- /path/to/file.png 15 144 48
```
