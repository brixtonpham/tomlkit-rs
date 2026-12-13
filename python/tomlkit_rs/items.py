"""Live MutableMapping / MutableSequence views backed by Rust toml_edit::DocumentMut."""

from __future__ import annotations

from collections.abc import Iterator, Mapping, MutableMapping, MutableSequence, Sequence
from typing import Any

from tomlkit_rs import _core
from tomlkit_rs.exceptions import ConvertError, KeyAlreadyPresent, NonExistentKey


def _validate_comment_str(text: str) -> None:
    for ch in text:
        code = ord(ch)
        if ch in ("\n", "\r") or (code < 0x20 and ch != "\t") or code == 0x7F:
            raise ConvertError(f"Invalid character {ch!r} in TOML comment")


class _Trivia:
    """Base class for comment / whitespace / newline trivia items."""

    def __init__(self, text: str) -> None:
        self._text = text

    def as_string(self) -> str:
        return self._text

    def __str__(self) -> str:
        return self._text

    def __repr__(self) -> str:
        return f"{type(self).__name__}({self._text!r})"

    def __eq__(self, other: object) -> bool:
        if isinstance(other, _Trivia):
            return self._text == other._text
        return NotImplemented


class Comment(_Trivia):
    """A TOML comment line (``# ...``)."""

    def __init__(self, text: str) -> None:
        if not isinstance(text, str):
            raise ConvertError("Comment text must be a str")
        _validate_comment_str(text)
        body = text.lstrip("#")
        if body and not body.startswith(" "):
            body = " " + body
        super().__init__(f"#{body}\n")


class Whitespace(_Trivia):
    """Raw whitespace trivia."""

    def __init__(self, text: str) -> None:
        if not isinstance(text, str) or any(ch not in (" ", "\t", "\r", "\n") for ch in text):
            raise ConvertError("Whitespace trivia may only contain spaces, tabs, or newlines")
        super().__init__(text)


class Newline(_Trivia):
    """A newline trivia item."""

    def __init__(self) -> None:
        super().__init__("\n")


class Key:
    """A TOML key wrapper (empty string ``""`` is a valid TOML quoted key)."""

    def __init__(self, name: str) -> None:
        if not isinstance(name, str):
            raise TypeError("TOML key must be a string")
        self._name = name

    @property
    def key(self) -> str:
        return self._name

    def as_string(self) -> str:
        return self._name

    def __str__(self) -> str:
        return self._name

    def __repr__(self) -> str:
        return f"Key({self._name!r})"

    def __eq__(self, other: object) -> bool:
        if isinstance(other, Key):
            return self._name == other._name
        if isinstance(other, str):
            return self._name == other
        return NotImplemented

    def __hash__(self) -> int:
        return hash(self._name)


def _normalize_key(k: Any) -> str:
    if isinstance(k, Key):
        return k.key
    if isinstance(k, str):
        return k
    if isinstance(k, Sequence) and not isinstance(k, (bytes, bytearray)):
        raise TypeError("Compound key tuples must be indexed step-by-step")
    raise TypeError(f"TOML keys must be str or Key, got {type(k).__name__}")


def _raise_non_existent(exc: KeyError, fallback: Any) -> None:
    key_name = exc.args[0] if exc.args else fallback
    raise NonExistentKey(key_name) from None


def _wrap_child(doc: _core.Document, path: tuple[Any, ...]) -> Any:
    try:
        kind, value = doc.get_child(path)
    except KeyError as exc:
        _raise_non_existent(exc, path[-1] if path else "")
    if kind == "value":
        return value
    if kind == "table":
        return Table(doc, path)
    if kind == "inline_table":
        return InlineTable(doc, path)
    if kind == "array":
        return Array(doc, path)
    if kind == "aot":
        return AoT(doc, path)
    return value


