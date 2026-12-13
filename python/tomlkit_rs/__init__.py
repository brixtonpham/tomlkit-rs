"""Fast, style-preserving Rust drop-in replacement for ``tomlkit``."""

from __future__ import annotations

import datetime as _dt
from collections.abc import Mapping
from typing import IO, Any

from tomlkit_rs import _core, exceptions, items
from tomlkit_rs._patch import is_patched, patch, unpatch
from tomlkit_rs.exceptions import (
    ConvertError,
    KeyAlreadyPresent,
    NonExistentKey,
    ParseError,
    TOMLKitError,
)
from tomlkit_rs.items import (
    AoT,
    Array,
    Comment,
    InlineTable,
    Item,
    Key,
    Newline,
    Table,
    TOMLDocument,
    Whitespace,
)

__version__ = "0.1.0"

_I64_MIN = -(1 << 63)
_I64_MAX = (1 << 63) - 1


def _parse_single_value(raw: str) -> Any:
    try:
        doc = _core.parse_value(raw)
    except _core.CoreParseError as exc:
        raise ParseError(str(exc)) from None
    return items._wrap_child(doc, ("_",))


def parse(string: str | bytes) -> TOMLDocument:
    """Parse a TOML string or UTF-8 bytes into a style-preserving ``TOMLDocument``."""
    try:
        return TOMLDocument(_core.parse(string))
    except _core.CoreParseError as exc:
        raise ParseError(str(exc)) from None


def loads(string: str | bytes) -> TOMLDocument:
    """Alias for :func:`parse`."""
    return parse(string)


def load(fp: IO[str] | IO[bytes]) -> TOMLDocument:
    """Parse a TOML document from a file-like object."""
    return parse(fp.read())


def loads_unwrap(string: str | bytes) -> dict[str, Any]:
    """Parse TOML directly into plain Python ``dict``/``list``/primitives in Rust."""
    try:
        return _core.loads_unwrap(string)
    except _core.CoreParseError as exc:
        raise ParseError(str(exc)) from None


def dumps(data: Mapping[str, Any], sort_keys: bool = False) -> str:
    """Serialize a ``TOMLDocument``, ``Table``, or Python mapping to a TOML string."""
    try:
        return _core.dumps(data, sort_keys=sort_keys)
    except _core.CoreConvertError as exc:
        raise ConvertError(str(exc)) from None


def dump(data: Mapping[str, Any], fp: IO[str], sort_keys: bool = False) -> None:
    """Serialize ``data`` as TOML and write it to ``fp``."""
    fp.write(dumps(data, sort_keys=sort_keys))


def unwrap(obj: Any) -> Any:
    """Convert a ``TOMLDocument`` / view into plain Python types, or return ``obj`` unchanged."""
    if hasattr(obj, "unwrap") and callable(obj.unwrap):
        return obj.unwrap()
    return obj


def document() -> TOMLDocument:
    """Create a new empty ``TOMLDocument``."""
    return TOMLDocument()


def table(is_super_table: bool = False) -> Table:
    """Create a new empty ``Table``."""
    return Table(is_super_table=is_super_table)


def inline_table() -> InlineTable:
    """Create a new empty ``InlineTable``."""
    return InlineTable()


def array(raw: str = "[]") -> Array:
    """Create a new ``Array`` (optionally parsed from a TOML array literal)."""
    if raw == "[]":
        return Array()
    val = _parse_single_value(raw)
    if not isinstance(val, Array):
        raise ParseError("Expected a TOML array literal")
    return val


def aot() -> AoT:
    """Create a new empty ``AoT`` (array of tables)."""
    return AoT()


def comment(text: str) -> Comment:
    """Create a comment trivia item."""
    return Comment(text)


def nl() -> Newline:
    """Create a newline trivia item."""
    return Newline()


def ws(text: str) -> Whitespace:
    """Create a whitespace trivia item."""
    return Whitespace(text)


def key(k: str) -> Key:
    """Create a TOML key wrapper."""
    return Key(k)


def string(
    raw: str, *, literal: bool = False, multiline: bool = False, escape: bool = True
) -> Item:
    """Create a formatted TOML string item."""
    _ = escape
    return Item(_core.Document.new_string(raw, literal=literal, multiline=multiline), ("_",))


