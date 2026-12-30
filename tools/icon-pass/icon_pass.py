"""Icon pass: every icon the Windows and Android builds use, side by side.

Reads ui/*.slint and the Android build's Kotlin, finds each use of the
Phosphor icon font, works out the size and weight it is drawn at, and
writes one HTML page: a row per icon, the Windows build's uses on the left
and the Android build's on the right, each at its size in the app (Windows
px, Android dp, both as CSS px) over a 4 px grid, so sizes and weights can
be compared by eye. Icons the two share sit in the same row. Shapes drawn
as paths (the mixed mark, and any line drawing in ui/*.slint) follow in a
section of their own.

Sizes come from each icon's role, as assets/icons/icons.json sets them; a
size that is no role's is marked off the scale. Each app's own font is
embedded, so a glyph missing from one app's cut-down font shows as missing.

    python tools/icon-pass/icon_pass.py [--out target/icon-pass/icons.html]

Uses fontTools (pip install fonttools) to check which glyphs each font has.
"""

from __future__ import annotations

import argparse
import base64
import html
import json
import re
import sys
from collections import defaultdict
from dataclasses import dataclass, field
from pathlib import Path

from fontTools.ttLib import TTFont

ROOT = Path(__file__).resolve().parents[2]
SLINT = sorted((ROOT / "ui").glob("*.slint"))
KOTLIN = ROOT / "android" / "app" / "src" / "main" / "java" / "app" / "tonearm"
FONTS = {
    ("desktop", False): ROOT / "ui" / "phosphor.ttf",
    ("desktop", True): ROOT / "ui" / "phosphor-fill.ttf",
    ("mobile", False): ROOT / "android" / "app" / "src" / "main" / "res" / "font" / "phosphor.ttf",
    ("mobile", True): ROOT / "android" / "app" / "src" / "main" / "res" / "font" / "phosphor_fill.ttf",
}
SPEC = json.loads((ROOT / "assets" / "icons" / "icons.json").read_text(encoding="utf-8"))
# Each role's size, per platform: {"desktop": {"control": 20, …}, "mobile": {…}}.
ROLES = {
    platform: {role: float(v[key]) for role, v in SPEC["sizes"].items() if role != "about"}
    for platform, key in (("desktop", "windows"), ("mobile", "android"))
}


def camel(name: str) -> str:
    head, *rest = name.split("-")
    return head + "".join(w[:1].upper() + w[1:] for w in rest)


def roles_in(expr: str | None, platform: str) -> list[float | None] | None:
    """The sizes of the roles an expression names (`IconRole.nav`,
    `large ? IconRole.nav : IconRole.small`, `IconSize.control`)."""
    if not expr:
        return None
    found = re.findall(r"\bIcon(?:Role|Size)\.(\w+)", expr)
    sizes = [ROLES[platform].get(r.lower()) for r in found]
    return sorted(set(s for s in sizes if s is not None)) or None


@dataclass
class Use:
    """One place an icon is drawn."""

    platform: str  # "desktop" or "mobile"
    name: str
    codepoint: int
    sizes: list[float | None]  # None: the size depends on something only known at run time
    fill: bool | None  # None: either weight, as the app decides
    where: str


@dataclass
class Drawn:
    """A shape the Windows build draws as a path."""

    owner: str
    commands: str
    width: float
    viewbox: float
    stroke: float | None
    where: str


# ----------------------------------------------------------------- helpers


def line_of(text: str, pos: int) -> int:
    return text.count("\n", 0, pos) + 1


def slint_place(text: str, pos: int) -> str:
    """The file and line of a place in the windows' files, read as one."""
    start = text.rfind("// file: ", 0, pos)
    return f"{text[start + 9:text.index(chr(10), start)]}:{line_of(text[start:], pos - start) - 1}"


def matching(text: str, start: int, open_: str, close: str) -> int:
    """The index of the bracket closing the one at `start`."""
    depth = 0
    in_str = False
    i = start
    while i < len(text):
        c = text[i]
        if in_str:
            if c == "\\":
                i += 1
            elif c == '"':
                in_str = False
        elif c == '"':
            in_str = True
        elif c == open_:
            depth += 1
        elif c == close:
            depth -= 1
            if depth == 0:
                return i
        i += 1
    return len(text) - 1


