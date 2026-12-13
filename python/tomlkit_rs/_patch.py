"""Optional runtime monkey-patching of upstream ``tomlkit``."""

from __future__ import annotations

import threading
from typing import Any

_LOCK = threading.Lock()
_MISSING = object()
_ORIGINALS: dict[tuple[Any, str], Any] = {}
_PATCHED = False

_PATCH_ATTRS = (
    "TOMLDocument",
    "aot",
    "array",
    "boolean",
    "comment",
    "date",
    "datetime",
    "document",
    "dump",
    "dumps",
    "float_",
    "inline_table",
    "integer",
    "item",
    "key",
    "load",
    "loads",
    "nl",
    "parse",
    "string",
    "table",
    "time",
    "value",
    "ws",
)

_TOML_FILE_ATTRS = ("loads", "parse", "dumps")


def _patch_module(target: Any, source: Any, attrs: tuple[str, ...], *, only_existing: bool = False) -> None:
    for name in attrs:
        if only_existing and not hasattr(target, name):
            continue
        _ORIGINALS[(target, name)] = getattr(target, name, _MISSING)
        setattr(target, name, getattr(source, name))


def patch() -> None:
    """Replace upstream ``tomlkit`` entry points with ``tomlkit_rs`` equivalents."""
    global _PATCHED
    with _LOCK:
        if _PATCHED:
            return
        import tomlkit as _upstream  # type: ignore[import-not-found]

        import tomlkit_rs as _rs

        _ORIGINALS.clear()
        _patch_module(_upstream, _rs, _PATCH_ATTRS)
        try:
            import tomlkit.api as _upstream_api  # type: ignore[import-not-found]

            _patch_module(_upstream_api, _rs, _PATCH_ATTRS)
        except ImportError:  # pragma: no cover
            pass
        try:
            import tomlkit.toml_file as _upstream_tf  # type: ignore[import-not-found]

            _patch_module(_upstream_tf, _rs, _TOML_FILE_ATTRS, only_existing=True)
        except ImportError:  # pragma: no cover
            pass
        _PATCHED = True


def unpatch() -> None:
    """Restore upstream ``tomlkit`` entry points previously replaced by ``patch()``."""
    global _PATCHED
    with _LOCK:
        if not _PATCHED:
            return
        for (target, name), original in _ORIGINALS.items():
            if original is _MISSING:
                if hasattr(target, name):
                    delattr(target, name)
            else:
                setattr(target, name, original)
        _ORIGINALS.clear()
        _PATCHED = False


def is_patched() -> bool:
    """Return True if upstream ``tomlkit`` is currently patched."""
    with _LOCK:
        return _PATCHED