def integer(raw: str | int) -> int:
    """Create a TOML integer value (supports decimal, 0x, 0o, 0b, and underscores)."""
    if isinstance(raw, bool):
        raise ParseError(f"Invalid TOML integer: {raw!r}")
    if isinstance(raw, int):
        if raw < _I64_MIN or raw > _I64_MAX:
            raise ConvertError("Integer out of 64-bit signed TOML range")
        return raw
    if not isinstance(raw, str):
        raise ParseError(f"Invalid TOML integer: {raw!r}")
    val = _parse_single_value(raw)
    if not isinstance(val, int) or isinstance(val, bool):
        raise ParseError(f"Invalid TOML integer: {raw!r}")
    return val


def float_(raw: str | float) -> float:
    """Create a TOML float value."""
    if isinstance(raw, bool):
        raise ParseError(f"Invalid TOML float: {raw!r}")
    if isinstance(raw, (int, float)):
        return float(raw)
    if not isinstance(raw, str):
        raise ParseError(f"Invalid TOML float: {raw!r}")
    val = _parse_single_value(raw)
    if not isinstance(val, float):
        raise ParseError(f"Invalid TOML float: {raw!r}")
    return val


def boolean(raw: str | bool) -> bool:
    """Create a TOML boolean value."""
    if isinstance(raw, bool):
        return raw
    if raw == "true":
        return True
    if raw == "false":
        return False
    raise ParseError(f"Invalid TOML boolean: {raw!r}")


def date(raw: str) -> _dt.date:
    """Parse an ISO-8601 TOML local date."""
    val = _parse_single_value(raw)
    if not isinstance(val, _dt.date) or isinstance(val, _dt.datetime):
        raise ParseError(f"Invalid TOML date: {raw!r}")
    return val


def time(raw: str) -> _dt.time:
    """Parse an ISO-8601 TOML local time."""
    val = _parse_single_value(raw)
    if not isinstance(val, _dt.time):
        raise ParseError(f"Invalid TOML time: {raw!r}")
    return val


def datetime(raw: str) -> _dt.datetime:
    """Parse an ISO-8601 TOML datetime."""
    val = _parse_single_value(raw)
    if not isinstance(val, _dt.datetime):
        raise ParseError(f"Invalid TOML datetime: {raw!r}")
    return val


def value(raw: str) -> Any:
    """Parse a standalone TOML value literal."""
    return _parse_single_value(raw)


def item(val: Any, _parent: Any = None, _sort_keys: bool = False) -> Any:
    """Convert a Python object into a TOML item or view."""
    _ = _parent
    if isinstance(val, (TOMLDocument, Table, InlineTable, Array, AoT, Item)):
        return val
    try:
        doc = _core.Document.new_value(val)
    except _core.CoreConvertError as exc:
        raise ConvertError(str(exc)) from None
    kind, _primitive = doc.get_child(("_",))
    if kind == "table":
        if _sort_keys:
            doc.sort_keys(("_",))
        return Table(doc, ("_",))
    if kind == "inline_table":
        return InlineTable(doc, ("_",))
    if kind == "array":
        return Array(doc, ("_",))
    if kind == "aot":
        return AoT(doc, ("_",))
    return Item(doc, ("_",))


__all__ = [
    "AoT",
    "Array",
    "Comment",
    "ConvertError",
    "InlineTable",
    "Item",
    "Key",
    "KeyAlreadyPresent",
    "Newline",
    "NonExistentKey",
    "ParseError",
    "TOMLDocument",
    "TOMLKitError",
    "Table",
    "Whitespace",
    "__version__",
    "aot",
    "array",
    "boolean",
    "comment",
    "date",
    "datetime",
    "document",
    "dump",
    "dumps",
    "exceptions",
    "float_",
    "inline_table",
    "integer",
    "is_patched",
    "item",
    "items",
    "key",
    "load",
    "loads",
    "loads_unwrap",
    "nl",
    "parse",
    "patch",
    "string",
    "table",
    "time",
    "unpatch",
    "unwrap",
    "value",
    "ws",
]