def unmatched_open(text: str, pos: int, open_: str, close: str) -> int:
    """The nearest bracket before `pos` that is still open there, or -1."""
    depth = 0
    i = pos - 1
    while i >= 0:
        c = text[i]
        if c == close:
            depth += 1
        elif c == open_:
            if depth == 0:
                return i
            depth -= 1
        i -= 1
    return -1


def px_values(expr: str, unit: str) -> list[float] | None:
    """Every size a binding can take, when it is made only of literals
    (`18px`, `root.collapsed ? 18px : 22px`); None when it reads anything
    else."""
    expr = expr.strip().rstrip(";")
    found = re.findall(r"(\d+(?:\.\d+)?)" + unit, expr)
    rest = re.sub(r"(\d+(?:\.\d+)?)" + unit, "", expr)
    rest = re.sub(r"^.*?\?", "", rest) if "?" in rest else rest
    if found and not re.search(r"[A-Za-z_]", re.sub(r"(root|self|parent)\.[\w-]+", "", rest).replace(":", "")):
        return [float(v) for v in dict.fromkeys(found)]
    return None


# ------------------------------------------------------------------ Windows


def slint_icons(text: str) -> dict[str, int]:
    return {g["name"]: int(g["code"], 16) for g in SPEC["glyphs"]}


@dataclass
class Element:
    kind: str
    props: dict[str, str]
    body: str


def element_at(text: str, pos: int) -> Element | None:
    """The element whose own properties include `pos`."""
    brace = unmatched_open(text, pos, "{", "}")
    if brace < 0:
        return None
    head = text[text.rfind("\n", 0, brace) + 1:brace]
    kinds = re.findall(r"([A-Z][\w-]*)\s*$", head.strip() + " ")
    kind = re.findall(r"([A-Z][\w-]*)", head)
    end = matching(text, brace, "{", "}")
    body = text[brace + 1:end]
    return Element(kind[-1] if kind else (kinds[-1] if kinds else "?"), own_props(body), body)


def own_props(body: str) -> dict[str, str]:
    """`name: value;` at the element's own level, not its children's."""
    props = {}
    depth = 0
    i = 0
    start = 0
    while i < len(body):
        c = body[i]
        if c == '"':
            i = body.index('"', i + 1) if '"' in body[i + 1:] else len(body)
        elif c in "{([":
            depth += 1
        elif c in "})]":
            depth -= 1
            if depth == 0 and c == "}":
                start = i + 1
        elif c == ";" and depth == 0:
            stmt = re.sub(r"//[^\n]*", "", body[start:i]).strip()
            m = re.fullmatch(r"(?:in(?:-out)? property <[^>]+> |out property <[^>]+> |property <[^>]+> )?([\w-]+)\s*:\s*(.*)", stmt, re.S)
            if m and "=>" not in m.group(2):
                props[m.group(1)] = m.group(2).strip()
            start = i + 1
        i += 1
    return props