class _NodeView:
    """Shared base for live views pointing into a Rust ``_core.Document``."""

    __slots__ = ("_doc", "_path")

    def __init__(self, doc: _core.Document, path: tuple[Any, ...] = ()) -> None:
        self._doc = doc
        self._path = path

    def as_string(self) -> str:
        try:
            return self._doc.as_string(self._path)
        except KeyError as exc:
            _raise_non_existent(exc, self._path[-1] if self._path else "")

    def unwrap(self) -> Any:
        try:
            return self._doc.unwrap(self._path)
        except KeyError as exc:
            _raise_non_existent(exc, self._path[-1] if self._path else "")

    @property
    def value(self) -> Any:
        return self.unwrap()

    def comment(self, text: str) -> Any:
        try:
            self._doc.set_inline_comment(self._path, text)
        except _core.CoreConvertError as exc:
            raise ConvertError(str(exc)) from None
        except KeyError as exc:
            _raise_non_existent(exc, self._path[-1] if self._path else "")
        return self

    def __copy__(self) -> Any:
        return type(self)(self._doc.clone_doc(), self._path)

    def __deepcopy__(self, memo: dict[int, Any]) -> Any:
        if id(self) in memo:
            return memo[id(self)]
        cloned = type(self)(self._doc.clone_doc(), self._path)
        memo[id(self)] = cloned
        return cloned

    def copy(self) -> Any:
        return self.__copy__()


class Item(_NodeView):
    """Wrapper for a standalone TOML scalar or formatted item (e.g. ``string(..., literal=True)``)."""

    def __repr__(self) -> str:
        return repr(self.unwrap())

    def __str__(self) -> str:
        return str(self.unwrap())

    def __eq__(self, other: object) -> bool:
        if isinstance(other, _NodeView):
            return self.unwrap() == other.unwrap()
        return self.unwrap() == other


class _TableBase(_NodeView, MutableMapping[str, Any]):
    """Common MutableMapping behavior for TOMLDocument, Table, and InlineTable."""

    def __getitem__(self, key: Any) -> Any:
        k = _normalize_key(key)
        return _wrap_child(self._doc, (*self._path, k))

    def __setitem__(self, key: Any, value: Any) -> None:
        k = _normalize_key(key)
        try:
            self._doc.set_key(self._path, k, value)
        except _core.CoreConvertError as exc:
            raise ConvertError(str(exc)) from None
        except KeyError as exc:
            _raise_non_existent(exc, k)

    def __delitem__(self, key: Any) -> None:
        k = _normalize_key(key)
        try:
            self._doc.del_key(self._path, k)
        except KeyError as exc:
            _raise_non_existent(exc, k)

    def __iter__(self) -> Iterator[str]:
        try:
            return iter(self._doc.keys(self._path))
        except KeyError as exc:
            _raise_non_existent(exc, self._path[-1] if self._path else "")

    def __len__(self) -> int:
        try:
            return self._doc.len(self._path)
        except KeyError as exc:
            _raise_non_existent(exc, self._path[-1] if self._path else "")

    def __contains__(self, key: object) -> bool:
        if isinstance(key, Key):
            key = key.key
        if not isinstance(key, str):
            return False
        try:
            return self._doc.contains_key(self._path, key)
        except KeyError:
            return False

    def clear(self) -> None:
        try:
            self._doc.clear(self._path)
        except KeyError as exc:
            _raise_non_existent(exc, self._path[-1] if self._path else "")

    def add(self, key_or_item: Any, item: Any = None) -> Any:
        """Add trivia (comment/nl/ws) or a key-value pair to this table/document."""
        if item is None and isinstance(key_or_item, _Trivia):
            try:
                self._doc.add_trivia(self._path, key_or_item.as_string())
            except _core.CoreConvertError as exc:
                raise ConvertError(str(exc)) from None
            except KeyError as exc:
                _raise_non_existent(exc, self._path[-1] if self._path else "")
            return self
        k = _normalize_key(key_or_item)
        if k in self:
            raise KeyAlreadyPresent(k)
        self[k] = item
        return self

    def append(self, key: Any, value: Any) -> Any:
        return self.add(key, value)

    def remove(self, key: Any) -> Any:
        del self[key]
        return self

    def __or__(self, other: object) -> dict[str, Any]:
        if isinstance(other, Mapping):
            merged = dict(self.unwrap())
            merged.update(other.unwrap() if isinstance(other, _NodeView) else other)
            return merged
        return NotImplemented

    def __ror__(self, other: object) -> dict[str, Any]:
        if isinstance(other, Mapping):
            merged = dict(other.unwrap() if isinstance(other, _NodeView) else other)
            merged.update(self.unwrap())
            return merged
        return NotImplemented

    def __ior__(self, other: Mapping[str, Any]) -> Any:
        self.update(other)
        return self

    def __eq__(self, other: object) -> bool:
        if isinstance(other, _NodeView):
            return self.unwrap() == other.unwrap()
        if isinstance(other, Mapping):
            return self.unwrap() == dict(other)
        return NotImplemented

    def __repr__(self) -> str:
        return repr(self.unwrap())


