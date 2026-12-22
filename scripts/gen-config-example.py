#!/usr/bin/env python3
"""Regenerate config.example.toml from the schema, action table, and palette.

Run from the repo root after any config change: python3 scripts/gen-config-example.py
The schema drift tests in src/config/schema/ fail when a setting, default, or
preset-owned key is missing from the result; they do not check formatting, so
regenerate rather than hand-edit.
Description comments sit on the setting line, aligned to one column.
"""
import glob
import re

# Every schema source, wherever a settings category lives. The order inside a
# section follows the file order, so keep it stable and sorted.
schema = ''.join(open(path).read() for path in sorted(glob.glob('src/config/schema/*.rs')))
specs = []
for m in re.finditer(r'const (\w+_SPEC): SettingSpec = SettingSpec \{(.*?)\n\};', schema, re.S):
    body = m.group(2)

    def field(name, body=body):
        """Read one spec field, stopping at the first top-level comma or newline."""
        mm = re.search(re.escape(name) + r':\s*', body)
        if mm is None:
            return '?'
        out = []
        quoted = False
        index = mm.end()
        while index < len(body):
            char = body[index]
            if char == '\\' and quoted:
                out.append(body[index:index + 2])
                index += 2
                continue
            if char == '"':
                quoted = not quoted
            elif not quoted and char in ',\n':
                break
            out.append(char)
            index += 1
        return ''.join(out).strip()

    specs.append(dict(section=field('section').strip('"'), toml=field('toml_key').strip('"'),
                      default=field('default_text').strip('"'), help=field('help').strip('"'),
                      kind=field('kind').split('::')[-1]))

# Animation rows are built from tables at runtime, so read the same source
# tables. The schema drift test fails if this copy and the schema disagree.
animation_source = open('src/config/animation.rs').read()


def animation_names(constant):
    block = re.search(r'pub const ALL: \[Self; %s\]\s*=\s*\[(.*?)\];' % constant, animation_source, re.S)
    return re.findall(r'Self::(\w+)', block.group(1))


def kebab(name):
    return re.sub(r'(?<!^)(?=[A-Z])', '-', name).lower()


surfaces = animation_names('SURFACE_COUNT')
fields = animation_names('FIELD_COUNT')
# Mirrors `default_text`; the schema drift test fails if it drifts.
animation_defaults = {'Enabled': 'false', 'Exit': 'false', 'Fade': '100', 'Slide': '2',
                      'SlideDir': 'auto', 'Stagger': '60', 'Ease': 'out-quad',
                      'Ms': '160', 'ExitMs': '100', 'Container': 'false'}
animation_kinds = {'Enabled': 'Boolean', 'Exit': 'Boolean', 'Fade': 'Integer', 'Slide': 'Integer',
                   'Stagger': 'Integer', 'Ms': 'Integer', 'ExitMs': 'Integer', 'Container': 'Boolean',
                   'SlideDir': 'AnimationSlideDir', 'Ease': 'AnimationEase'}
animation_help = {
    'Enabled': 'Animate this surface\'s items.',
    'Fade': 'Fade amount: 0 keeps items fully visible, 100 fades them in from invisible.',
    'Slide': 'Travel in cells: 0 is no translate. The Settings row steps 0 to 8.',
    'SlideDir': 'Choose auto, left, right, up, or down.',
    'Stagger': 'Spread the item starts over this percent of the duration.',
    'Ease': 'Pick the easing curve.',
    'Ms': 'Milliseconds per half; 0 shows the final frame at once. A replacement runs exit then entrance, about twice this. The Settings row steps 0 to 1000 by 20.',
    'Exit': 'Run the leaving half; off drops the old items at once.',
    'ExitMs': 'Exit milliseconds; 0 drops the old items at once. The Settings row steps 0 to 1000 by 20.',
    'Container': 'Also animate the surface container: an overlay\'s panel and its fill scrim.',
}
for surface in surfaces:
    for name in fields:
        default = 'true' if surface == 'Toast' and name in ('Enabled', 'Exit') else animation_defaults[name]
        specs.append(dict(section='animations.' + kebab(surface), toml=kebab(name),
                          default=default,
                          help=('Terminal output is not animated; this setting is ignored.'
                                if surface == 'Terminal' else animation_help[name]),
                          kind=animation_kinds[name]))

actions = []
for m in re.finditer(r'\((\w+), "([^"]*)", "([^"]*)", "([^"]*)", "([^"]*)", &\[([^\]]*)\]\),',
                     open('src/keys/action.rs').read()):
    actions.append((m.group(3), re.findall(r'"([^"]*)"', m.group(6)), m.group(5)))

assets = open('src/theme/assets.rs').read()
# The Tokyo Night dark preset reuses DEFAULT_THEME, so read that constant:
# slicing the BUILT_INS entry would stop at the `dark: DEFAULT_THEME,` line.
start = assets.index('const DEFAULT_THEME: ResolvedTheme = ResolvedTheme {')
dark = assets[start:assets.index('\n};', start)]


def rgb(fieldname):
    mm = re.search(fieldname + r': Color::from_rgb\((0x[0-9a-f]+), (0x[0-9a-f]+), (0x[0-9a-f]+)\)', dark)
    return '#%02x%02x%02x' % tuple(int(g, 16) for g in mm.groups())


ansi = ['#%02x%02x%02x' % tuple(int(g, 16) for g in t)
        for t in re.findall(r'Color::from_rgb\((0x[0-9a-f]+), (0x[0-9a-f]+), (0x[0-9a-f]+)\)',
                            dark[dark.index('ansi: ['):])]