class SlintComponents:
    def __init__(self, text: str):
        self.text = text
        self.defs: dict[str, tuple[str, str]] = {}
        for m in re.finditer(r"^(?:export )?component ([\w-]+) inherits ([\w-]+) \{", text, re.M):
            brace = m.end() - 1
            self.defs[m.group(1)] = (m.group(2), text[brace + 1:matching(text, brace, "{", "}")])

    def default(self, kind: str, prop: str) -> str | None:
        seen = set()
        while kind in self.defs and kind not in seen:
            seen.add(kind)
            base, body = self.defs[kind]
            props = own_props(body)
            if prop in props:
                return props[prop]
            kind = base
        return None

    def is_icon(self, kind: str) -> bool:
        seen = set()
        while kind in self.defs and kind not in seen:
            seen.add(kind)
            kind = self.defs[kind][0]
        return kind == "Icon"

    def resolve(self, kind: str, props: dict[str, str], depth: int = 0) -> tuple[list[float | None], bool | None]:
        """The sizes and weight an icon handed to `kind` is drawn at."""
        def value(prop: str) -> str | None:
            return props.get(prop) if prop in props else self.default(kind, prop)

        def weight() -> bool | None:
            v = value("fill")
            if v is None or v == "false":
                return False
            if v == "true":
                return True
            return None

        if kind in ("Icon", "Text") or self.is_icon(kind) or depth > 4:
            v = value("font-size") or "18px"
            if "root.role" in v:
                return roles_in(value("role"), "desktop") or [None], weight()
            if "root.box" in v:
                box = px_values(value("box") or "", "px")
                return [round(b * 0.4, 1) for b in box] if box else [None], weight()
            return (px_values(v, "px") or roles_in(v, "desktop") or [None]), weight()
        # A component that takes the icon: find where it draws it.
        if kind in self.defs:
            body = self.defs[kind][1]
            for m in re.finditer(r"(?:text|icon)\s*:\s*(?:root\.)?icon\s*;", body):
                inner = element_at(body, m.start())
                if inner is None:
                    continue
                inner_props = {}
                for k, v in inner.props.items():
                    # What the outer use sets, or the component's default.
                    ref = re.fullmatch(r"(?:root\.)?([\w-]+)", v)
                    if ref and k in ("font-size", "size", "fill", "role") and ref.group(1) not in ("true", "false"):
                        outer = value(ref.group(1))
                        inner_props[k] = outer if outer is not None else v
                    else:
                        inner_props[k] = v
                return self.resolve(inner.kind, inner_props, depth + 1)
        by_role = roles_in(value("role"), "desktop")
        if by_role:
            return by_role, weight()
        v = value("size") or value("font-size")
        return (px_values(v, "px") if v else None) or [None], weight()


def desktop_uses(text: str) -> tuple[list[Use], dict[str, int]]:
    icons = slint_icons(text)
    comps = SlintComponents(text)
    uses = []
    for m in re.finditer(r"Icons\.([\w-]+)", text):
        name = m.group(1)
        if name not in icons:
            continue
        el = element_at(text, m.start())
        if el is None:
            continue
        sizes, fill = comps.resolve(el.kind, el.props)
        uses.append(Use("desktop", name, icons[name], sizes, fill, f"{slint_place(text, m.start())} ({el.kind})"))
    return uses, icons


def desktop_drawn(text: str) -> list[Drawn]:
    drawn = []
    for m in re.finditer(r"\bPath \{", text):
        brace = m.end() - 1
        body = text[brace + 1:matching(text, brace, "{", "}")]
        props = own_props(body)
        cmds = re.findall(r'"([^"]*)"', props.get("commands", ""))
        if not cmds or not any(re.search(r"[MLAZC]", c) for c in cmds):
            continue
        width = px_values(props.get("width", ""), "px")
        box = props.get("viewbox-width", "").strip()
        if not width or not re.fullmatch(r"\d+(\.\d+)?", box):
            continue
        owner = "?"
        for c in re.finditer(r"^(?:export )?component ([\w-]+)", text[:m.start()], re.M):
            owner = c.group(1)
        stroke = None
        if "stroke" in props and props["stroke"] not in ("transparent",):
            sw = px_values(props.get("stroke-width", "1.5px"), "px")
            stroke = sw[0] if sw else 1.5
        drawn.append(Drawn(owner, " ".join(cmds), width[0], float(box), stroke, slint_place(text, m.start())))
    return drawn


# ------------------------------------------------------------------ Android


def kotlin_sources() -> dict[str, str]:
    return {p.name: p.read_text(encoding="utf-8") for p in sorted(KOTLIN.glob("*.kt"))}


def kotlin_icons(sources: dict[str, str]) -> dict[str, int]:
    return {camel(g["name"]): int(g["code"], 16) for g in SPEC["glyphs"]}