class TOMLDocument(_TableBase):
    """Top-level TOML document with style, comment, and order preservation."""

    def __init__(self, doc: _core.Document | None = None) -> None:
        super().__init__(doc if doc is not None else _core.Document.new_empty(), ())

    def __str__(self) -> str:
        return self.as_string()

    def __copy__(self) -> TOMLDocument:
        return TOMLDocument(self._doc.clone_doc())

    def __deepcopy__(self, memo: dict[int, Any]) -> TOMLDocument:
        if id(self) in memo:
            return memo[id(self)]
        cloned = TOMLDocument(self._doc.clone_doc())
        memo[id(self)] = cloned
        return cloned


class Table(_TableBase):
    """A standard TOML ``[table]`` section view."""

    def __init__(
        self,
        doc: _core.Document | None = None,
        path: tuple[Any, ...] = (),
        *,
        is_super_table: bool = False,
    ) -> None:
        if doc is None:
            doc = _core.Document.new_table(is_super_table)
            path = ()
        super().__init__(doc, path)

    def super_table(self, flag: bool = True) -> Table:
        self._doc.set_super_table(self._path, flag)
        return self

    def is_super_table(self) -> bool:
        return self._doc.is_super_table(self._path)


class InlineTable(_TableBase):
    """A TOML inline table ``{ k = v }`` view."""

    def __init__(
        self,
        doc: _core.Document | None = None,
        path: tuple[Any, ...] | None = None,
    ) -> None:
        if doc is None:
            doc = _core.Document.new_inline_table()
            path = ("_",)
        super().__init__(doc, () if path is None else path)


