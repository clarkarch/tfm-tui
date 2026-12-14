# Icon coverage audit

Audit of file-type icon coverage against the pinned Nerd Font in `assets/fonts/MesloLGSNerdFontMono-Regular.ttf`, our semantic manifest (`assets/icons/manifest.toml`) and our category tables (`src/fs/filetype.rs`).

This is a research report only. It does not change production code, the manifest or the font.

Resolution order assumed for every row: exact manifest extension, exact manifest filename, broad category extension, procedural document with the extension badge, generic file.

Status key:

- `covered`: already resolves, and no more specific font glyph was found.
- `upgrade`: already resolves through a category or generic manifest role, but a more specific glyph exists.
- `md`: not covered today, a Material Design glyph fits.
- `nerd`: not covered today, only a non-Material-Design glyph fits.
- `missing`: not covered today and the font has no sensible glyph.

Two structural caveats:

- Filename rules only win when the extension does not already resolve. `docker-compose.yml` resolves through `.yml` (YAML), and `package-lock.json` through `.json`, so a filename entry for them would be shadowed. Filename rules can still apply to `go.mod`, `requirements.txt`, `Cargo.lock`, `yarn.lock`, `bun.lockb` and dotfiles without an extension.
- A double extension such as `.tar.gz` is classified by its final component (`gz`), which is already an archive.

## 1. Font inventory

`13554` mapped codepoints in the source font. Prefixes are the Nerd Font glyph-name sets; the base row is the ordinary Latin/Unicode text face. `indentation-line` is a Seti glyph shipped without its `seti-` prefix, so it is counted as base.

| prefix | glyphs |
|---|---:|
| `md` | 6896 |
| `(base text/unicode)` | 2938 |
| `fa` | 1476 |
| `dev` | 601 |
| `cod` | 540 |
| `oct` | 310 |
| `weather` | 228 |
| `fae` | 170 |
| `seti` | 160 |
| `linux` | 134 |
| `ple` | 33 |
| `custom` | 33 |
| `extra` | 12 |
| `pom` | 11 |
| `pl` | 7 |
| `iec` | 5 |

## 2. Material Design file-concept inventory

### `md-file_*` family

155 glyphs:

- `md-file`, `md-file_account`, `md-file_account_outline`, `md-file_alert`, `md-file_alert_outline`, `md-file_arrow_left_right`
- `md-file_arrow_left_right_outline`, `md-file_arrow_up_down`, `md-file_arrow_up_down_outline`, `md-file_cabinet`, `md-file_cad`, `md-file_cad_box`
- `md-file_cancel`, `md-file_cancel_outline`, `md-file_certificate`, `md-file_certificate_outline`, `md-file_chart`, `md-file_chart_check`
- `md-file_chart_check_outline`, `md-file_chart_outline`, `md-file_check`, `md-file_check_outline`, `md-file_clock`, `md-file_clock_outline`
- `md-file_cloud`, `md-file_cloud_outline`, `md-file_code`, `md-file_code_outline`, `md-file_cog`, `md-file_cog_outline`
- `md-file_compare`, `md-file_delimited`, `md-file_delimited_outline`, `md-file_document`, `md-file_document_alert`, `md-file_document_alert_outline`
- `md-file_document_check`, `md-file_document_check_outline`, `md-file_document_edit`, `md-file_document_edit_outline`, `md-file_document_minus`, `md-file_document_minus_outline`
- `md-file_document_multiple`, `md-file_document_multiple_outline`, `md-file_document_outline`, `md-file_document_plus`, `md-file_document_plus_outline`, `md-file_document_remove`
- `md-file_document_remove_outline`, `md-file_download`, `md-file_download_outline`, `md-file_edit`, `md-file_edit_outline`, `md-file_excel`
- `md-file_excel_box`, `md-file_excel_box_outline`, `md-file_excel_outline`, `md-file_export`, `md-file_export_outline`, `md-file_eye`
- `md-file_eye_outline`, `md-file_find`, `md-file_find_outline`, `md-file_gif_box`, `md-file_hidden`, `md-file_image`
- `md-file_image_marker`, `md-file_image_marker_outline`, `md-file_image_minus`, `md-file_image_minus_outline`, `md-file_image_outline`, `md-file_image_plus`
- `md-file_image_plus_outline`, `md-file_image_remove`, `md-file_image_remove_outline`, `md-file_import`, `md-file_import_outline`, `md-file_jpg_box`
- `md-file_key`, `md-file_key_outline`, `md-file_link`, `md-file_link_outline`, `md-file_lock`, `md-file_lock_open`
- `md-file_lock_open_outline`, `md-file_lock_outline`, `md-file_marker`, `md-file_marker_outline`, `md-file_minus`, `md-file_minus_outline`
- `md-file_move`, `md-file_move_outline`, `md-file_multiple`, `md-file_multiple_outline`, `md-file_music`, `md-file_music_outline`
- `md-file_outline`, `md-file_pdf_box`, `md-file_percent`, `md-file_percent_outline`, `md-file_phone`, `md-file_phone_outline`
- `md-file_plus`, `md-file_plus_outline`, `md-file_png_box`, `md-file_powerpoint`, `md-file_powerpoint_box`, `md-file_powerpoint_box_outline`
- `md-file_powerpoint_outline`, `md-file_presentation_box`, `md-file_question`, `md-file_question_outline`, `md-file_refresh`, `md-file_refresh_outline`
- `md-file_remove`, `md-file_remove_outline`, `md-file_replace`, `md-file_replace_outline`, `md-file_restore`, `md-file_restore_outline`
- `md-file_rotate_left`, `md-file_rotate_left_outline`, `md-file_rotate_right`, `md-file_rotate_right_outline`, `md-file_search`, `md-file_search_outline`
- `md-file_send`, `md-file_send_outline`, `md-file_settings`, `md-file_settings_outline`, `md-file_sign`, `md-file_star`
- `md-file_star_outline`, `md-file_swap`, `md-file_swap_outline`, `md-file_sync`, `md-file_sync_outline`, `md-file_table`
- `md-file_table_box`, `md-file_table_box_multiple`, `md-file_table_box_multiple_outline`, `md-file_table_box_outline`, `md-file_table_outline`, `md-file_tree`
- `md-file_tree_outline`, `md-file_undo`, `md-file_undo_outline`, `md-file_upload`, `md-file_upload_outline`, `md-file_video`
- `md-file_video_outline`, `md-file_word`, `md-file_word_box`, `md-file_word_box_outline`, `md-file_word_outline`

### Other `md-*` glyphs that describe a file, media, document, archive, disk, database, certificate, key, config, model, email, torrent, package or executable concept

| codepoint | glyph |
|---|---|
| U+F003C | `md-archive` |
| U+F0AB6 | `md-file_cabinet` |
| U+F01BC | `md-database` |
| U+F0124 | `md-certificate` |
| U+F0306 | `md-key` |
| U+F0BC4 | `md-shield_key` |
| U+F1184 | `md-file_key` |
| U+F1186 | `md-file_certificate` |
| U+F01EE | `md-email` |
| U+F0EE7 | `md-email_multiple` |
| U+F01EF | `md-email_open` |
| U+F0347 | `md-magnet` |
| U+F03D3 | `md-package` |
| U+F03D6 | `md-package_variant` |
| U+F03D7 | `md-package_variant_closed` |
| U+F05EE | `md-disc` |
| U+F02CA | `md-harddisk` |
| U+F129E | `md-usb_flash_drive` |
| U+F0479 | `md-sd` |
| U+F035B | `md-memory` |
| U+F061A | `md-chip` |
| U+F048B | `md-server` |
| U+F048D | `md-server_network` |
| U+F06F3 | `md-network` |
| U+F075A | `md-music` |
| U+F0025 | `md-album` |
| U+F0387 | `md-music_note` |
| U+F0381 | `md-movie` |
| U+F0567 | `md-video` |
| U+F022F | `md-film` |
| U+F02E9 | `md-image` |
| U+F02F9 | `md-image_multiple` |
| U+F0100 | `md-camera` |
| U+F0693 | `md-camera_burst` |
| U+F02F5 | `md-image_filter_hdr` |
| U+F00BD | `md-book_open` |
| U+F00BA | `md-book` |
| U+F00BF | `md-book_variant` |
| U+F125F | `md-bookshelf` |
| U+F0331 | `md-library` |
| U+F0BC1 | `md-script` |
| U+F0BC2 | `md-script_text` |
| U+F018D | `md-console` |
| U+F08C6 | `md-application` |
| U+F042B | `md-printer_3d` |
| U+F01A6 | `md-cube` |
| U+F0B84 | `md-cube_scan` |
| U+F01A9 | `md-cube_unfolded` |
| U+F0877 | `md-graphql` |
| U+F07EC | `md-sass` |
| U+F0868 | `md-docker` |
| U+F02A2 | `md-git` |
| U+F02A4 | `md-github` |
| U+F0BA0 | `md-gitlab` |
| U+F0399 | `md-nodejs` |
| U+F06F7 | `md-npm` |
| U+F0708 | `md-react` |
| U+F0844 | `md-vuejs` |
| U+F06B2 | `md-angular` |
| U+F03C6 | `md-microsoft_office` |
| U+F1392 | `md-microsoft_word` |
| U+F138F | `md-microsoft_excel` |
| U+F1390 | `md-microsoft_powerpoint` |
| U+F138E | `md-microsoft_access` |
| U+F0D22 | `md-microsoft_outlook` |
| U+F0747 | `md-microsoft_onenote` |
| U+F0035 | `md-apple` |
| U+F0032 | `md-android` |
| U+F033D | `md-linux` |
| U+F08DA | `md-debian` |
| U+F0548 | `md-ubuntu` |
| U+F08DB | `md-fedora` |
| U+F111B | `md-redhat` |
| U+F08C7 | `md-arch` |
| U+F05B3 | `md-microsoft_windows` |

## 3. Summary by group

| group | rows | covered | upgrade | md new | nerd new | missing |
|---|---:|---:|---:|---:|---:|---:|
| documents | 21 | 10 | 11 | 0 | 0 | 0 |
| office | 16 | 0 | 16 | 0 | 0 | 0 |
| pdf-ebook | 17 | 14 | 0 | 3 | 0 | 0 |
| images | 42 | 35 | 7 | 0 | 0 | 0 |
| camera-raw | 16 | 15 | 0 | 1 | 0 | 0 |
| video | 19 | 19 | 0 | 0 | 0 | 0 |
| audio | 23 | 21 | 2 | 0 | 0 | 0 |
| archives | 42 | 29 | 11 | 2 | 0 | 0 |
| fonts | 13 | 13 | 0 | 0 | 0 | 0 |
| executables | 23 | 13 | 4 | 6 | 0 | 0 |
| packages | 13 | 7 | 4 | 2 | 0 | 0 |
| disk-images | 21 | 10 | 6 | 5 | 0 | 0 |
| databases-data | 31 | 9 | 7 | 14 | 1 | 0 |
| certificates-keys | 20 | 5 | 8 | 7 | 0 | 0 |
| config | 20 | 17 | 3 | 0 | 0 | 0 |
| code | 85 | 47 | 13 | 18 | 7 | 0 |
| model-3d | 28 | 22 | 2 | 4 | 0 | 0 |
| email | 5 | 2 | 2 | 1 | 0 | 0 |
| torrent | 1 | 1 | 0 | 0 | 0 | 0 |
| git-vcs | 8 | 1 | 4 | 3 | 0 | 0 |
| shells | 19 | 4 | 4 | 2 | 6 | 3 |
| build | 50 | 35 | 14 | 0 | 0 | 1 |
| misc | 39 | 13 | 11 | 10 | 2 | 3 |
| **total** | **572** | **342** | **129** | **78** | **16** | **7** |