def split_args(args: str) -> list[str]:
    out, depth, start, in_str = [], 0, 0, False
    for i, c in enumerate(args):
        if in_str:
            if c == '"' and args[i - 1] != "\\":
                in_str = False
        elif c == '"':
            in_str = True
        elif c in "([{":
            depth += 1
        elif c in ")]}":
            depth -= 1
        elif c == "," and depth == 0:
            out.append(args[start:i].strip())
            start = i + 1
    if args[start:].strip():
        out.append(args[start:].strip())
    return out


@dataclass
class Fun:
    params: list[tuple[str, str | None]]
    body: str


class KotlinFuns:
    def __init__(self, sources: dict[str, str]):
        self.funs: dict[str, Fun] = {}
        for text in sources.values():
            for m in re.finditer(r"\bfun (\w+)\(", text):
                open_ = m.end() - 1
                close = matching(text, open_, "(", ")")
                params = []
                for p in split_args(text[open_ + 1:close]):
                    pm = re.match(r"(?:/\*\*.*?\*/\s*)?(\w+)\s*:\s*[^=]+?(?:=\s*(.+))?$", p, re.S)
                    if pm:
                        params.append((pm.group(1), pm.group(2)))
                brace = text.find("{", close)
                if brace < 0 or text[close:brace].count("\n") > 2:
                    continue
                self.funs.setdefault(m.group(1), Fun(params, text[brace + 1:matching(text, brace, "{", "}")]))

    @staticmethod
    def bind(fun: Fun, args: list[str]) -> dict[str, str]:
        bound = {name: default for name, default in fun.params if default is not None}
        for i, a in enumerate(args):
            named = re.match(r"(\w+)\s*=\s*(.+)$", a, re.S)
            if named and any(named.group(1) == n for n, _ in fun.params):
                bound[named.group(1)] = named.group(2)
            elif i < len(fun.params):
                bound[fun.params[i][0]] = a
        return bound

    def number(self, expr: str | None, env: dict[str, str]) -> float | None:
        """`22.sp`, `size`, `(size.value * 0.42f).sp` and the like, read
        with the call's values."""
        if expr is None:
            return None
        e = expr.strip()
        for _ in range(4):
            e2 = re.sub(r"\b(\w+)\.value\b", lambda m: str(self.number(env.get(m.group(1)), {}) or "x"), e)
            e2 = re.sub(r"^(\w+)$", lambda m: env.get(m.group(1), m.group(1)), e2)
            if e2 == e:
                break
            e = e2
        e = re.sub(r"\.(sp|dp)\b", "", e).replace("f", "")
        if re.fullmatch(r"[\d.\s*/+()-]+", e):
            try:
                return round(float(eval(e)), 1)  # only digits and arithmetic reach here
            except (SyntaxError, ZeroDivisionError):
                return None
        return None

    def resolve(self, call: str, args: list[str], depth: int = 0) -> tuple[list[float | None], bool | None]:
        """The size and weight the icon given to `call(args)` is drawn at."""
        joined = ", ".join(args)
        if call == "Text":
            size = re.search(r"fontSize\s*=\s*([\d.]+)\.sp", joined)
            return [float(size.group(1)) if size else None], "Icons.fill" in joined
        fun = self.funs.get(call)
        if fun is None or depth > 4:
            return [None], None
        env = self.bind(fun, args)
        filled = env.get("filled", "false").strip()
        fill = True if filled == "true" else False if filled == "false" else None
        if call == "Icon":
            return roles_in(env.get("role"), "mobile") or [None], fill
        if call == "ArtGlyph":
            box = self.number(env.get("box"), {})
            return [round(box * 0.4, 1) if box else None], fill
        # A helper that takes the icon: follow it to its own Icon call.
        glyph_params = [n for n, _ in fun.params if n in ("glyph", "icon")] or [fun.params[0][0]] if fun.params else []
        for m in re.finditer(r"\b(\w+)\(", fun.body):
            inner_args = split_args(fun.body[m.end():matching(fun.body, m.end() - 1, "(", ")")])
            if not inner_args or not any(a.split("=")[-1].strip() in glyph_params for a in inner_args):
                continue
            # Its own parameters, with the values this call gives them
            # (in a named argument, only the value: `role = role`).
            def given(a: str) -> str:
                named = re.match(r"(\w+\s*=\s*)(?!=)(.+)$", a, re.S)
                head, val = (named.group(1), named.group(2)) if named else ("", a)
                return head + re.sub(r"\b(\w+)\b", lambda w: env.get(w.group(1), w.group(1)), val)
            inner_args = [given(a) for a in inner_args]
            sizes, fill = self.resolve(m.group(1), inner_args, depth + 1)
            if sizes != [None] or fill is not None:
                return sizes, fill
        return [None], None


