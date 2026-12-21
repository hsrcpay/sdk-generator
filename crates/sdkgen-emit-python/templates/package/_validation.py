{{ header }}
"""Checks arguments against the API contract before anything is sent.

Types are written as lists: `["string"]`, `["integer"]`, `["number"]`, `["boolean"]`, `["any"]`, `["literal", v]`,
`["array", T]`, `["map", T]`, `["model", name]`, `["enum", [values]]`, `["union", [T, ...]]`.
"""

from __future__ import annotations

import re
from typing import Any, Dict, List, Mapping

from ._errors import ValidationError
from ._schemas import MODELS


def validate(model: str, value: Mapping[str, Any], label: str) -> None:
    """Raises `ValidationError` listing every problem of `value` as an instance of `model`."""
    issues: List[str] = []
    _model(model, value, "", issues)
    if issues:
        raise ValidationError(label, issues)


def check(spec: List[Any], value: Any, label: str) -> None:
    """Raises `ValidationError` when `value` is not of the type `spec`."""
    issues: List[str] = []
    _type(spec, value, "", issues)
    if issues:
        raise ValidationError(label, issues)


def _at(path: str) -> str:
    return path or "(root)"


def _model(name: str, value: Any, path: str, issues: List[str]) -> None:
    schema: Dict[str, Any] = MODELS[name]
    if not isinstance(value, Mapping):
        issues.append(f"{_at(path)}: expected an object")
        return
    fields: Dict[str, Any] = schema["fields"]
    for key, field in fields.items():
        here = f"{path}.{key}" if path else key
        if key not in value:
            if field.get("required"):
                issues.append(f"{here}: required")
            continue
        item = value[key]
        if item is None:
            if not field.get("nullable"):
                issues.append(f"{here}: must not be null")
            continue
        _type(field["type"], item, here, issues)
        _constraints(field, item, here, issues)
    if not schema.get("open"):
        for key in value:
            if key not in fields:
                here = f"{path}.{key}" if path else key
                issues.append(f"{here}: unknown field")


def _type(spec: List[Any], value: Any, path: str, issues: List[str]) -> None:
    kind = spec[0]
    if kind == "any":
        return
    if kind == "string":
        if not isinstance(value, str):
            issues.append(f"{_at(path)}: expected a string")
    elif kind == "integer":
        if isinstance(value, bool) or not isinstance(value, int):
            issues.append(f"{_at(path)}: expected an integer")
    elif kind == "number":
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            issues.append(f"{_at(path)}: expected a number")
    elif kind == "boolean":
        if not isinstance(value, bool):
            issues.append(f"{_at(path)}: expected a boolean")
    elif kind == "literal":
        if value != spec[1]:
            issues.append(f"{_at(path)}: expected {spec[1]!r}")
    elif kind == "enum":
        if value not in spec[1]:
            issues.append(f"{_at(path)}: expected one of {', '.join(map(str, spec[1]))}")
    elif kind == "array":
        if not isinstance(value, (list, tuple)):
            issues.append(f"{_at(path)}: expected a list")
            return
        for index, item in enumerate(value):
            _type(spec[1], item, f"{path}[{index}]", issues)
    elif kind == "map":
        if not isinstance(value, Mapping):
            issues.append(f"{_at(path)}: expected an object")
            return
        for key, item in value.items():
            _type(spec[1], item, f"{path}.{key}" if path else str(key), issues)
    elif kind == "model":
        _model(spec[1], value, path, issues)
    elif kind == "union":
        for variant in spec[1]:
            attempt: List[str] = []
            _type(variant, value, path, attempt)
            if not attempt:
                return
        issues.append(f"{_at(path)}: matches none of the accepted shapes")


def _constraints(field: Mapping[str, Any], value: Any, path: str, issues: List[str]) -> None:
    if isinstance(value, str):
        if "min_length" in field and len(value) < field["min_length"]:
            issues.append(f"{path}: must have at least {field['min_length']} characters")
        if "max_length" in field and len(value) > field["max_length"]:
            issues.append(f"{path}: must have at most {field['max_length']} characters")
        if "pattern" in field:
            try:
                if re.search(field["pattern"], value) is None:
                    issues.append(f"{path}: must match {field['pattern']}")
            except re.error:
                pass
    elif isinstance(value, (int, float)) and not isinstance(value, bool):
        if "minimum" in field:
            low = field["minimum"]
            if value < low or (field.get("exclusive_minimum") and value == low):
                word = "greater than" if field.get("exclusive_minimum") else "at least"
                issues.append(f"{path}: must be {word} {low}")
        if "maximum" in field and value > field["maximum"]:
            issues.append(f"{path}: must be at most {field['maximum']}")
    elif isinstance(value, (list, tuple)):
        if "min_items" in field and len(value) < field["min_items"]:
            issues.append(f"{path}: must have at least {field['min_items']} items")
        if "max_items" in field and len(value) > field["max_items"]:
            issues.append(f"{path}: must have at most {field['max_items']} items")