## 4. Candidate rows

### documents

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `txt` | covered | category: `document -> document-file` | - |  |  |
| `text` | covered | category: `document -> document-file` | - |  |  |
| `rst` | covered | category: `document -> document-file` | - |  |  |
| `adoc` | covered | category: `document -> document-file` | - |  |  |
| `asciidoc` | covered | category: `document -> document-file` | - |  |  |
| `org` | covered | category: `document -> document-file` | - |  |  |
| `pod` | covered | category: `document -> document-file` | - |  |  |
| `man` | covered | category: `document -> document-file` | - |  |  |
| `nfo` | covered | category: `document -> document-file` | - |  |  |
| `log` | covered | category: `document -> document-file` | - |  |  |
| `diff` | upgrade | category: `document -> document-file` | `md-file_compare` | U+F08AA | diff and patch are the same concept |
| `patch` | upgrade | category: `document -> document-file` | `md-file_compare` | U+F08AA |  |
| `csv` | upgrade | category: `document -> document-file` | `md-file_delimited` | U+F0218 | the delimited-table file glyph |
| `tsv` | upgrade | category: `document -> document-file` | `md-file_delimited` | U+F0218 |  |
| `ics` | upgrade | category: `document -> document-file` | `md-calendar` | U+F00ED | calendar event |
| `vcf` | upgrade | category: `document -> document-file` | `md-card_account_details` | U+F05D2 | contact card |
| `srt` | upgrade | category: `document -> document-file` | `md-subtitles` | U+F0A16 |  |
| `vtt` | upgrade | category: `document -> document-file` | `md-subtitles` | U+F0A16 |  |
| `ass` | upgrade | category: `document -> document-file` | `md-subtitles` | U+F0A16 |  |
| `ssa` | upgrade | category: `document -> document-file` | `md-subtitles` | U+F0A16 |  |
| `sub` | upgrade | category: `document -> document-file` | `md-subtitles` | U+F0A16 |  |

### office

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `doc` | upgrade | category: `document -> document-file` | `md-file_word` | U+F022C |  |
| `docx` | upgrade | category: `document -> document-file` | `md-file_word` | U+F022C |  |
| `odt` | upgrade | category: `document -> document-file` | `md-file_word` | U+F022C |  |
| `rtf` | upgrade | category: `document -> document-file` | `md-file_word` | U+F022C |  |
| `pages` | upgrade | category: `document -> document-file` | `md-file_word` | U+F022C |  |
| `wpd` | upgrade | category: `document -> document-file` | `md-file_word` | U+F022C |  |
| `abw` | upgrade | category: `document -> document-file` | `md-file_word` | U+F022C |  |
| `odf` | upgrade | category: `document -> document-file` | `md-file_word` | U+F022C |  |
| `ott` | upgrade | category: `document -> document-file` | `md-file_word` | U+F022C |  |
| `xls` | upgrade | category: `document -> document-file` | `md-file_excel` | U+F021B |  |
| `xlsx` | upgrade | category: `document -> document-file` | `md-file_excel` | U+F021B |  |
| `ods` | upgrade | category: `document -> document-file` | `md-file_excel` | U+F021B |  |
| `ppt` | upgrade | category: `document -> document-file` | `md-file_powerpoint` | U+F0227 |  |
| `pptx` | upgrade | category: `document -> document-file` | `md-file_powerpoint` | U+F0227 |  |
| `odp` | upgrade | category: `document -> document-file` | `md-file_powerpoint` | U+F0227 |  |
| `odg` | upgrade | category: `document -> document-file` | `md-file_image` | U+F021F | drawing document |

### pdf-ebook

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `pdf` | covered | category: `pdf -> pdf-file` | - |  | already pdf-file |
| `epub` | covered | category: `ebook -> ebook-file` | - |  |  |
| `mobi` | covered | category: `ebook -> ebook-file` | - |  |  |
| `azw` | covered | category: `ebook -> ebook-file` | - |  |  |
| `azw3` | covered | category: `ebook -> ebook-file` | - |  |  |
| `fb2` | covered | category: `ebook -> ebook-file` | - |  |  |
| `lit` | covered | category: `ebook -> ebook-file` | - |  |  |
| `chm` | covered | category: `ebook -> ebook-file` | - |  |  |
| `djvu` | covered | category: `ebook -> ebook-file` | - |  |  |
| `cbz` | covered | category: `ebook -> ebook-file` | - |  |  |
| `cbr` | covered | category: `ebook -> ebook-file` | - |  |  |
| `cb7` | covered | category: `ebook -> ebook-file` | - |  |  |
| `cbt` | covered | category: `ebook -> ebook-file` | - |  |  |
| `ibooks` | covered | category: `ebook -> ebook-file` | - |  |  |
| `kfx` | md | none | `md-book_open` | U+F00BD | ebook glyph, extend the array |
| `xps` | md | none | `md-file_document` | U+F0219 |  |
| `oxps` | md | none | `md-file_document` | U+F0219 |  |

### images

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `png` | upgrade | category: `image -> image-file` | `md-file_png_box` | U+F0E2D |  |
| `jpg` | upgrade | category: `image -> image-file` | `md-file_jpg_box` | U+F0225 |  |
| `jpeg` | upgrade | category: `image -> image-file` | `md-file_jpg_box` | U+F0225 |  |
| `jpe` | upgrade | category: `image -> image-file` | `md-file_jpg_box` | U+F0225 |  |
| `jfif` | upgrade | category: `image -> image-file` | `md-file_jpg_box` | U+F0225 |  |
| `gif` | upgrade | category: `image -> image-file` | `md-file_gif_box` | U+F0D78 |  |
| `svg` | upgrade | category: `image -> image-file` | `md-svg` | U+F0721 |  |
| `webp` | covered | category: `image -> image-file` | - |  |  |
| `bmp` | covered | category: `image -> image-file` | - |  |  |
| `ico` | covered | category: `image -> image-file` | - |  |  |
| `cur` | covered | category: `image -> image-file` | - |  |  |
| `tif` | covered | category: `image -> image-file` | - |  |  |
| `tiff` | covered | category: `image -> image-file` | - |  |  |
| `avif` | covered | category: `image -> image-file` | - |  |  |
| `heic` | covered | category: `image -> image-file` | - |  |  |
| `heif` | covered | category: `image -> image-file` | - |  |  |
| `jxl` | covered | category: `image -> image-file` | - |  |  |
| `psd` | covered | category: `image -> image-file` | - |  |  |
| `psb` | covered | category: `image -> image-file` | - |  |  |
| `ai` | covered | category: `image -> image-file` | - |  |  |
| `indd` | covered | category: `image -> image-file` | - |  |  |
| `sketch` | covered | category: `image -> image-file` | - |  |  |
| `fig` | covered | category: `image -> image-file` | - |  |  |
| `kra` | covered | category: `image -> image-file` | - |  |  |
| `afdesign` | covered | category: `image -> image-file` | - |  |  |
| `afphoto` | covered | category: `image -> image-file` | - |  |  |
| `cdr` | covered | category: `image -> image-file` | - |  |  |
| `xcf` | covered | category: `image -> image-file` | - |  |  |
| `exr` | covered | category: `image -> image-file` | - |  |  |
| `hdr` | covered | category: `image -> image-file` | - |  |  |
| `dds` | covered | category: `image -> image-file` | - |  |  |
| `tga` | covered | category: `image -> image-file` | - |  |  |
| `pgm` | covered | category: `image -> image-file` | - |  |  |
| `ppm` | covered | category: `image -> image-file` | - |  |  |
| `pbm` | covered | category: `image -> image-file` | - |  |  |
| `xpm` | covered | category: `image -> image-file` | - |  |  |
| `xbm` | covered | category: `image -> image-file` | - |  |  |
| `wmf` | covered | category: `image -> image-file` | - |  |  |
| `emf` | covered | category: `image -> image-file` | - |  |  |
| `apng` | covered | category: `image -> image-file` | - |  |  |
| `jp2` | covered | category: `image -> image-file` | - |  |  |
| `j2k` | covered | category: `image -> image-file` | - |  |  |

### camera-raw

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `dng` | covered | category: `image -> image-file` | - |  |  |
| `cr2` | covered | category: `image -> image-file` | - |  |  |
| `cr3` | md | none | `md-file_image` | U+F021F | add to IMAGE_EXTENSIONS |
| `nef` | covered | category: `image -> image-file` | - |  |  |
| `arw` | covered | category: `image -> image-file` | - |  |  |
| `raf` | covered | category: `image -> image-file` | - |  |  |
| `orf` | covered | category: `image -> image-file` | - |  |  |
| `rw2` | covered | category: `image -> image-file` | - |  |  |
| `srw` | covered | category: `image -> image-file` | - |  |  |
| `pef` | covered | category: `image -> image-file` | - |  |  |
| `srf` | covered | category: `image -> image-file` | - |  |  |
| `mrw` | covered | category: `image -> image-file` | - |  |  |
| `x3f` | covered | category: `image -> image-file` | - |  |  |
| `erf` | covered | category: `image -> image-file` | - |  |  |
| `k25` | covered | category: `image -> image-file` | - |  |  |
| `kdc` | covered | category: `image -> image-file` | - |  |  |

### video

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `mp4` | covered | category: `video -> video-file` | - |  |  |
| `mkv` | covered | category: `video -> video-file` | - |  |  |
| `avi` | covered | category: `video -> video-file` | - |  |  |
| `mov` | covered | category: `video -> video-file` | - |  |  |
| `webm` | covered | category: `video -> video-file` | - |  |  |
| `wmv` | covered | category: `video -> video-file` | - |  |  |
| `flv` | covered | category: `video -> video-file` | - |  |  |
| `m4v` | covered | category: `video -> video-file` | - |  |  |
| `mpeg` | covered | category: `video -> video-file` | - |  |  |
| `mpg` | covered | category: `video -> video-file` | - |  |  |
| `ogv` | covered | category: `video -> video-file` | - |  |  |
| `3gp` | covered | category: `video -> video-file` | - |  |  |
| `mts` | covered | manifest: `language-typescript` | - |  |  |
| `m2ts` | covered | category: `video -> video-file` | - |  |  |
| `vob` | covered | category: `video -> video-file` | - |  |  |
| `rmvb` | covered | category: `video -> video-file` | - |  |  |
| `divx` | covered | category: `video -> video-file` | - |  |  |
| `f4v` | covered | category: `video -> video-file` | - |  |  |
| `asf` | covered | category: `video -> video-file` | - |  |  |