class _SequenceBase(_NodeView, MutableSequence[Any]):
    """Common MutableSequence behavior for Array and AoT."""

    def __len__(self) -> int:
        try:
            return self._doc.len(self._path)
        except KeyError as exc:
            _raise_non_existent(exc, self._path[-1] if self._path else "")

    def __getitem__(self, index: Any) -> Any:
        if isinstance(index, slice):
            length = len(self)
            return [_wrap_child(self._doc, (*self._path, i)) for i in range(*index.indices(length))]
        if not isinstance(index, int) or isinstance(index, bool):
            raise TypeError(
                f"Sequence indices must be integers or slices, not {type(index).__name__}"
            )
        length = len(self)
        resolved = index + length if index < 0 else index
        if resolved < 0 or resolved >= length:
            raise IndexError(f"Index {index} out of range")
        return _wrap_child(self._doc, (*self._path, resolved))

    def __setitem__(self, index: Any, value: Any) -> None:
        if isinstance(index, slice):
            length = len(self)
            start, stop, step = index.indices(length)
            indices = list(range(start, stop, step))
            extended = index.step not in (None, 1)
            values = list(value)
            if extended and len(values) != len(indices):
                raise ValueError(
                    f"attempt to assign sequence of size {len(values)} "
                    f"to extended slice of size {len(indices)}"
                )
            insert_at = indices[0] if indices else start
            try:
                self._doc.seq_set_slice(self._path, indices, insert_at, extended, values)
            except _core.CoreConvertError as exc:
                raise ConvertError(str(exc)) from None
            return
        if not isinstance(index, int) or isinstance(index, bool):
            raise TypeError(
                f"Sequence indices must be integers or slices, not {type(index).__name__}"
            )
        try:
            self._doc.seq_set(self._path, index, value)
        except _core.CoreConvertError as exc:
            raise ConvertError(str(exc)) from None

    def __delitem__(self, index: Any) -> None:
        if isinstance(index, slice):
            length = len(self)
            indices = sorted(range(*index.indices(length)), reverse=True)
            for i in indices:
                self._doc.seq_del(self._path, i)
            return
        if not isinstance(index, int) or isinstance(index, bool):
            raise TypeError(
                f"Sequence indices must be integers or slices, not {type(index).__name__}"
            )
        self._doc.seq_del(self._path, index)

    def insert(self, index: int, value: Any) -> None:
        try:
            self._doc.seq_insert(self._path, index, value)
        except _core.CoreConvertError as exc:
            raise ConvertError(str(exc)) from None

    def append(self, value: Any) -> None:
        try:
            self._doc.seq_push(self._path, value)
        except _core.CoreConvertError as exc:
            raise ConvertError(str(exc)) from None

    def clear(self) -> None:
        self._doc.clear(self._path)

    def __add__(self, other: object) -> list[Any]:
        if isinstance(other, _SequenceBase):
            return list(self.unwrap()) + list(other.unwrap())
        if isinstance(other, list):
            return list(self.unwrap()) + other
        return NotImplemented

    def __radd__(self, other: object) -> list[Any]:
        if isinstance(other, list):
            return other + list(self.unwrap())
        return NotImplemented

    def __mul__(self, n: int) -> list[Any]:
        return list(self.unwrap()) * n

    def __rmul__(self, n: int) -> list[Any]:
        return n * list(self.unwrap())

    def __eq__(self, other: object) -> bool:
        if isinstance(other, _NodeView):
            return self.unwrap() == other.unwrap()
        if isinstance(other, list):
            return self.unwrap() == other
        return NotImplemented

    def __repr__(self) -> str:
        return repr(self.unwrap())


class Array(_SequenceBase):
    """A TOML array ``[...]`` view."""

    def __init__(
        self,
        doc: _core.Document | None = None,
        path: tuple[Any, ...] | None = None,
    ) -> None:
        if doc is None:
            doc = _core.Document.new_array()
            path = ("_",)
        super().__init__(doc, () if path is None else path)

    def multiline(self, multiline: bool) -> Array:
        self._doc.array_multiline(self._path, multiline)
        return self

    def add_line(
        self,
        *items: Any,
        indent: str = "    ",
        comment: str = "",
        add_comma: bool = True,
    ) -> Array:
        _ = (indent, add_comma)
        if comment:
            _validate_comment_str(comment)
        for elem in items:
            self.append(elem)
        if comment:
            try:
                self._doc.add_trivia(self._path, f" # {comment}\n")
            except _core.CoreConvertError as exc:
                raise ConvertError(str(exc)) from None
        return self


class AoT(_SequenceBase):
    """A TOML array of tables ``[[...]]`` view."""

    def __init__(
        self,
        doc: _core.Document | None = None,
        path: tuple[Any, ...] | None = None,
    ) -> None:
        if doc is None:
            doc = _core.Document.new_aot()
            path = ("_",)
        super().__init__(doc, () if path is None else path)


__all__ = [
    "AoT",
    "Array",
    "Comment",
    "InlineTable",
    "Item",
    "Key",
    "Newline",
    "TOMLDocument",
    "Table",
    "Whitespace",
]
