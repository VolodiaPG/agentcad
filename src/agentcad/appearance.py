"""The colors and materials that a script gives its parts.

This module needs no OpenCascade, so the script runner can check the values too.
"""

import numbers


_NAMED_COLORS = {
    "red": (1.0, 0.0, 0.0),
    "green": (0.0, 0.50, 0.0),
    "blue": (0.0, 0.0, 1.0),
    "yellow": (1.0, 1.0, 0.0),
    "orange": (1.0, 0.55, 0.0),
    "purple": (0.50, 0.0, 0.50),
    "gray": (0.50, 0.50, 0.50),
    "grey": (0.50, 0.50, 0.50),
    "white": (1.0, 1.0, 1.0),
    "black": (0.0, 0.0, 0.0),
    "brown": (0.55, 0.27, 0.07),
    "pink": (1.0, 0.41, 0.71),
    "teal": (0.0, 0.50, 0.50),
    "gold": (1.0, 0.84, 0.0),
    "silver": (0.75, 0.75, 0.75),
    "cyan": (0.0, 1.0, 1.0),
    # Common agent/CSS names used in examples and friction runs.
    "steelblue": (0.27, 0.51, 0.71),
    "coral": (1.0, 0.50, 0.31),
    "forestgreen": (0.13, 0.55, 0.13),
}


def _parse_color(value):
    if value is None:
        return None
    if isinstance(value, str):
        raw = value.strip().lower()
        if raw in _NAMED_COLORS:
            return _NAMED_COLORS[raw]
        if raw.startswith("#") and len(raw) == 7:
            try:
                return tuple(int(raw[i:i + 2], 16) / 255.0 for i in (1, 3, 5))
            except ValueError:
                return None
    if isinstance(value, (list, tuple)) and len(value) == 3:
        try:
            rgb = tuple(float(c) for c in value)
        except (TypeError, ValueError):
            return None
        if all(0.0 <= c <= 1.0 for c in rgb):
            return rgb
    return None


MATERIAL_KEYS = ("metalness", "roughness", "opacity", "emissive")


def material_options(options):
    """The material keys of show_object's options, checked when the script shows the part."""
    options = options or {}
    result = {}
    for key in MATERIAL_KEYS:
        value = options.get(key)
        if value is None:
            continue
        if key == "emissive":
            if _parse_color(value) is None:
                raise ValueError(
                    f"emissive must be a color name, '#RRGGBB' or three numbers from 0 to 1, got {value!r}"
                )
        else:
            if isinstance(value, bool) or not isinstance(value, numbers.Real) or not 0 <= value <= 1:
                raise ValueError(f"{key} must be a number from 0 to 1, got {value!r}")
            value = float(value)
        result[key] = value
    return result
