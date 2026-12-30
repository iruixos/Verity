"""Measure contrast of actual theme tokens using WCAG relative luminance."""

import re
from pathlib import Path

root = Path(__file__).resolve().parents[1] / "crates/desktop/ui"
theme = (root / "theme.cpp").read_text()
view = (root / "views.cpp").read_text()


def colors(source):
    return re.findall("#[A-Fa-f0-9]{6}", source)


def luminance(c):
    rgb = [int(c[i : i + 2], 16) / 255 for i in (1, 3, 5)]

    def linear(u):
        return u / 12.92 if u <= 0.04045 else ((u + 0.055) / 1.055) ** 2.4

    return sum(k * linear(u) for k, u in zip((0.2126, 0.7152, 0.0722), rgb))


def contrast(a, b):
    low, high = sorted((luminance(a), luminance(b)))
    return (high + 0.05) / (low + 0.05)


def measure(name, ink, surfaces, threshold=4.5):
    ratio, a, b = min((contrast(a, b), a, b) for a in ink for b in surfaces)
    assert ratio >= threshold, (name, ratio, a, b)
    print(f"{name}: {ratio:.2f} minimum")


def ramp(a, b):
    return [
        "#"
        + "".join(
            f"{round((int(a[j : j + 2], 16) * (100 - i) + int(b[j : j + 2], 16) * i) / 100):02x}"
            for j in (1, 3, 5)
        )
        for i in range(101)
    ]


assert __debug__
for mode, token in enumerate(("graphite", "paper", "spectrum")):
    palette = colors(theme.split("Colors " + token + " = {")[1].split("};")[0])
    assert len(palette) == 13
    (
        canvas,
        surface,
        panel,
        raised,
        line,
        text,
        secondary,
        accent,
        good,
        warn,
        danger,
        tint,
        focus,
    ) = palette
    surfaces = [canvas, surface, panel, raised, tint]
    measure(token + " text and statuses", [text, secondary, accent, good, warn, danger], surfaces)
    measure(token + " focus and checkbox border", [focus, secondary, accent], surfaces, 3)
    if token == "spectrum":
        accents = colors(theme.split("QList<Accent> accents{")[1].split("};")[0])
        assert len(accents) == 10
        swatches, links = accents[::2], accents[1::2]
        measure("Spectrum link and status accents", links, surfaces)
        selection_ink = colors(theme.split("p.setColor(QPalette::HighlightedText,")[1])[0]
        off = colors(view.split("QColor(selectionColor())")[1].split("else")[0])
        knob = colors(view.split("p.setBrush(isSpectrum()")[1])[0]
        measure("Spectrum switches", swatches + off, [panel, knob], 3)
        measure("Spectrum selected text", [selection_ink], swatches)
        ink = colors(theme.split("QString managerInk()")[1].split("}")[0])[0]
        measure("Spectrum pressed actions", [ink], swatches)
        checked = colors(theme.split("QCheckBox::indicator:checked")[-1].split(";")[0])
        measure("Spectrum checkmark", ["#ffffff"], checked)
        for kind in ("primary:enabled", "primary:enabled:hover", "progress"):
            rule = "QProgressBar::chunk" if kind == "progress" else "QPushButton#" + kind
            stops = colors(theme.split(rule + " {")[-1].split(";")[0])
            assert len(stops) == 3
            for a, b in zip(stops, stops[1:]):
                if kind == "progress":
                    measure("Spectrum progress", ramp(a, b), [line], 3)
                else:
                    measure("Spectrum " + kind, [ink], ramp(a, b))
    else:
        switches = colors(view.split("p.setBrush(isChecked()")[-1].split("p.drawRoundedRect")[0])
        assert len(switches) == 4
        measure(token + " switch", [switches[mode], switches[mode + 2]], [panel, "#ffffff"], 3)
        stops = [
            colors(theme.split('replace("@progress' + key + '"')[1].split(")")[0])[mode]
            for key in ("Start", "End")
        ]
        measure(token + " progress", ramp(*stops), [line], 3)
    arrow = colors((root.parents[2] / "resources/symbols/down.svg").read_text())
    measure(token + " drop-down", arrow, [raised], 3)
    cards = colors(theme.split("CardColors " + token + "Cards = {")[1].split("};")[0])
    silver, _, orange_wash, _, green, _, stat_label, orange = cards
    for key, wash, number in (
        ("silver", silver, text), ("orange", orange_wash, orange), ("green", green, good)
    ):
        measure(token + " " + key + " card", [stat_label, number], ramp(wash, panel))
ink = colors(theme.split("QString managerInk()")[1].split("}")[0])[1]
for kind in ("manager", "manager:hover", "manager:pressed"):
    stops = colors(theme.split("QPushButton#" + kind + " {")[1].split(";")[0])
    assert len(stops) >= 2
    for a, b in zip(stops, stops[1:]):
        measure(kind, [ink], ramp(a, b))
for kind in ("primary", "primary:hover"):
    stops = colors(theme.split("QPushButton#" + kind + " {")[1].split(";")[0])
    measure(kind, ramp(*stops), ["#ffffff"])
measure(
    "checkmark and selected text",
    ["#ffffff"],
    [
        colors(theme.split("QCheckBox::indicator:checked")[1])[0],
        colors(theme.split("selection-background-color:")[1])[0],
    ],
)