def mobile_uses(sources: dict[str, str]) -> tuple[list[Use], dict[str, int]]:
    icons = kotlin_icons(sources)
    funs = KotlinFuns(sources)
    uses = []
    for file, text in sources.items():
        for m in re.finditer(r"\bIcons\.(\w+)\b", text):
            name = m.group(1)
            if name not in icons:
                continue
            # The call the icon is given to, past `if (…)`, `listOf(…)` and such.
            pos = m.start()
            call, args = None, []
            while True:
                open_ = unmatched_open(text, pos, "(", ")")
                if open_ < 0:
                    break
                ident = re.search(r"(\w+)\s*$", text[:open_])
                if ident and ident.group(1) not in ("if", "when", "while", "for", "listOf", "setOf", "mapOf", "Pair", "remember"):
                    call = ident.group(1)
                    args = split_args(text[open_ + 1:matching(text, open_, "(", ")")])
                    break
                pos = open_
            sizes, fill = funs.resolve(call, args) if call else ([None], None)
            uses.append(Use("mobile", name, icons[name], sizes, fill, f"{file}:{line_of(text, m.start())} ({call or 'no call'})"))
    return uses, icons


# --------------------------------------------------------------------- page


def font_face(family: str, path: Path) -> str:
    data = base64.b64encode(path.read_bytes()).decode()
    return f"@font-face {{ font-family: '{family}'; src: url(data:font/ttf;base64,{data}); }}"