### audio

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `mp3` | covered | category: `audio -> audio-file` | - |  |  |
| `flac` | covered | category: `audio -> audio-file` | - |  |  |
| `wav` | covered | category: `audio -> audio-file` | - |  |  |
| `ogg` | covered | category: `audio -> audio-file` | - |  |  |
| `oga` | covered | category: `audio -> audio-file` | - |  |  |
| `m4a` | covered | category: `audio -> audio-file` | - |  |  |
| `opus` | covered | category: `audio -> audio-file` | - |  |  |
| `aac` | covered | category: `audio -> audio-file` | - |  |  |
| `wma` | covered | category: `audio -> audio-file` | - |  |  |
| `aiff` | covered | category: `audio -> audio-file` | - |  |  |
| `mid` | covered | category: `audio -> audio-file` | - |  |  |
| `aif` | covered | category: `audio -> audio-file` | - |  |  |
| `midi` | covered | category: `audio -> audio-file` | - |  |  |
| `mka` | covered | category: `audio -> audio-file` | - |  |  |
| `amr` | covered | category: `audio -> audio-file` | - |  |  |
| `au` | covered | category: `audio -> audio-file` | - |  |  |
| `spx` | covered | category: `audio -> audio-file` | - |  |  |
| `ape` | covered | category: `audio -> audio-file` | - |  |  |
| `wv` | covered | category: `audio -> audio-file` | - |  |  |
| `alac` | covered | category: `audio -> audio-file` | - |  |  |
| `tta` | covered | category: `audio -> audio-file` | - |  |  |
| `m3u` | upgrade | category: `audio -> audio-file` | `md-playlist_music` | U+F0CB8 | playlist, not a track |
| `m3u8` | upgrade | category: `audio -> audio-file` | `md-playlist_music` | U+F0CB8 |  |

### archives

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `zip` | covered | category: `archive -> archive-file` | - |  |  |
| `tar` | covered | category: `archive -> archive-file` | - |  |  |
| `gz` | covered | category: `archive -> archive-file` | - |  |  |
| `bz2` | covered | category: `archive -> archive-file` | - |  |  |
| `xz` | covered | category: `archive -> archive-file` | - |  |  |
| `zst` | covered | category: `archive -> archive-file` | - |  |  |
| `7z` | covered | category: `archive -> archive-file` | - |  |  |
| `rar` | covered | category: `archive -> archive-file` | - |  |  |
| `cab` | covered | category: `archive -> archive-file` | - |  |  |
| `tgz` | covered | category: `archive -> archive-file` | - |  |  |
| `tbz` | covered | category: `archive -> archive-file` | - |  |  |
| `tbz2` | covered | category: `archive -> archive-file` | - |  |  |
| `txz` | covered | category: `archive -> archive-file` | - |  |  |
| `lz` | covered | category: `archive -> archive-file` | - |  |  |
| `lz4` | covered | category: `archive -> archive-file` | - |  |  |
| `br` | covered | category: `archive -> archive-file` | - |  |  |
| `z` | covered | category: `archive -> archive-file` | - |  |  |
| `lzma` | covered | category: `archive -> archive-file` | - |  |  |
| `lzh` | covered | category: `archive -> archive-file` | - |  |  |
| `lha` | covered | category: `archive -> archive-file` | - |  |  |
| `arj` | covered | category: `archive -> archive-file` | - |  |  |
| `ace` | covered | category: `archive -> archive-file` | - |  |  |
| `zoo` | covered | category: `archive -> archive-file` | - |  |  |
| `cpio` | covered | category: `archive -> archive-file` | - |  |  |
| `ar` | covered | category: `archive -> archive-file` | - |  |  |
| `rz` | covered | category: `archive -> archive-file` | - |  |  |
| `sz` | covered | category: `archive -> archive-file` | - |  |  |
| `squashfs` | covered | category: `archive -> archive-file` | - |  |  |
| `sfs` | covered | category: `archive -> archive-file` | - |  |  |
| `jar` | upgrade | category: `archive -> archive-file` | `md-language_java` | U+F0B37 | Java archive |
| `war` | upgrade | category: `archive -> archive-file` | `md-language_java` | U+F0B37 |  |
| `ear` | upgrade | category: `archive -> archive-file` | `md-language_java` | U+F0B37 |  |
| `whl` | upgrade | category: `archive -> archive-file` | `md-language_python` | U+F0320 | Python wheel |
| `egg` | upgrade | category: `archive -> archive-file` | `md-language_python` | U+F0320 |  |
| `gem` | upgrade | category: `archive -> archive-file` | `md-language_ruby` | U+F0D2D | Ruby gem |
| `crate` | upgrade | category: `archive -> archive-file` | `md-language_rust` | U+F1617 | Rust crate |
| `nupkg` | upgrade | category: `archive -> archive-file` | `md-language_csharp` | U+F031B | NuGet package |
| `vsix` | upgrade | category: `archive -> archive-file` | `md-microsoft_visual_studio_code` | U+F0A1E | VS Code extension |
| `ipa` | upgrade | category: `archive -> archive-file` | `md-apple` | U+F0035 | iOS app archive |
| `xpi` | upgrade | category: `archive -> archive-file` | `md-firefox` | U+F0239 | Firefox extension |
| `zpaq` | md | none | `md-archive` | U+F003C | extend the archive array |
| `zstd` | md | none | `md-archive` | U+F003C |  |

### fonts

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `ttf` | covered | category: `font -> font-file` | - |  |  |
| `otf` | covered | category: `font -> font-file` | - |  |  |
| `woff` | covered | category: `font -> font-file` | - |  |  |
| `woff2` | covered | category: `font -> font-file` | - |  |  |
| `ttc` | covered | category: `font -> font-file` | - |  |  |
| `eot` | covered | category: `font -> font-file` | - |  |  |
| `pfb` | covered | category: `font -> font-file` | - |  |  |
| `pfm` | covered | category: `font -> font-file` | - |  |  |
| `fnt` | covered | category: `font -> font-file` | - |  |  |
| `fon` | covered | category: `font -> font-file` | - |  |  |
| `otc` | covered | category: `font -> font-file` | - |  |  |
| `dfont` | covered | category: `font -> font-file` | - |  |  |
| `sfd` | covered | category: `font -> font-file` | - |  |  |

### executables

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `exe` | upgrade | category: `executable -> executable-file` | `md-microsoft_windows` | U+F05B3 | Windows program |
| `msi` | upgrade | category: `executable -> executable-file` | `md-microsoft_windows` | U+F05B3 | Windows installer |
| `com` | covered | category: `executable -> executable-file` | - |  |  |
| `scr` | md | none | `md-application` | U+F08C6 | add to EXECUTABLE_EXTENSIONS |
| `cpl` | md | none | `md-application` | U+F08C6 | add to EXECUTABLE_EXTENSIONS |
| `ocx` | md | none | `md-application` | U+F08C6 | add to EXECUTABLE_EXTENSIONS |
| `drv` | md | none | `md-application` | U+F08C6 | add to EXECUTABLE_EXTENSIONS |
| `efi` | md | none | `md-application` | U+F08C6 | add to EXECUTABLE_EXTENSIONS |
| `dll` | covered | category: `executable -> executable-file` | - |  |  |
| `sys` | covered | category: `executable -> executable-file` | - |  |  |
| `so` | covered | category: `executable -> executable-file` | - |  |  |
| `o` | covered | category: `executable -> executable-file` | - |  |  |
| `a` | covered | category: `executable -> executable-file` | - |  |  |
| `appimage` | upgrade | category: `executable -> executable-file` | `md-linux` | U+F033D | Linux portable binary |
| `elf` | covered | category: `executable -> executable-file` | - |  |  |
| `out` | covered | category: `executable -> executable-file` | - |  |  |
| `run` | covered | category: `executable -> executable-file` | - |  |  |
| `dylib` | covered | category: `executable -> executable-file` | - |  |  |
| `lib` | covered | category: `executable -> executable-file` | - |  |  |
| `ko` | covered | category: `executable -> executable-file` | - |  |  |
| `mach-o` | covered | category: `executable -> executable-file` | - |  |  |
| `class` | upgrade | category: `executable -> executable-file` | `md-language_java` | U+F0B37 | JVM bytecode |
| `dex` | md | none | `md-android` | U+F0032 | Dalvik bytecode |

### packages

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `deb` | upgrade | category: `package -> package-file` | `md-debian` | U+F08DA |  |
| `rpm` | upgrade | category: `package -> package-file` | `md-redhat` | U+F111B |  |
| `apk` | covered | manifest: `android-package` | - |  | already android-package |
| `aab` | covered | manifest: `android-package` | - |  |  |
| `apks` | covered | manifest: `android-package` | - |  |  |
| `xapk` | covered | manifest: `android-package` | - |  |  |
| `pkg` | covered | category: `package -> package-file` | - |  |  |
| `snap` | covered | category: `package -> package-file` | - |  |  |
| `flatpak` | covered | category: `package -> package-file` | - |  |  |
| `appx` | upgrade | category: `package -> package-file` | `md-microsoft_windows` | U+F05B3 |  |
| `msix` | upgrade | category: `package -> package-file` | `md-microsoft_windows` | U+F05B3 |  |
| `mpkg` | md | none | `md-package` | U+F03D3 | extend the package array |
| `ebuild` | md | none | `md-package` | U+F03D3 |  |

### disk-images

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `iso` | covered | category: `disk -> disk-file` | - |  |  |
| `iso9660` | covered | category: `disk -> disk-file` | - |  |  |
| `img` | covered | category: `disk -> disk-file` | - |  |  |
| `bin` | covered | category: `disk -> disk-file` | - |  |  |
| `cue` | covered | category: `disk -> disk-file` | - |  |  |
| `mdf` | covered | category: `disk -> disk-file` | - |  |  |
| `nrg` | covered | category: `disk -> disk-file` | - |  |  |
| `cso` | covered | category: `disk -> disk-file` | - |  |  |
| `sparseimage` | covered | category: `disk -> disk-file` | - |  |  |
| `toast` | covered | category: `disk -> disk-file` | - |  |  |
| `dmg` | upgrade | category: `disk -> disk-file` | `md-apple` | U+F0035 | macOS disk image |
| `vhd` | upgrade | category: `disk -> disk-file` | `md-harddisk` | U+F02CA | virtual disk |
| `vhdx` | upgrade | category: `disk -> disk-file` | `md-harddisk` | U+F02CA |  |
| `vdi` | upgrade | category: `disk -> disk-file` | `md-harddisk` | U+F02CA |  |
| `qcow2` | upgrade | category: `disk -> disk-file` | `md-harddisk` | U+F02CA |  |
| `vmdk` | upgrade | category: `disk -> disk-file` | `md-harddisk` | U+F02CA |  |
| `wim` | md | none | `md-microsoft_windows` | U+F05B3 | Windows imaging format |
| `esd` | md | none | `md-microsoft_windows` | U+F05B3 |  |
| `e01` | md | none | `md-disc` | U+F05EE | extend the disk array |
| `ewf` | md | none | `md-disc` | U+F05EE |  |
| `vcd` | md | none | `md-disc` | U+F05EE |  |