assert len(ansi) == 16, len(ansi)

overrides = [('bg', 'surface_base'), ('sidebarBg', 'surface_raised'), ('sidebarFg', 'text_sidebar'),
             ('sidebarFgMuted', 'text_sidebar_muted'), ('statusBg', 'status_background'),
             ('statusFg', 'status_foreground'), ('statusFgMuted', 'status_foreground_muted'),
             ('accent', 'accent'), ('accentBg', 'surface_selected'),
             ('hoverBg', 'surface_high'), ('border', 'border_normal'), ('divider', 'border_strong'),
             ('white', 'text_base'), ('syntaxString', 'syntax_string'), ('syntaxNumber', 'syntax_number'),
             ('syntaxType', 'syntax_type'), ('syntaxFunction', 'syntax_function'),
             ('syntaxOperator', 'syntax_operator'), ('syntaxProperty', 'syntax_property')]
overrides += [(f'ansi{i}', None) for i in range(16)]

# (code, description) pairs; block comments are inserted as (None, text) markers.
lines = []
headers = {"appearance": "Palette and interface appearance settings.", "file-view": "File view settings.",
           "sidebar": "Places sidebar settings.", "preview": "Preview pane settings.",
           "terminal": "Embedded terminal settings.",
           "status-bar": "Status bar settings.",
           "behavior": "Interaction threshold settings.",
           "performance": "Cache and rendering settings.",
           "notifications": "Notification settings.",
           "context-menu": "Right-click menu behavior, layout, and custom commands.",
           "advanced": "Diagnostics and maintenance settings.", "keys": "Keybinding settings.",
           "animations.terminal": "The terminal keeps this spec for shape consistency but never animates its output."}
for sec in ["appearance", "file-view", "sidebar", "preview", "terminal", "status-bar", "behavior", "notifications", "keys", "context-menu", "performance", "advanced"] + ['animations.' + kebab(surface) for surface in surfaces]:
    lines.append((f"[{sec}]", None))
    lines.append((None, headers.get(sec, f"Entrance and exit settings for the {sec.split('.')[-1]} surface.")))
    for sp in specs:
        if sp['section'] != sec:
            continue
        val = sp['default'] if sp['kind'] in ('Integer', 'Boolean') else '"' + sp['default'] + '"'
        # A preset owns the view and type-to-search defaults, so showing them
        # active would make changing `preset` in a copied example do nothing.
        if sec == "file-view" and sp['toml'] in ("view", "type-to-search"):
            lines.append((f"# {sp['toml']} = {val}", sp['help']))
        else:
            lines.append((f"{sp['toml']} = {val}", sp['help']))
    if sec == "appearance":
        lines.append((None, "Flat color overrides, applied after the preset and mode resolve."))
        lines.append((None, "Colors accept #rgb, #rgba, #rrggbb, or #rrggbbaa; the last byte is alpha."))
        lines.append((None, "Uncomment any line to pin that color. Values below are the Tokyo"))
        lines.append((None, "Night dark palette, so uncommenting one changes nothing by itself."))
        for key, fieldname in overrides:
            hexv = rgb(fieldname) if fieldname else ansi[int(key[4:])]
            lines.append((f'# {key} = "{hexv}"', None))
    if sec == "context-menu":
        lines.append((None, "Each layout is an ordered token list. A token is a built-in name,"))
        lines.append((None, "cmd:ID, menu:ID, sep, or blank. Missing surfaces use their defaults."))
        lines.append((None, "A menu:ID token is a flyout; its action is the left-click and Enter default."))
        lines.append((None, "Custom commands run on the serial operation queue."))
        lines.append((None, "Placeholders: {path} {name} {stem} {ext} {parent} {paths} {cwd}."))
        lines.append((None, "Shell mode single-quotes every path; argv mode splits on quotes."))
    if sec == "keys":
        lines.append((None, "One list per action. An empty list unbinds the action."))
        lines.append((None, "Aliases like enter/return and ctrl/control mean the same key."))
        lines.append((None, "One item may be a comma list of keys, such as ctrl+a,ctrl+b."))
        # The action table is in presentation order, not grouped by command
        # prefix, so a per-group header would repeat and mislead. The command
        # name already carries its group.
        for command, shorts, help_text in actions:
            rendered = ", ".join(f'"{s}"' for s in shorts)
            lines.append((f'# "{command}" = [{rendered}]', help_text))
    lines.append((None, ""))

# Commented entries (bindings, color overrides) are aligned too: measuring only
# active lines let the longest ones overflow the column and glue into `#`.
column = max(len(code) for code, _ in lines if code) + 1
out = ["# tfm example configuration.",
       "#",
       "# Every supported setting with its default. Copy it to your config path",
       "# (tfm prints the selected path at startup, or pass --config) and edit.",
       "# Active lines are the defaults. Commented entries are preset-owned keys",
       "# and the color block: leave them out to follow the preset or palette, or",
       "# uncomment one to pin it.",
       "# This file is kept in sync with the schema by a test: any config change",
       "# must update it in the same commit. Regenerate with",
       "# python3 scripts/gen-config-example.py",
       ""]
for code, description in lines:
    if code is None:
        out.append(f"# {description}" if description else "")
    elif description:
        out.append(f"{code}{' ' * max(1, column - len(code))}# {description}")
    else:
        out.append(code)
open('config.example.toml', 'w').write("\n".join(out) + "\n")
print(f"config.example.toml regenerated, descriptions aligned at column {column + 1}")