def tile(use_group: list[Use], platform: str, fill: bool, size: float | None, has_glyph: bool) -> str:
    u = use_group[0]
    shown = size or 24
    box = max(56, int((shown + 20 + 7) // 8 * 8))
    family = f"{platform}-{'fill' if fill else 'regular'}"
    label = f"{'?' if size is None else f'{size:g}'}{'px' if platform == 'desktop' else 'dp'}"
    label += " · fill" if fill else ""
    title = "\n".join(sorted({x.where for x in use_group})[:12]) + ("\n…" if len({x.where for x in use_group}) > 12 else "")
    # A size that is no role's, outside a picture's placeholder.
    off = size is not None and size not in ROLES[platform].values() and not all("ArtGlyph" in x.where for x in use_group)
    cls = "tile" + ("" if size is not None else " unknown") + ("" if has_glyph else " missing") + (" off" if off else "")
    glyph = html.escape(chr(u.codepoint))
    note = ("" if has_glyph else "<div class='miss'>not in font</div>") + ("<div class='miss'>off the scale</div>" if off else "")
    return (
        f"<div class='{cls}' title='{html.escape(title)}'>"
        f"<div class='canvas' style='width:{box}px;height:{box}px'>"
        f"<div class='em' style='width:{shown}px;height:{shown}px'></div>"
        f"<span style=\"font-family:'{family}';font-size:{shown}px\">{glyph}</span></div>"
        f"<div class='label'>{label}</div><div class='count'>×{len(use_group)}</div>{note}</div>"
    )


def cell(uses: list[Use], platform: str, cmaps: dict) -> str:
    groups: dict[tuple, list[Use]] = defaultdict(list)
    for u in uses:
        fills = [False, True] if u.fill is None else [u.fill]
        for s in u.sizes:
            for f in fills:
                groups[(s if s is not None else -1, f)].append(u)
    out = []
    for (s, f), group in sorted(groups.items(), key=lambda kv: (kv[0][1], kv[0][0])):
        has = group[0].codepoint in cmaps[(platform, f)]
        out.append(tile(group, platform, f, None if s == -1 else s, has))
    return "".join(out) or "<span class='none'>not used</span>"


def drawn_section(drawn: list[Drawn]) -> str:
    rows = []
    seen = set()
    for d in drawn:
        key = (d.owner, d.commands, d.width)
        if key in seen:
            continue
        seen.add(key)
        box = max(56, int((d.width + 20 + 7) // 8 * 8))
        paint = (f"fill='none' stroke='#f4f4f5' stroke-width='{d.stroke * d.viewbox / d.width:g}' stroke-linecap='round'"
                 if d.stroke else "fill='#f4f4f5' fill-rule='evenodd'")
        svg = (f"<svg width='{d.width:g}' height='{d.width:g}' viewBox='0 0 {d.viewbox:g} {d.viewbox:g}'>"
               f"<path d='{html.escape(d.commands)}' {paint}/></svg>")
        rows.append(
            f"<div class='tile' title='{html.escape(d.where)}'><div class='canvas' style='width:{box}px;height:{box}px'>"
            f"<div class='em' style='width:{d.width:g}px;height:{d.width:g}px'></div>{svg}</div>"
            f"<div class='label'>{d.width:g}px</div><div class='count'>{html.escape(d.owner)}</div></div>"
        )
    return "".join(rows)


CSS = """
body { background:#0b0b0d; color:#e8e8ea; font:13px/1.4 system-ui, sans-serif; margin:24px; }
h1 { font-size:20px; margin:0 0 4px; } h2 { font-size:16px; margin:32px 0 8px; }
p.lead { color:#9a9aa2; margin:0 0 16px; max-width:900px; }
table { border-collapse:collapse; width:100%; }
th { text-align:left; color:#9a9aa2; font-weight:600; padding:8px; position:sticky; top:0; background:#0b0b0d; z-index:1; }
td { border-top:1px solid #222228; padding:8px; vertical-align:top; }
td.name { width:180px; color:#cfcfd4; } td.name small { display:block; color:#77777f; }
tr.shared td.name { color:#fff; }
.tiles { display:flex; flex-wrap:wrap; gap:10px; }
.tile { display:flex; flex-direction:column; align-items:center; }
.canvas { position:relative; display:flex; align-items:center; justify-content:center; border:1px solid #2a2a31;
  background-color:#141418;
  background-image:
    linear-gradient(#ff4d6d55, #ff4d6d55), linear-gradient(#ff4d6d55, #ff4d6d55),
    repeating-linear-gradient(0deg, #ffffff12 0 1px, transparent 1px 4px),
    repeating-linear-gradient(90deg, #ffffff12 0 1px, transparent 1px 4px);
  background-size: 100% 1px, 1px 100%, auto, auto;
  background-position: center, center, 0 0, 0 0; background-repeat:no-repeat, no-repeat, repeat, repeat; }
.em { position:absolute; border:1px dashed #4da3ff66; box-sizing:border-box; }
.canvas span { line-height:1; position:relative; color:#f4f4f5; }
.canvas svg { position:relative; }
.label { margin-top:4px; font-variant-numeric:tabular-nums; }
.count { color:#77777f; font-size:11px; }
.unknown .canvas { border-style:dashed; border-color:#d9a400; }
.missing .canvas { border-color:#ff4d6d; } .miss { color:#ff4d6d; font-size:11px; }
.off .canvas { border-color:#ff9f43; } .off .miss { color:#ff9f43; }
.roles { color:#9a9aa2; margin:0 0 16px; } .roles b { color:#e8e8ea; font-weight:600; }
.none { color:#55555c; }
.key { display:flex; gap:18px; color:#9a9aa2; margin:8px 0 16px; flex-wrap:wrap; }
"""


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n")[0])
    ap.add_argument("--out", default=str(ROOT / "target" / "icon-pass" / "icons.html"))
    out = Path(ap.parse_args().out)

    slint = "".join(f"// file: {f.name}\n{f.read_text(encoding='utf-8')}" for f in SLINT)
    desk, desk_names = desktop_uses(slint)
    mob, mob_names = mobile_uses(kotlin_sources())
    drawn = desktop_drawn(slint)
    # The shared shapes, at the roles they are drawn at.
    for name, shape in SPEC["shapes"].items():
        if name == "about":
            continue
        for role in ("mark", "nav"):
            drawn.append(Drawn(f"Shapes.{name} · {role}", shape["path"], ROLES["desktop"][role], float(shape["box"]), None,
                               "assets/icons/icons.json"))
    cmaps = {k: set(TTFont(p).getBestCmap()) for k, p in FONTS.items()}

    by_cp: dict[int, dict[str, list[Use]]] = defaultdict(lambda: {"desktop": [], "mobile": []})
    for u in desk + mob:
        by_cp[u.codepoint][u.platform].append(u)
    names = {cp: n for n, cp in mob_names.items()}
    names.update({cp: n for n, cp in desk_names.items()})

    def order(cp: int):
        both = bool(by_cp[cp]["desktop"]) and bool(by_cp[cp]["mobile"])
        return (0 if both else 1 if by_cp[cp]["desktop"] else 2, names.get(cp, ""))

    rows = []
    for cp in sorted(by_cp, key=order):
        d, m = by_cp[cp]["desktop"], by_cp[cp]["mobile"]
        dn = sorted({u.name for u in d})
        mn = sorted({u.name for u in m})
        label = html.escape(" / ".join(dn) or " / ".join(mn))
        other = f"<small>Android: {html.escape(', '.join(mn))}</small>" if mn and mn != dn and dn else ""
        rows.append(
            f"<tr class='{'shared' if d and m else ''}'><td class='name'>{label}{other}<small>U+{cp:04X}</small></td>"
            f"<td><div class='tiles'>{cell(d, 'desktop', cmaps) if d else '<span class=none>not used</span>'}</div></td>"
            f"<td><div class='tiles'>{cell(m, 'mobile', cmaps) if m else '<span class=none>not used</span>'}</div></td></tr>"
        )

    shared = sum(1 for cp in by_cp if by_cp[cp]["desktop"] and by_cp[cp]["mobile"])
    unknown = sum(1 for u in desk + mob if None in u.sizes)
    off = sum(1 for u in desk + mob if "ArtGlyph" not in u.where
              and any(s is not None and s not in ROLES[u.platform].values() for s in u.sizes))
    roles = " · ".join(
        f"<b>{r}</b> {ROLES['desktop'][r]:g} px / {ROLES['mobile'][r]:g} dp" for r in ROLES["desktop"])
    faces = "\n".join(font_face(f"{p}-{'fill' if f else 'regular'}", path) for (p, f), path in FONTS.items())
    page = f"""<!DOCTYPE html>
<html><head><meta charset="utf-8"><title>Tonearm icon pass</title>
<style>{faces}{CSS}</style></head><body>
<h1>Tonearm icon pass</h1>
<p class="lead">Every icon font glyph each build draws, at the size it draws it: Windows in px, Android in dp, both shown as CSS px.
{len(by_cp)} icons, {shared} used by both builds (listed first). Hover a tile for where it is used.</p>
<div class="key"><span>Grid: 4 px, red lines through the centre</span><span>Blue dashes: the icon's size (its em square)</span>
<span>Yellow dashed: size set at run time, shown at 24</span><span>Red: the glyph is missing from that build's font</span>
<span>Orange: a size no role has</span>
<span>{unknown} uses with a run-time size, {off} off the scale</span></div>
<p class="roles">Roles (assets/icons/icons.json), Windows / Android: {roles}</p>
<table><thead><tr><th>Icon</th><th>Windows build</th><th>Android build</th></tr></thead><tbody>
{''.join(rows)}
</tbody></table>
<h2>Drawn shapes</h2>
<p class="lead">Marks drawn as paths rather than from the font: any line drawing in the ui folder, then the shared shapes both builds draw (assets/icons/icons.json).</p>
<div class="tiles">{drawn_section(drawn)}</div>
</body></html>
"""
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(page, encoding="utf-8")
    print(f"{out}  ({len(by_cp)} icons, {shared} shared, {len(desk)} Windows uses, {len(mob)} Android uses, {unknown} run-time sizes, {off} off the scale)")


if __name__ == "__main__":
    sys.exit(main())