### databases-data

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `db` | covered | category: `database -> database-file` | - |  |  |
| `db3` | covered | category: `database -> database-file` | - |  |  |
| `sqlite` | covered | manifest: `language-sqlite` | - |  | manifest language-sqlite wins |
| `sqlite3` | covered | manifest: `language-sqlite` | - |  |  |
| `mdb` | upgrade | category: `database -> database-file` | `md-microsoft_access` | U+F138E |  |
| `accdb` | upgrade | category: `database -> database-file` | `md-microsoft_access` | U+F138E |  |
| `duckdb` | covered | category: `database -> database-file` | - |  |  |
| `h5` | covered | category: `database -> database-file` | - |  |  |
| `hdf5` | covered | category: `database -> database-file` | - |  |  |
| `ldb` | covered | category: `database -> database-file` | - |  |  |
| `sst` | covered | category: `database -> database-file` | - |  |  |
| `parquet` | upgrade | category: `database -> database-file` | `md-file_table` | U+F0C7E | columnar table |
| `avro` | upgrade | category: `database -> database-file` | `md-file_table` | U+F0C7E |  |
| `orc` | upgrade | category: `database -> database-file` | `md-file_table` | U+F0C7E |  |
| `feather` | upgrade | category: `database -> database-file` | `md-file_table` | U+F0C7E |  |
| `arrow` | upgrade | category: `database -> database-file` | `md-file_table` | U+F0C7E |  |
| `dbf` | md | none | `md-file_table` | U+F0C7E |  |
| `jsonl` | md | none | `md-code_json` | U+F0626 | JSON lines |
| `ndjson` | md | none | `md-code_json` | U+F0626 |  |
| `pkl` | md | none | `md-language_python` | U+F0320 | Python pickle |
| `npy` | md | none | `md-language_python` | U+F0320 | NumPy array |
| `npz` | md | none | `md-language_python` | U+F0320 |  |
| `mat` | nerd | none | `dev-matlab` | U+E82A | no md MATLAB glyph |
| `sav` | md | none | `md-database` | U+F01BC |  |
| `dta` | md | none | `md-database` | U+F01BC |  |
| `rds` | md | none | `md-language_r` | U+F07D4 |  |
| `rdata` | md | none | `md-language_r` | U+F07D4 |  |
| `sas7bdat` | md | none | `md-database` | U+F01BC |  |
| `xpt` | md | none | `md-database` | U+F01BC |  |
| `dump` | md | none | `md-database` | U+F01BC |  |
| `pgdump` | md | none | `md-database` | U+F01BC |  |

### certificates-keys

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `crt` | covered | category: `certificate -> certificate-file` | - |  |  |
| `cer` | covered | category: `certificate -> certificate-file` | - |  |  |
| `der` | covered | category: `certificate -> certificate-file` | - |  |  |
| `pem` | covered | category: `certificate -> certificate-file` | - |  |  |
| `csr` | covered | category: `certificate -> certificate-file` | - |  |  |
| `pub` | upgrade | category: `certificate -> certificate-file` | `md-key` | U+F0306 |  |
| `kdbx` | upgrade | category: `certificate -> certificate-file` | `md-key` | U+F0306 | a password database |
| `key` | upgrade | category: `certificate -> certificate-file` | `md-key` | U+F0306 | a key, not a certificate |
| `p12` | upgrade | category: `certificate -> certificate-file` | `md-key` | U+F0306 |  |
| `pfx` | upgrade | category: `certificate -> certificate-file` | `md-key` | U+F0306 |  |
| `jks` | md | none | `md-key` | U+F0306 | extend the certificate array |
| `keystore` | md | none | `md-key` | U+F0306 |  |
| `gpg` | upgrade | category: `certificate -> certificate-file` | `md-shield_key` | U+F0BC4 | signed/encrypted payload |
| `asc` | upgrade | category: `certificate -> certificate-file` | `md-shield_key` | U+F0BC4 |  |
| `sig` | upgrade | category: `certificate -> certificate-file` | `md-file_sign` | U+F19C3 | a signed file |
| `pgp` | md | none | `md-shield_key` | U+F0BC4 |  |
| `crl` | md | none | `md-certificate` | U+F0124 | extend the certificate array |
| `p7b` | md | none | `md-certificate` | U+F0124 |  |
| `p7c` | md | none | `md-certificate` | U+F0124 |  |
| `p10` | md | none | `md-certificate` | U+F0124 |  |

### config

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `ini` | covered | category: `config -> config-file` | - |  |  |
| `cfg` | covered | category: `config -> config-file` | - |  |  |
| `conf` | covered | category: `config -> config-file` | - |  |  |
| `properties` | covered | category: `config -> config-file` | - |  |  |
| `env` | covered | category: `config -> config-file` | - |  |  |
| `editorconfig` | covered | category: `config -> config-file` | - |  |  |
| `service` | covered | category: `config -> config-file` | - |  |  |
| `socket` | covered | category: `config -> config-file` | - |  |  |
| `timer` | covered | category: `config -> config-file` | - |  |  |
| `rules` | covered | category: `config -> config-file` | - |  |  |
| `plist` | covered | category: `config -> config-file` | - |  |  |
| `json5` | covered | category: `config -> config-file` | - |  |  |
| `jsonnet` | covered | category: `config -> config-file` | - |  |  |
| `ron` | covered | category: `config -> config-file` | - |  |  |
| `kdl` | covered | category: `config -> config-file` | - |  |  |
| `rc` | covered | category: `config -> config-file` | - |  |  |
| `lock` | covered | category: `config -> config-file` | - |  |  |
| `desktop` | upgrade | category: `config -> config-file` | `md-application` | U+F08C6 | desktop launcher |
| `reg` | upgrade | category: `config -> config-file` | `md-microsoft_windows` | U+F05B3 | Windows registry |
| `inf` | upgrade | category: `config -> config-file` | `md-microsoft_windows` | U+F05B3 | driver info |

### code

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `xaml` | md | none | `md-language_xaml` | U+F0673 |  |
| `graphql` | upgrade | category: `code -> code-file` | `md-graphql` | U+F0877 |  |
| `gql` | upgrade | category: `code -> code-file` | `md-graphql` | U+F0877 |  |
| `proto` | covered | category: `code -> code-file` | - |  |  |
| `asm` | covered | category: `code -> code-file` | - |  |  |
| `s` | covered | category: `code -> code-file` | - |  |  |
| `ino` | upgrade | category: `code -> code-file` | `linux-arduino` | U+F34B | no md Arduino glyph |
| `purs` | upgrade | category: `code -> code-file` | `dev-purescript` | U+E875 | no md Purescript glyph |
| `elm` | covered | category: `code -> code-file` | - |  |  |
| `re` | covered | category: `code -> code-file` | - |  |  |
| `res` | covered | category: `code -> code-file` | - |  |  |
| `gleam` | covered | category: `code -> code-file` | - |  |  |
| `move` | covered | category: `code -> code-file` | - |  |  |
| `cairo` | covered | category: `code -> code-file` | - |  |  |
| `vy` | covered | category: `code -> code-file` | - |  |  |
| `odin` | covered | category: `code -> code-file` | - |  |  |
| `roc` | covered | category: `code -> code-file` | - |  |  |
| `vale` | covered | category: `code -> code-file` | - |  |  |
| `pony` | covered | category: `code -> code-file` | - |  |  |
| `factor` | covered | category: `code -> code-file` | - |  |  |
| `forth` | covered | category: `code -> code-file` | - |  |  |
| `v` | covered | category: `code -> code-file` | - |  |  |
| `sv` | covered | category: `code -> code-file` | - |  |  |
| `svh` | covered | category: `code -> code-file` | - |  |  |
| `tcl` | covered | category: `code -> code-file` | - |  |  |
| `awk` | upgrade | category: `code -> code-file` | `md-script` | U+F0BC1 | script file |
| `sed` | upgrade | category: `code -> code-file` | `md-script` | U+F0BC1 |  |
| `mk` | upgrade | category: `code -> code-file` | `seti-makefile` | U+E673 | the shell/build language already in the manifest |
| `meson` | covered | category: `code -> code-file` | - |  |  |
| `ninja` | upgrade | category: `code -> code-file` | `md-ninja` | U+F0774 |  |
| `bazel` | upgrade | category: `code -> code-file` | `dev-bazel` | U+E8F9 |  |
| `star` | upgrade | category: `code -> code-file` | `dev-bazel` | U+E8F9 |  |
| `coffee` | upgrade | category: `code -> code-file` | `dev-coffeescript` | U+E751 | no md CoffeeScript glyph |
| `d` | covered | category: `code -> code-file` | - |  |  |
| `di` | covered | category: `code -> code-file` | - |  |  |
| `pas` | covered | category: `code -> code-file` | - |  |  |
| `pp` | covered | category: `code -> code-file` | - |  |  |
| `dpr` | covered | category: `code -> code-file` | - |  |  |
| `lpr` | covered | category: `code -> code-file` | - |  |  |
| `fs` | covered | category: `code -> code-file` | - |  |  |
| `fsi` | covered | category: `code -> code-file` | - |  |  |
| `fsx` | covered | category: `code -> code-file` | - |  |  |
| `vb` | covered | category: `code -> code-file` | - |  |  |
| `vbs` | covered | category: `code -> code-file` | - |  |  |
| `bas` | covered | category: `code -> code-file` | - |  |  |
| `pro` | covered | category: `code -> code-file` | - |  |  |
| `qml` | upgrade | category: `code -> code-file` | `linux-qt` | U+F375 | no md Qt glyph |
| `ui` | upgrade | category: `code -> code-file` | `linux-qt` | U+F375 |  |
| `glsl` | covered | category: `code -> code-file` | - |  |  |
| `vert` | covered | category: `code -> code-file` | - |  |  |
| `frag` | covered | category: `code -> code-file` | - |  |  |
| `geom` | covered | category: `code -> code-file` | - |  |  |
| `comp` | covered | category: `code -> code-file` | - |  |  |
| `hlsl` | covered | category: `code -> code-file` | - |  |  |
| `wgsl` | covered | category: `code -> code-file` | - |  |  |
| `metal` | covered | category: `code -> code-file` | - |  |  |
| `cu` | covered | category: `code -> code-file` | - |  |  |
| `cuh` | covered | category: `code -> code-file` | - |  |  |
| `cl` | covered | category: `code -> code-file` | - |  |  |
| `hip` | covered | category: `code -> code-file` | - |  |  |
| `spv` | covered | category: `code -> code-file` | - |  |  |
| `mustache` | md | none | `md-mustache` | U+F15DE |  |
| `hbs` | md | none | `md-mustache` | U+F15DE |  |
| `ejs` | nerd | none | `seti-ejs` | U+E618 | no md EJS glyph |
| `pm` | nerd | none | `dev-perl` | U+E769 | the Perl glyph already in the manifest |
| `el` | nerd | none | `custom-common_lisp` | U+E6B0 | Emacs Lisp, Lisp family |
| `scm` | nerd | none | `custom-scheme` | U+E6B1 |  |
| `ss` | nerd | none | `custom-scheme` | U+E6B1 |  |
| `rkt` | nerd | none | `custom-scheme` | U+E6B1 |  |
| `xsd` | md | none | `md-xml` | U+F05C0 |  |
| `xsl` | md | none | `md-xml` | U+F05C0 |  |
| `xslt` | md | none | `md-xml` | U+F05C0 |  |
| `dtd` | md | none | `md-xml` | U+F05C0 |  |
| `hjson` | md | none | `md-code_json` | U+F0626 |  |
| `edn` | nerd | none | `dev-clojure` | U+E768 | EDN is Clojure data |
| `rmd` | md | none | `md-language_r` | U+F07D4 | R Markdown |
| `qmd` | md | none | `md-language_markdown` | U+F0354 | Quarto |
| `cshtml` | md | none | `md-language_csharp` | U+F031B |  |
| `razor` | md | none | `md-language_csharp` | U+F031B |  |
| `jsp` | md | none | `md-language_java` | U+F0B37 |  |
| `asp` | md | none | `md-script` | U+F0BC1 | classic ASP is VBScript/JScript |
| `aspx` | md | none | `md-language_csharp` | U+F031B |  |
| `cgi` | md | none | `md-script` | U+F0BC1 |  |
| `http` | md | none | `md-api` | U+F109B | HTTP request file |
| `rest` | md | none | `md-api` | U+F109B |  |

