"""Exceptions for tomlkit-rs.

When upstream ``tomlkit`` is installed, exception classes subclass the
corresponding ``tomlkit.exceptions`` types so ``except tomlkit.exceptions.ParseError``
and ``except tomlkit.exceptions.TOMLKitError`` catch errors raised by ``tomlkit_rs``
(including under ``tomlkit_rs.patch()``).
"""

from __future__ import annotations

try:
    import tomlkit.exceptions as _upstream_exc  # type: ignore[import-not-found]
except ImportError:  # pragma: no cover
    _upstream_exc = None


if _upstream_exc is not None:

    class TOMLKitError(_upstream_exc.TOMLKitError):
        """Base exception for tomlkit-rs errors."""

    class ParseError(_upstream_exc.ParseError, TOMLKitError):
        """Raised when TOML input cannot be parsed."""

        def __init__(self, message: str, line: int = 0, col: int = 0) -> None:
            ValueError.__init__(self, message)
            self._line = line
            self._col = col

        @property
        def line(self) -> int:
            return self._line

        @property
        def col(self) -> int:
            return self._col

    class NonExistentKey(_upstream_exc.NonExistentKey, TOMLKitError):
        """Raised when a requested key does not exist in a table."""

        def __init__(self, key: object) -> None:
            KeyError.__init__(self, f'Key "{key}" does not exist.')

    class KeyAlreadyPresent(_upstream_exc.KeyAlreadyPresent, TOMLKitError):
        """Raised when inserting a key that already exists."""

        def __init__(self, key: object) -> None:
            Exception.__init__(self, f'Key "{key}" already exists.')

    class ConvertError(_upstream_exc.ConvertError, TOMLKitError):
        """Raised when a Python value cannot be converted to TOML."""

else:

    class TOMLKitError(Exception):  # type: ignore[no-redef]
        """Base exception for tomlkit-rs errors."""

    class ParseError(ValueError, TOMLKitError):  # type: ignore[no-redef]
        """Raised when TOML input cannot be parsed."""

        def __init__(self, message: str, line: int = 0, col: int = 0) -> None:
            super().__init__(message)
            self._line = line
            self._col = col

        @property
        def line(self) -> int:
            return self._line

        @property
        def col(self) -> int:
            return self._col

    class NonExistentKey(KeyError, TOMLKitError):  # type: ignore[no-redef]
        """Raised when a requested key does not exist in a table."""

        def __init__(self, key: object) -> None:
            super().__init__(f'Key "{key}" does not exist.')

    class KeyAlreadyPresent(TOMLKitError):  # type: ignore[no-redef]
        """Raised when inserting a key that already exists."""

        def __init__(self, key: object) -> None:
            super().__init__(f'Key "{key}" already exists.')

    class ConvertError(TypeError, ValueError, TOMLKitError):  # type: ignore[no-redef]
        """Raised when a Python value cannot be converted to TOML."""


__all__ = [
    "ConvertError",
    "KeyAlreadyPresent",
    "NonExistentKey",
    "ParseError",
    "TOMLKitError",
]
