# tomlkit-rs

[![PyPI version](https://img.shields.io/pypi/v/tomlkit-rs.svg)](https://pypi.org/project/tomlkit-rs/)
[![PyPI downloads/month](https://img.shields.io/pypi/dm/tomlkit-rs.svg)](https://pypistats.org/packages/tomlkit-rs)
[![Total downloads](https://static.pepy.tech/badge/tomlkit-rs)](https://pepy.tech/projects/tomlkit-rs)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](https://github.com/brixtonpham/tomlkit-rs/blob/main/LICENSE)

Fast, style-preserving Rust drop-in replacement for Python's [`tomlkit`](https://github.com/python-poetry/tomlkit), backed by Cargo's [`toml_edit`](https://docs.rs/toml_edit) crate and PyO3 (`abi3-py39`, `#![forbid(unsafe_code)]`).

## Benchmarks

Measured on Apple Silicon (`Darwin arm64`, Python 3.12.13, `tomlkit 0.15.3` vs `tomlkit-rs 0.1.0`, `tracemalloc` OFF, median of timed runs via [`demos/bench_tomlkit.py`](demos/bench_tomlkit.py)):

| Workload | Size | `tomlkit` (ms) | `tomlkit-rs` (ms) | Speedup |
|---|---:|---:|---:|---:|
| `pyproject.toml`: parse | 0.8 KB | 0.452 | 0.010 | **46.4x** |
| `pyproject.toml`: parse + edit + dumps | 0.8 KB | 0.516 | 0.014 | **36.5x** |
| `pyproject.toml`: parse + unwrap | 0.8 KB | 0.481 | 0.011 | **43.7x** |
| `poetry.lock` (600 pkgs): parse | 252 KB | 99.190 | 2.126 | **46.7x** |
| `poetry.lock` (600 pkgs): parse + edit + dumps | 252 KB | 107.472 | 2.647 | **40.6x** |
| `poetry.lock` (600 pkgs): parse + unwrap | 252 KB | 98.800 | 2.593 | **38.1x** |
| `poetry.lock` (3000 pkgs): parse | 1.23 MB | 529.922 | 11.125 | **47.6x** |
| `poetry.lock` (3000 pkgs): parse + edit + dumps | 1.23 MB | 594.284 | 13.478 | **44.1x** |

## Features

- **Style, comment, whitespace, and key-order preservation** across parse -> mutate -> serialize round-trips.
- **Drop-in `tomlkit` API**: `parse`, `loads`, `load`, `dumps`, `dump`, `unwrap`, `loads_unwrap`, `document`, `table`, `inline_table`, `array`, `aot`, `comment`, `nl`, `ws`, `item`, `string`, `integer`, `float_`, `boolean`, `date`, `time`, `datetime`, `key`, `value`.
- **Live Python views**: `TOMLDocument`, `Table`, `InlineTable` (`MutableMapping`) and `Array`, `AoT` (`MutableSequence`) backed by a shared Rust `DocumentMut` with zero reference cycles and atomic slice mutations.
- **Zero-change runtime patching**: `tomlkit_rs.patch()` / `tomlkit_rs.unpatch()` (covering `tomlkit`, `tomlkit.api`, and `tomlkit.toml_file.TOMLFile`) with ABI-compatible exception subclassing (`TOMLKitError`, `ParseError`, `NonExistentKey`, `KeyAlreadyPresent`, `ConvertError`) when upstream `tomlkit` is installed.
- **Pure safe Rust**: `#![forbid(unsafe_code)]`, bounded recursion + cycle detection, newline-injection protection on comments/trivia, `abi3-py39` wheels across Linux (`manylinux` + `musllinux`), macOS, and Windows.

## Installation

```bash
pip install tomlkit-rs
```

## Quick Start

```python
import tomlkit_rs as tomlkit

src = """# Package configuration
[tool.poetry]
name = "demo"
version = "0.1.0" # keep inline comment
"""

doc = tomlkit.parse(src)
doc["tool"]["poetry"]["version"] = "0.2.0"
print(doc.as_string())
```

### Runtime Patching

```python
import tomlkit_rs

tomlkit_rs.patch()
import tomlkit

doc = tomlkit.parse("a = 1 # comment\n")
doc["a"] = 2
assert doc.as_string() == "a = 2 # comment\n"

tomlkit_rs.unpatch()
```

## License

MIT