### model-3d

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `blend` | upgrade | category: `model -> model-file` | `md-blender_software` | U+F00AB |  |
| `dwg` | upgrade | category: `model -> model-file` | `md-file_cad` | U+F0EEB |  |
| `dxf` | md | none | `md-file_cad` | U+F0EEB |  |
| `gcode` | md | none | `md-printer_3d` | U+F042B |  |
| `scad` | md | none | `md-cube` | U+F01A6 |  |
| `f3d` | md | none | `md-cube` | U+F01A6 |  |
| `obj` | covered | category: `model -> model-file` | - |  |  |
| `stl` | covered | category: `model -> model-file` | - |  |  |
| `fbx` | covered | category: `model -> model-file` | - |  |  |
| `glb` | covered | category: `model -> model-file` | - |  |  |
| `gltf` | covered | category: `model -> model-file` | - |  |  |
| `3ds` | covered | category: `model -> model-file` | - |  |  |
| `dae` | covered | category: `model -> model-file` | - |  |  |
| `3mf` | covered | category: `model -> model-file` | - |  |  |
| `step` | covered | category: `model -> model-file` | - |  |  |
| `stp` | covered | category: `model -> model-file` | - |  |  |
| `iges` | covered | category: `model -> model-file` | - |  |  |
| `igs` | covered | category: `model -> model-file` | - |  |  |
| `ply` | covered | category: `model -> model-file` | - |  |  |
| `off` | covered | category: `model -> model-file` | - |  |  |
| `usd` | covered | category: `model -> model-file` | - |  |  |
| `usda` | covered | category: `model -> model-file` | - |  |  |
| `usdc` | covered | category: `model -> model-file` | - |  |  |
| `usdz` | covered | category: `model -> model-file` | - |  |  |
| `max` | covered | category: `model -> model-file` | - |  |  |
| `ma` | covered | category: `model -> model-file` | - |  |  |
| `mb` | covered | category: `model -> model-file` | - |  |  |
| `skp` | covered | category: `model -> model-file` | - |  |  |

### email

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `eml` | covered | category: `email -> email-file` | - |  |  |
| `emlx` | covered | category: `email -> email-file` | - |  |  |
| `msg` | upgrade | category: `email -> email-file` | `md-microsoft_outlook` | U+F0D22 | Outlook message |
| `mbox` | upgrade | category: `email -> email-file` | `md-email_multiple` | U+F0EE7 | mailbox of messages |
| `oft` | md | none | `md-microsoft_outlook` | U+F0D22 |  |

### torrent

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `torrent` | covered | category: `torrent -> torrent-file` | - |  | already magnet |

### git-vcs

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `.gitignore` | upgrade | manifest: `config-file` | `md-git` | U+F02A2 | git metadata, not generic config |
| `.gitattributes` | upgrade | manifest: `config-file` | `md-git` | U+F02A2 |  |
| `.gitmodules` | upgrade | manifest: `config-file` | `md-git` | U+F02A2 |  |
| `.gitconfig` | upgrade | manifest: `config-file` | `md-git` | U+F02A2 |  |
| `.gitignore_global` | md | none | `md-git` | U+F02A2 |  |
| `.gitkeep` | covered | manifest: `config-file` | - |  |  |
| `.hgignore` | md | none | `md-file_settings` | U+F1079 | add to the config dotfile list |
| `.bzrignore` | md | none | `md-file_settings` | U+F1079 |  |

### shells

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `sh` | covered | manifest: `language-shell` | - |  |  |
| `bash` | covered | manifest: `language-shell` | - |  |  |
| `zsh` | covered | manifest: `language-shell` | - |  |  |
| `fish` | covered | manifest: `language-shell` | - |  |  |
| `ksh` | nerd | none | `seti-shell` | U+E691 | the shell glyph already in the manifest |
| `csh` | nerd | none | `seti-shell` | U+E691 |  |
| `tcsh` | nerd | none | `seti-shell` | U+E691 |  |
| `dash` | nerd | none | `seti-shell` | U+E691 |  |
| `ash` | nerd | none | `seti-shell` | U+E691 |  |
| `pwsh` | md | none | `md-powershell` | U+F0A0A |  |
| `nu` | missing | none | - |  |  |
| `xonsh` | missing | none | - |  |  |
| `elvish` | missing | none | - |  |  |
| `command` | md | none | `md-console` | U+F018D | macOS shell script |
| `.vimrc` | upgrade | manifest: `config-file` | `dev-vim` | U+E7C5 | no md Vim glyph |
| `.gvimrc` | upgrade | manifest: `config-file` | `dev-vim` | U+E7C5 |  |
| `.viminfo` | upgrade | manifest: `config-file` | `dev-vim` | U+E7C5 |  |
| `.init.vim` | upgrade | manifest: `language-vim` | `dev-neovim` | U+E83A |  |
| `.nvimrc` | nerd | none | `dev-neovim` | U+E83A |  |

### build

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `Makefile` | covered | manifest: `language-makefile` | - |  |  |
| `makefile` | covered | manifest: `language-makefile` | - |  |  |
| `GNUmakefile` | covered | manifest: `language-makefile` | - |  |  |
| `CMakeLists.txt` | upgrade | manifest: `code-file` | `dev-cmake` | U+E794 | currently code-file |
| `build.gradle` | covered | manifest: `language-gradle` | - |  |  |
| `pom.xml` | upgrade | manifest: `language-xml` | `dev-maven` | U+E82C | currently XML |
| `BUILD` | covered | manifest: `language-bazel` | - |  |  |
| `WORKSPACE` | covered | manifest: `language-bazel` | - |  |  |
| `package.json` | covered | manifest: `language-json` | - |  |  |
| `Cargo.toml` | covered | manifest: `language-toml` | - |  |  |
| `Cargo.lock` | upgrade | category: `config -> config-file` | `md-language_rust` | U+F1617 | currently config via .lock |
| `flake.nix` | covered | manifest: `language-nix` | - |  | extension nix wins |
| `Justfile` | covered | manifest: `code-file` | - |  |  |
| `justfile` | covered | manifest: `code-file` | - |  |  |
| `Rakefile` | covered | manifest: `language-ruby` | - |  |  |
| `Gemfile` | covered | manifest: `language-ruby` | - |  |  |
| `Podfile` | covered | manifest: `language-ruby` | - |  |  |
| `Pipfile` | covered | manifest: `language-python` | - |  |  |
| `requirements.txt` | upgrade | manifest: `document-file` | `md-language_python` | U+F0320 | currently document-file |
| `pyproject.toml` | covered | manifest: `language-toml` | - |  |  |
| `setup.py` | covered | manifest: `language-python` | - |  |  |
| `setup.cfg` | covered | category: `config -> config-file` | - |  |  |
| `go.mod` | covered | manifest: `language-go` | - |  |  |
| `go.sum` | covered | manifest: `language-go` | - |  |  |
| `yarn.lock` | covered | manifest: `language-npm` | - |  |  |
| `bun.lockb` | covered | manifest: `language-bun` | - |  |  |
| `pnpm-lock.yaml` | covered | manifest: `language-yaml` | - |  | extension yaml wins |
| `package-lock.json` | covered | manifest: `language-json` | - |  | extension json wins |
| `flake.lock` | covered | manifest: `code-file` | - |  |  |
| `CMakeCache.txt` | covered | category: `document -> document-file` | - |  |  |
| `meson.build` | missing | none | - |  |  |
| `docker-compose.yml` | covered | manifest: `language-yaml` | - |  | extension yml wins |
| `compose.yaml` | covered | manifest: `language-yaml` | - |  |  |
| `.gitlab-ci.yml` | covered | manifest: `language-yaml` | - |  |  |
| `Jenkinsfile` | covered | manifest: `code-file` | - |  |  |
| `Vagrantfile` | covered | manifest: `code-file` | - |  |  |
| `Earthfile` | covered | manifest: `code-file` | - |  |  |
| `Tiltfile` | covered | manifest: `code-file` | - |  |  |
| `Procfile` | covered | manifest: `code-file` | - |  |  |
| `Brewfile` | covered | manifest: `code-file` | - |  |  |
| `Caddyfile` | upgrade | manifest: `code-file` | `md-web` | U+F059F | web server config |
| `Snakefile` | upgrade | manifest: `code-file` | `md-language_python` | U+F0320 | Python-based workflow |
| `SConstruct` | upgrade | manifest: `code-file` | `md-language_python` | U+F0320 |  |
| `SConscript` | upgrade | manifest: `code-file` | `md-language_python` | U+F0320 |  |
| `configure` | upgrade | manifest: `code-file` | `md-script` | U+F0BC1 | shell script |
| `poetry.lock` | upgrade | category: `config -> config-file` | `md-language_python` | U+F0320 |  |
| `uv.lock` | upgrade | category: `config -> config-file` | `md-language_python` | U+F0320 |  |
| `Pipfile.lock` | upgrade | category: `config -> config-file` | `md-language_python` | U+F0320 |  |
| `composer.lock` | upgrade | category: `config -> config-file` | `md-language_php` | U+F031F |  |
| `Gemfile.lock` | upgrade | category: `config -> config-file` | `md-language_ruby` | U+F0D2D |  |

### misc

| name | status | current | candidate | codepoint | note |
|---|---|---|---|---|---|
| `url` | md | none | `md-link` | U+F0337 | internet shortcut |
| `webloc` | md | none | `md-link` | U+F0337 |  |
| `lnk` | md | none | `md-link` | U+F0337 |  |
| `part` | md | none | `md-download` | U+F01DA | partial download |
| `crdownload` | md | none | `md-download` | U+F01DA |  |
| `download` | md | none | `md-download` | U+F01DA |  |
| `aria2` | md | none | `md-download` | U+F01DA |  |
| `bak` | md | none | `md-file_restore` | U+F0670 | backup copy |
| `old` | md | none | `md-file_restore` | U+F0670 |  |
| `orig` | md | none | `md-file_undo` | U+F08DC |  |
| `swp` | nerd | none | `dev-vim` | U+E7C5 | Vim swap file |
| `swo` | nerd | none | `dev-vim` | U+E7C5 |  |
| `tmp` | missing | none | - |  |  |
| `pid` | missing | none | - |  |  |
| `seed` | missing | none | - |  |  |
| `README` | covered | manifest: `document-file` | - |  |  |
| `LICENSE` | covered | manifest: `document-file` | - |  |  |
| `COPYING` | covered | manifest: `document-file` | - |  |  |
| `NOTICE` | covered | manifest: `document-file` | - |  |  |
| `AUTHORS` | covered | manifest: `document-file` | - |  |  |
| `CONTRIBUTORS` | covered | manifest: `document-file` | - |  |  |
| `CHANGELOG` | covered | manifest: `document-file` | - |  |  |
| `HISTORY` | covered | manifest: `document-file` | - |  |  |
| `NEWS` | covered | manifest: `document-file` | - |  |  |
| `TODO` | covered | manifest: `document-file` | - |  |  |
| `VERSION` | covered | manifest: `document-file` | - |  |  |
| `INSTALL` | covered | manifest: `document-file` | - |  |  |
| `MANIFEST` | covered | manifest: `document-file` | - |  |  |
| `id_rsa` | upgrade | manifest: `certificate-file` | `md-key` | U+F0306 | an SSH key, not a certificate |
| `id_ed25519` | upgrade | manifest: `certificate-file` | `md-key` | U+F0306 |  |
| `known_hosts` | upgrade | manifest: `config-file` | `md-key` | U+F0306 |  |
| `authorized_keys` | upgrade | manifest: `config-file` | `md-key` | U+F0306 |  |
| `hosts` | upgrade | manifest: `config-file` | `md-server_network` | U+F048D |  |
| `fstab` | upgrade | manifest: `config-file` | `md-harddisk` | U+F02CA |  |
| `crontab` | upgrade | manifest: `config-file` | `md-clock` | U+F0954 |  |
| `passwd` | upgrade | manifest: `config-file` | `md-account` | U+F0004 |  |
| `group` | upgrade | manifest: `config-file` | `md-account` | U+F0004 |  |
| `shadow` | upgrade | manifest: `config-file` | `md-lock` | U+F033E |  |
| `sudoers` | upgrade | manifest: `config-file` | `md-shield_key` | U+F0BC4 |  |

## 5. Material Design candidates: already in the manifest or new

| name | glyph | codepoint | in manifest | existing roles on that codepoint |
|---|---|---|---|---|
| `diff` | `md-file_compare` | U+F08AA | **new** | - |
| `patch` | `md-file_compare` | U+F08AA | **new** | - |
| `csv` | `md-file_delimited` | U+F0218 | **new** | - |
| `tsv` | `md-file_delimited` | U+F0218 | **new** | - |
| `ics` | `md-calendar` | U+F00ED | **new** | - |
| `vcf` | `md-card_account_details` | U+F05D2 | yes | about |
| `srt` | `md-subtitles` | U+F0A16 | **new** | - |
| `vtt` | `md-subtitles` | U+F0A16 | **new** | - |
| `ass` | `md-subtitles` | U+F0A16 | **new** | - |
| `ssa` | `md-subtitles` | U+F0A16 | **new** | - |
| `sub` | `md-subtitles` | U+F0A16 | **new** | - |
| `doc` | `md-file_word` | U+F022C | **new** | - |
| `docx` | `md-file_word` | U+F022C | **new** | - |
| `odt` | `md-file_word` | U+F022C | **new** | - |
| `rtf` | `md-file_word` | U+F022C | **new** | - |
| `pages` | `md-file_word` | U+F022C | **new** | - |
| `wpd` | `md-file_word` | U+F022C | **new** | - |
| `abw` | `md-file_word` | U+F022C | **new** | - |
| `odf` | `md-file_word` | U+F022C | **new** | - |
| `ott` | `md-file_word` | U+F022C | **new** | - |
| `xls` | `md-file_excel` | U+F021B | **new** | - |
| `xlsx` | `md-file_excel` | U+F021B | **new** | - |
| `ods` | `md-file_excel` | U+F021B | **new** | - |
| `ppt` | `md-file_powerpoint` | U+F0227 | **new** | - |
| `pptx` | `md-file_powerpoint` | U+F0227 | **new** | - |
| `odp` | `md-file_powerpoint` | U+F0227 | **new** | - |
| `odg` | `md-file_image` | U+F021F | yes | image-file |
| `kfx` | `md-book_open` | U+F00BD | yes | ebook-file |
| `xps` | `md-file_document` | U+F0219 | yes | place-documents, document-file |
| `oxps` | `md-file_document` | U+F0219 | yes | place-documents, document-file |
| `png` | `md-file_png_box` | U+F0E2D | **new** | - |
| `jpg` | `md-file_jpg_box` | U+F0225 | **new** | - |
| `jpeg` | `md-file_jpg_box` | U+F0225 | **new** | - |
| `jpe` | `md-file_jpg_box` | U+F0225 | **new** | - |
| `jfif` | `md-file_jpg_box` | U+F0225 | **new** | - |
| `gif` | `md-file_gif_box` | U+F0D78 | **new** | - |
| `svg` | `md-svg` | U+F0721 | **new** | - |
| `cr3` | `md-file_image` | U+F021F | yes | image-file |
| `m3u` | `md-playlist_music` | U+F0CB8 | **new** | - |
| `m3u8` | `md-playlist_music` | U+F0CB8 | **new** | - |
| `jar` | `md-language_java` | U+F0B37 | yes | language-java |
| `war` | `md-language_java` | U+F0B37 | yes | language-java |
| `ear` | `md-language_java` | U+F0B37 | yes | language-java |
| `whl` | `md-language_python` | U+F0320 | yes | language-python |
| `egg` | `md-language_python` | U+F0320 | yes | language-python |
| `gem` | `md-language_ruby` | U+F0D2D | yes | language-ruby |
| `crate` | `md-language_rust` | U+F1617 | yes | language-rust |
| `nupkg` | `md-language_csharp` | U+F031B | yes | language-csharp |
| `vsix` | `md-microsoft_visual_studio_code` | U+F0A1E | **new** | - |
| `ipa` | `md-apple` | U+F0035 | **new** | - |
| `xpi` | `md-firefox` | U+F0239 | **new** | - |
| `zpaq` | `md-archive` | U+F003C | **new** | - |
| `zstd` | `md-archive` | U+F003C | **new** | - |
| `exe` | `md-microsoft_windows` | U+F05B3 | **new** | - |
| `msi` | `md-microsoft_windows` | U+F05B3 | **new** | - |
| `scr` | `md-application` | U+F08C6 | yes | executable-file |
| `cpl` | `md-application` | U+F08C6 | yes | executable-file |
| `ocx` | `md-application` | U+F08C6 | yes | executable-file |
| `drv` | `md-application` | U+F08C6 | yes | executable-file |
| `efi` | `md-application` | U+F08C6 | yes | executable-file |
| `appimage` | `md-linux` | U+F033D | **new** | - |
| `class` | `md-language_java` | U+F0B37 | yes | language-java |
| `dex` | `md-android` | U+F0032 | yes | android-package |
| `deb` | `md-debian` | U+F08DA | **new** | - |
| `rpm` | `md-redhat` | U+F111B | **new** | - |
| `appx` | `md-microsoft_windows` | U+F05B3 | **new** | - |
| `msix` | `md-microsoft_windows` | U+F05B3 | **new** | - |
| `mpkg` | `md-package` | U+F03D3 | yes | package-file |
| `ebuild` | `md-package` | U+F03D3 | yes | package-file |
| `dmg` | `md-apple` | U+F0035 | **new** | - |
| `vhd` | `md-harddisk` | U+F02CA | yes | harddisk |
| `vhdx` | `md-harddisk` | U+F02CA | yes | harddisk |
| `vdi` | `md-harddisk` | U+F02CA | yes | harddisk |
| `qcow2` | `md-harddisk` | U+F02CA | yes | harddisk |
| `vmdk` | `md-harddisk` | U+F02CA | yes | harddisk |
| `wim` | `md-microsoft_windows` | U+F05B3 | **new** | - |
| `esd` | `md-microsoft_windows` | U+F05B3 | **new** | - |
| `e01` | `md-disc` | U+F05EE | yes | disk-file |
| `ewf` | `md-disc` | U+F05EE | yes | disk-file |
| `vcd` | `md-disc` | U+F05EE | yes | disk-file |
| `mdb` | `md-microsoft_access` | U+F138E | **new** | - |
| `accdb` | `md-microsoft_access` | U+F138E | **new** | - |
| `parquet` | `md-file_table` | U+F0C7E | **new** | - |
| `avro` | `md-file_table` | U+F0C7E | **new** | - |
| `orc` | `md-file_table` | U+F0C7E | **new** | - |
| `feather` | `md-file_table` | U+F0C7E | **new** | - |
| `arrow` | `md-file_table` | U+F0C7E | **new** | - |
| `dbf` | `md-file_table` | U+F0C7E | **new** | - |
| `jsonl` | `md-code_json` | U+F0626 | yes | language-json |
| `ndjson` | `md-code_json` | U+F0626 | yes | language-json |
| `pkl` | `md-language_python` | U+F0320 | yes | language-python |
| `npy` | `md-language_python` | U+F0320 | yes | language-python |
| `npz` | `md-language_python` | U+F0320 | yes | language-python |
| `sav` | `md-database` | U+F01BC | yes | database-file |
| `dta` | `md-database` | U+F01BC | yes | database-file |
| `rds` | `md-language_r` | U+F07D4 | yes | language-r |
| `rdata` | `md-language_r` | U+F07D4 | yes | language-r |
| `sas7bdat` | `md-database` | U+F01BC | yes | database-file |
| `xpt` | `md-database` | U+F01BC | yes | database-file |
| `dump` | `md-database` | U+F01BC | yes | database-file |
| `pgdump` | `md-database` | U+F01BC | yes | database-file |
| `pub` | `md-key` | U+F0306 | **new** | - |
| `kdbx` | `md-key` | U+F0306 | **new** | - |
| `key` | `md-key` | U+F0306 | **new** | - |
| `p12` | `md-key` | U+F0306 | **new** | - |
| `pfx` | `md-key` | U+F0306 | **new** | - |
| `jks` | `md-key` | U+F0306 | **new** | - |
| `keystore` | `md-key` | U+F0306 | **new** | - |
| `gpg` | `md-shield_key` | U+F0BC4 | **new** | - |
| `asc` | `md-shield_key` | U+F0BC4 | **new** | - |
| `sig` | `md-file_sign` | U+F19C3 | **new** | - |
| `pgp` | `md-shield_key` | U+F0BC4 | **new** | - |
| `crl` | `md-certificate` | U+F0124 | yes | certificate-file |
| `p7b` | `md-certificate` | U+F0124 | yes | certificate-file |
| `p7c` | `md-certificate` | U+F0124 | yes | certificate-file |
| `p10` | `md-certificate` | U+F0124 | yes | certificate-file |
| `desktop` | `md-application` | U+F08C6 | yes | executable-file |
| `reg` | `md-microsoft_windows` | U+F05B3 | **new** | - |
| `inf` | `md-microsoft_windows` | U+F05B3 | **new** | - |
| `xaml` | `md-language_xaml` | U+F0673 | **new** | - |
| `graphql` | `md-graphql` | U+F0877 | **new** | - |
| `gql` | `md-graphql` | U+F0877 | **new** | - |
| `awk` | `md-script` | U+F0BC1 | **new** | - |
| `sed` | `md-script` | U+F0BC1 | **new** | - |
| `ninja` | `md-ninja` | U+F0774 | **new** | - |
| `mustache` | `md-mustache` | U+F15DE | **new** | - |
| `hbs` | `md-mustache` | U+F15DE | **new** | - |
| `xsd` | `md-xml` | U+F05C0 | yes | language-xml |
| `xsl` | `md-xml` | U+F05C0 | yes | language-xml |
| `xslt` | `md-xml` | U+F05C0 | yes | language-xml |
| `dtd` | `md-xml` | U+F05C0 | yes | language-xml |
| `hjson` | `md-code_json` | U+F0626 | yes | language-json |
| `rmd` | `md-language_r` | U+F07D4 | yes | language-r |
| `qmd` | `md-language_markdown` | U+F0354 | yes | language-markdown |
| `cshtml` | `md-language_csharp` | U+F031B | yes | language-csharp |
| `razor` | `md-language_csharp` | U+F031B | yes | language-csharp |
| `jsp` | `md-language_java` | U+F0B37 | yes | language-java |
| `asp` | `md-script` | U+F0BC1 | **new** | - |
| `aspx` | `md-language_csharp` | U+F031B | yes | language-csharp |
| `cgi` | `md-script` | U+F0BC1 | **new** | - |
| `http` | `md-api` | U+F109B | **new** | - |
| `rest` | `md-api` | U+F109B | **new** | - |
| `blend` | `md-blender_software` | U+F00AB | **new** | - |
| `dwg` | `md-file_cad` | U+F0EEB | **new** | - |
| `dxf` | `md-file_cad` | U+F0EEB | **new** | - |
| `gcode` | `md-printer_3d` | U+F042B | **new** | - |
| `scad` | `md-cube` | U+F01A6 | yes | model-file |
| `f3d` | `md-cube` | U+F01A6 | yes | model-file |
| `msg` | `md-microsoft_outlook` | U+F0D22 | **new** | - |
| `mbox` | `md-email_multiple` | U+F0EE7 | **new** | - |
| `oft` | `md-microsoft_outlook` | U+F0D22 | **new** | - |
| `.gitignore` | `md-git` | U+F02A2 | **new** | - |
| `.gitattributes` | `md-git` | U+F02A2 | **new** | - |
| `.gitmodules` | `md-git` | U+F02A2 | **new** | - |
| `.gitconfig` | `md-git` | U+F02A2 | **new** | - |
| `.gitignore_global` | `md-git` | U+F02A2 | **new** | - |
| `.hgignore` | `md-file_settings` | U+F1079 | yes | config-file |
| `.bzrignore` | `md-file_settings` | U+F1079 | yes | config-file |
| `pwsh` | `md-powershell` | U+F0A0A | **new** | - |
| `command` | `md-console` | U+F018D | yes | terminal |
| `Cargo.lock` | `md-language_rust` | U+F1617 | yes | language-rust |
| `requirements.txt` | `md-language_python` | U+F0320 | yes | language-python |
| `Caddyfile` | `md-web` | U+F059F | **new** | - |
| `Snakefile` | `md-language_python` | U+F0320 | yes | language-python |
| `SConstruct` | `md-language_python` | U+F0320 | yes | language-python |
| `SConscript` | `md-language_python` | U+F0320 | yes | language-python |
| `configure` | `md-script` | U+F0BC1 | **new** | - |
| `poetry.lock` | `md-language_python` | U+F0320 | yes | language-python |
| `uv.lock` | `md-language_python` | U+F0320 | yes | language-python |
| `Pipfile.lock` | `md-language_python` | U+F0320 | yes | language-python |
| `composer.lock` | `md-language_php` | U+F031F | yes | language-php |
| `Gemfile.lock` | `md-language_ruby` | U+F0D2D | yes | language-ruby |
| `url` | `md-link` | U+F0337 | **new** | - |
| `webloc` | `md-link` | U+F0337 | **new** | - |
| `lnk` | `md-link` | U+F0337 | **new** | - |
| `part` | `md-download` | U+F01DA | yes | place-downloads |
| `crdownload` | `md-download` | U+F01DA | yes | place-downloads |
| `download` | `md-download` | U+F01DA | yes | place-downloads |
| `aria2` | `md-download` | U+F01DA | yes | place-downloads |
| `bak` | `md-file_restore` | U+F0670 | **new** | - |
| `old` | `md-file_restore` | U+F0670 | **new** | - |
| `orig` | `md-file_undo` | U+F08DC | **new** | - |
| `id_rsa` | `md-key` | U+F0306 | **new** | - |
| `id_ed25519` | `md-key` | U+F0306 | **new** | - |
| `known_hosts` | `md-key` | U+F0306 | **new** | - |
| `authorized_keys` | `md-key` | U+F0306 | **new** | - |
| `hosts` | `md-server_network` | U+F048D | **new** | - |
| `fstab` | `md-harddisk` | U+F02CA | yes | harddisk |
| `crontab` | `md-clock` | U+F0954 | yes | clock |
| `passwd` | `md-account` | U+F0004 | **new** | - |
| `group` | `md-account` | U+F0004 | **new** | - |
| `shadow` | `md-lock` | U+F033E | **new** | - |
| `sudoers` | `md-shield_key` | U+F0BC4 | **new** | - |

## 6. Specific glyph available over the current generic category

### Material Design upgrades

- `diff`: category: `document -> document-file` -> `md-file_compare` (U+F08AA)
- `patch`: category: `document -> document-file` -> `md-file_compare` (U+F08AA)
- `csv`: category: `document -> document-file` -> `md-file_delimited` (U+F0218)
- `tsv`: category: `document -> document-file` -> `md-file_delimited` (U+F0218)
- `ics`: category: `document -> document-file` -> `md-calendar` (U+F00ED)
- `vcf`: category: `document -> document-file` -> `md-card_account_details` (U+F05D2)
- `srt`: category: `document -> document-file` -> `md-subtitles` (U+F0A16)
- `vtt`: category: `document -> document-file` -> `md-subtitles` (U+F0A16)
- `ass`: category: `document -> document-file` -> `md-subtitles` (U+F0A16)
- `ssa`: category: `document -> document-file` -> `md-subtitles` (U+F0A16)
- `sub`: category: `document -> document-file` -> `md-subtitles` (U+F0A16)
- `doc`: category: `document -> document-file` -> `md-file_word` (U+F022C)
- `docx`: category: `document -> document-file` -> `md-file_word` (U+F022C)
- `odt`: category: `document -> document-file` -> `md-file_word` (U+F022C)
- `rtf`: category: `document -> document-file` -> `md-file_word` (U+F022C)
- `pages`: category: `document -> document-file` -> `md-file_word` (U+F022C)
- `wpd`: category: `document -> document-file` -> `md-file_word` (U+F022C)
- `abw`: category: `document -> document-file` -> `md-file_word` (U+F022C)
- `odf`: category: `document -> document-file` -> `md-file_word` (U+F022C)
- `ott`: category: `document -> document-file` -> `md-file_word` (U+F022C)
- `xls`: category: `document -> document-file` -> `md-file_excel` (U+F021B)
- `xlsx`: category: `document -> document-file` -> `md-file_excel` (U+F021B)
- `ods`: category: `document -> document-file` -> `md-file_excel` (U+F021B)
- `ppt`: category: `document -> document-file` -> `md-file_powerpoint` (U+F0227)
- `pptx`: category: `document -> document-file` -> `md-file_powerpoint` (U+F0227)
- `odp`: category: `document -> document-file` -> `md-file_powerpoint` (U+F0227)
- `odg`: category: `document -> document-file` -> `md-file_image` (U+F021F)
- `png`: category: `image -> image-file` -> `md-file_png_box` (U+F0E2D)
- `jpg`: category: `image -> image-file` -> `md-file_jpg_box` (U+F0225)
- `jpeg`: category: `image -> image-file` -> `md-file_jpg_box` (U+F0225)
- `jpe`: category: `image -> image-file` -> `md-file_jpg_box` (U+F0225)
- `jfif`: category: `image -> image-file` -> `md-file_jpg_box` (U+F0225)
- `gif`: category: `image -> image-file` -> `md-file_gif_box` (U+F0D78)
- `svg`: category: `image -> image-file` -> `md-svg` (U+F0721)
- `m3u`: category: `audio -> audio-file` -> `md-playlist_music` (U+F0CB8)
- `m3u8`: category: `audio -> audio-file` -> `md-playlist_music` (U+F0CB8)
- `jar`: category: `archive -> archive-file` -> `md-language_java` (U+F0B37)
- `war`: category: `archive -> archive-file` -> `md-language_java` (U+F0B37)
- `ear`: category: `archive -> archive-file` -> `md-language_java` (U+F0B37)
- `whl`: category: `archive -> archive-file` -> `md-language_python` (U+F0320)
- `egg`: category: `archive -> archive-file` -> `md-language_python` (U+F0320)
- `gem`: category: `archive -> archive-file` -> `md-language_ruby` (U+F0D2D)
- `crate`: category: `archive -> archive-file` -> `md-language_rust` (U+F1617)
- `nupkg`: category: `archive -> archive-file` -> `md-language_csharp` (U+F031B)
- `vsix`: category: `archive -> archive-file` -> `md-microsoft_visual_studio_code` (U+F0A1E)
- `ipa`: category: `archive -> archive-file` -> `md-apple` (U+F0035)
- `xpi`: category: `archive -> archive-file` -> `md-firefox` (U+F0239)
- `exe`: category: `executable -> executable-file` -> `md-microsoft_windows` (U+F05B3)
- `msi`: category: `executable -> executable-file` -> `md-microsoft_windows` (U+F05B3)
- `appimage`: category: `executable -> executable-file` -> `md-linux` (U+F033D)
- `class`: category: `executable -> executable-file` -> `md-language_java` (U+F0B37)
- `deb`: category: `package -> package-file` -> `md-debian` (U+F08DA)
- `rpm`: category: `package -> package-file` -> `md-redhat` (U+F111B)
- `appx`: category: `package -> package-file` -> `md-microsoft_windows` (U+F05B3)
- `msix`: category: `package -> package-file` -> `md-microsoft_windows` (U+F05B3)
- `dmg`: category: `disk -> disk-file` -> `md-apple` (U+F0035)
- `vhd`: category: `disk -> disk-file` -> `md-harddisk` (U+F02CA)
- `vhdx`: category: `disk -> disk-file` -> `md-harddisk` (U+F02CA)
- `vdi`: category: `disk -> disk-file` -> `md-harddisk` (U+F02CA)
- `qcow2`: category: `disk -> disk-file` -> `md-harddisk` (U+F02CA)
- `vmdk`: category: `disk -> disk-file` -> `md-harddisk` (U+F02CA)
- `mdb`: category: `database -> database-file` -> `md-microsoft_access` (U+F138E)
- `accdb`: category: `database -> database-file` -> `md-microsoft_access` (U+F138E)
- `parquet`: category: `database -> database-file` -> `md-file_table` (U+F0C7E)
- `avro`: category: `database -> database-file` -> `md-file_table` (U+F0C7E)
- `orc`: category: `database -> database-file` -> `md-file_table` (U+F0C7E)
- `feather`: category: `database -> database-file` -> `md-file_table` (U+F0C7E)
- `arrow`: category: `database -> database-file` -> `md-file_table` (U+F0C7E)
- `pub`: category: `certificate -> certificate-file` -> `md-key` (U+F0306)
- `kdbx`: category: `certificate -> certificate-file` -> `md-key` (U+F0306)
- `key`: category: `certificate -> certificate-file` -> `md-key` (U+F0306)
- `p12`: category: `certificate -> certificate-file` -> `md-key` (U+F0306)
- `pfx`: category: `certificate -> certificate-file` -> `md-key` (U+F0306)
- `gpg`: category: `certificate -> certificate-file` -> `md-shield_key` (U+F0BC4)
- `asc`: category: `certificate -> certificate-file` -> `md-shield_key` (U+F0BC4)
- `sig`: category: `certificate -> certificate-file` -> `md-file_sign` (U+F19C3)
- `desktop`: category: `config -> config-file` -> `md-application` (U+F08C6)
- `reg`: category: `config -> config-file` -> `md-microsoft_windows` (U+F05B3)
- `inf`: category: `config -> config-file` -> `md-microsoft_windows` (U+F05B3)
- `graphql`: category: `code -> code-file` -> `md-graphql` (U+F0877)
- `gql`: category: `code -> code-file` -> `md-graphql` (U+F0877)
- `awk`: category: `code -> code-file` -> `md-script` (U+F0BC1)
- `sed`: category: `code -> code-file` -> `md-script` (U+F0BC1)
- `ninja`: category: `code -> code-file` -> `md-ninja` (U+F0774)
- `blend`: category: `model -> model-file` -> `md-blender_software` (U+F00AB)
- `dwg`: category: `model -> model-file` -> `md-file_cad` (U+F0EEB)
- `msg`: category: `email -> email-file` -> `md-microsoft_outlook` (U+F0D22)
- `mbox`: category: `email -> email-file` -> `md-email_multiple` (U+F0EE7)
- `.gitignore`: manifest: `config-file` -> `md-git` (U+F02A2)
- `.gitattributes`: manifest: `config-file` -> `md-git` (U+F02A2)
- `.gitmodules`: manifest: `config-file` -> `md-git` (U+F02A2)
- `.gitconfig`: manifest: `config-file` -> `md-git` (U+F02A2)
- `Cargo.lock`: category: `config -> config-file` -> `md-language_rust` (U+F1617)
- `requirements.txt`: manifest: `document-file` -> `md-language_python` (U+F0320)
- `Caddyfile`: manifest: `code-file` -> `md-web` (U+F059F)
- `Snakefile`: manifest: `code-file` -> `md-language_python` (U+F0320)
- `SConstruct`: manifest: `code-file` -> `md-language_python` (U+F0320)
- `SConscript`: manifest: `code-file` -> `md-language_python` (U+F0320)
- `configure`: manifest: `code-file` -> `md-script` (U+F0BC1)
- `poetry.lock`: category: `config -> config-file` -> `md-language_python` (U+F0320)
- `uv.lock`: category: `config -> config-file` -> `md-language_python` (U+F0320)
- `Pipfile.lock`: category: `config -> config-file` -> `md-language_python` (U+F0320)
- `composer.lock`: category: `config -> config-file` -> `md-language_php` (U+F031F)
- `Gemfile.lock`: category: `config -> config-file` -> `md-language_ruby` (U+F0D2D)
- `id_rsa`: manifest: `certificate-file` -> `md-key` (U+F0306)
- `id_ed25519`: manifest: `certificate-file` -> `md-key` (U+F0306)
- `known_hosts`: manifest: `config-file` -> `md-key` (U+F0306)
- `authorized_keys`: manifest: `config-file` -> `md-key` (U+F0306)
- `hosts`: manifest: `config-file` -> `md-server_network` (U+F048D)
- `fstab`: manifest: `config-file` -> `md-harddisk` (U+F02CA)
- `crontab`: manifest: `config-file` -> `md-clock` (U+F0954)
- `passwd`: manifest: `config-file` -> `md-account` (U+F0004)
- `group`: manifest: `config-file` -> `md-account` (U+F0004)
- `shadow`: manifest: `config-file` -> `md-lock` (U+F033E)
- `sudoers`: manifest: `config-file` -> `md-shield_key` (U+F0BC4)

### Non-Material-Design upgrades (no reasonable MD glyph exists)

- `ino`: category: `code -> code-file` -> `linux-arduino` (U+F34B)
- `purs`: category: `code -> code-file` -> `dev-purescript` (U+E875)
- `mk`: category: `code -> code-file` -> `seti-makefile` (U+E673)
- `bazel`: category: `code -> code-file` -> `dev-bazel` (U+E8F9)
- `star`: category: `code -> code-file` -> `dev-bazel` (U+E8F9)
- `coffee`: category: `code -> code-file` -> `dev-coffeescript` (U+E751)
- `qml`: category: `code -> code-file` -> `linux-qt` (U+F375)
- `ui`: category: `code -> code-file` -> `linux-qt` (U+F375)
- `.vimrc`: manifest: `config-file` -> `dev-vim` (U+E7C5)
- `.gvimrc`: manifest: `config-file` -> `dev-vim` (U+E7C5)
- `.viminfo`: manifest: `config-file` -> `dev-vim` (U+E7C5)
- `.init.vim`: manifest: `language-vim` -> `dev-neovim` (U+E83A)
- `CMakeLists.txt`: manifest: `code-file` -> `dev-cmake` (U+E794)
- `pom.xml`: manifest: `language-xml` -> `dev-maven` (U+E82C)

## 7. True gaps: no sensible glyph in the pinned font

- **shells**: `nu`, `xonsh`, `elvish`
- **build**: `meson.build`
- **misc**: `tmp`, `pid`, `seed`

## 8. Recommended priority

| # | name | glyph | codepoint | why |
|---:|---|---|---|---|
| 1 | `docx` | `md-file_word` | U+F022C | word-processing documents are everywhere and md-file_word exists |
| 2 | `xlsx` | `md-file_excel` | U+F021B | spreadsheets; md-file_excel exists |
| 3 | `pptx` | `md-file_powerpoint` | U+F0227 | presentations; md-file_powerpoint exists |
| 4 | `csv` | `md-file_delimited` | U+F0218 | md-file_delimited is exactly a delimited table |
| 5 | `png` | `md-file_png_box` | U+F0E2D | md-file_png_box exists |
| 6 | `jpg` | `md-file_jpg_box` | U+F0225 | md-file_jpg_box exists |
| 7 | `gif` | `md-file_gif_box` | U+F0D78 | md-file_gif_box exists |
| 8 | `svg` | `md-svg` | U+F0721 | md-svg exists |
| 9 | `deb` | `md-debian` | U+F08DA | md-debian exists |
| 10 | `rpm` | `md-redhat` | U+F111B | md-redhat exists |
| 11 | `dmg` | `md-apple` | U+F0035 | md-apple exists |
| 12 | `vhdx` | `md-harddisk` | U+F02CA | virtual disks share md-harddisk |
| 13 | `parquet` | `md-file_table` | U+F0C7E | columnar data; md-file_table exists |
| 14 | `jsonl` | `md-code_json` | U+F0626 | JSON lines; md-code_json exists |
| 15 | `srt` | `md-subtitles` | U+F0A16 | subtitles; md-subtitles exists |
| 16 | `m3u` | `md-playlist_music` | U+F0CB8 | playlists; md-playlist_music exists |
| 17 | `diff` | `md-file_compare` | U+F08AA | diffs and patches; md-file_compare exists |
| 18 | `key` | `md-key` | U+F0306 | private keys; md-key is more precise than the certificate glyph |
| 19 | `blend` | `md-blender_software` | U+F00AB | md-blender exists |
| 20 | `dwg` | `md-file_cad` | U+F0EEB | CAD drawings; md-file_cad exists |

## 9. Notes and resolution conflicts

- The extension rule runs before the filename rule, so a filename entry cannot override a manifest extension. `flake.nix` and `pom.xml` are already decided by their extensions.
- `sqlite` and `sqlite3` are mapped to the SQLite language glyph, so the database category glyph never applies to them.
- `m` and `mm` are Objective-C in the manifest, so MATLAB `m` files (and Mathematica `m` files) show the Objective-C glyph.
- `pl` is Perl in the manifest, so Prolog `pl` files show the Perl glyph.
- `key` is in the certificate category, so an Apple Keynote `key` file shows a certificate. `p12`, `pfx`, `pub` and `kdbx` share that bucket.
- `sc` is Scala in the manifest, which also catches SuperCollider sources.
- `m3u8` is in the audio array, but it is also the HLS video playlist extension.
- `bin` is a disk image, although many binaries use it. `ts` is TypeScript, although MPEG transport streams use it too.
- `o` and `a` are executable-category object/library files; the executable glyph is generic but reasonable.
- `apk` is an Android package in the manifest even though the archive array also lists it.
- The `.tar.gz` family classifies by its last extension (`gz`), so it lands in the archive category.
- Candidate glyphs were read from the pinned font cmap with fontTools. A glyph named after a word was only used when the artwork's concept matched, so, for example, `md-crystal_ball` is not proposed for Crystal.

