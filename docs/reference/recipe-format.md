---
title: Recipe format
type: reference
audience: developer
status: current
owner: xenolith-recipe
last-reviewed: 2026-12-18
---
# Recipe format

A recipe describes one output file (a *target*) entry by entry, as checked operations over bytes the player already
owns. It holds no bytes of the game. It holds names, sizes, hashes, the container's own columns, and op parameters.
The reader, the writer and the assembler are in `platform/xenolith-recipe`. The FbRB container is in
`engines/frostbite-recipe`. Format 2 is the current format. BF1943's format 1 (`# bf1943-recipe 1`, used by
battlefield-opfor's `assets/bf1943/recipes`) is still read, and is written back byte for byte.

The products keep their recipe files themselves. battlefield-opfor ships `assets/bf1943/recipes` and, from round
ONS-PORT-01e, `assets/onslaught/recipes`. xenolith provides only the format and the assembler
([decision 0002](../decisions/0002-engine-agnostic-layers.md)).

## Files
- Text, UTF-8, LF line ends. Lines start with no leading space, except inside a body.
- On disk a recipe is either `<target with / as __>.recipe` (plain text) or the same name with `.gz` added.
  `read_file` recognises gzip by its magic bytes, not by the file name. `to_gz` writes deterministic gzip (no file
  name, time 0, level 9), so the same recipe always gives the same bytes.
- Order:
  1. the magic line;
  2. the header lines;
  3. the `src` lines;
  4. the `e` lines;
  5. the bodies.

  Empty lines and `#` comments may appear anywhere outside a body.

## Example (format 2)
```text
# ons-recipe 2
set onslaught-r1
target levels/ons_mp_002/level-00.fbrb
container fbrb
file sha256:<64 hex> 18234567
layout zipped=1
needs stage fbrb.container 1
src S1 stock Dist/win32/levels/mp_002/level-00.fbrb sha256:<64 hex>
src X1 xbox 454108A800000002:levels/ons_mp_002/level-00.fbrb sha256:<64 hex>
src P1 port X1
e copy S1|<sha1>|Levels/MP_002/MP_002.dbx|<non-resource>|00010000|5123|5123
e copy P1=Levels/ONS_MP_002/x.dbx|<sha1>|Levels/MP_002/x.dbx|<non-resource>|00010000|812|812
e made shaders|<sha1>|Levels/MP_002/Shaders/Dx9.res|ShaderDatabase|00010000|900|900
e dbx D17|<sha1>|GameModes/Onslaught.dbx|<non-resource>|00010000|4410|4410
e x||Levels/MP_002/Old.dbx|*deleted*|00000000|0|0
@D17 dbx
base S1:GameModes/Rush
...
@end
```

## Header lines
| Line | Required | Meaning |
|---|---|---|
| `# <family>-recipe <n>` | yes, first | `family` is lower-case letters and digits (`ons`, `bf1943`). `n` is the format version. A version newer than the reader is refused with "update xenolith-recipe". |
| `set <id>` | no, once | The recipe set (`onslaught-r1`). A re-derive that changes any output gets a new id. |
| `target <path>` | yes, once | The file's path under its module, with forward slashes. |
| `container <id>` | no, once | The container format. The default is `fbrb`, the only container so far. |
| `file <algo>:<hex> <length>` | yes, once | The target's digest and length. Format 2 uses `sha256`. |
| `layout <tokens>` | no, once | The container's layout. For FbRB these are FbrbTool's manifest tokens: `zipped=0/1`, `layout=align4096/gap64`, `hdr=<n>`, `plen=size2`, `size2=minus64`. |
| `needs stage <id> <version>` | no, repeated | A xenolith stage the ops need, with its output version. It is part of an installer's cache key (ISK). |

## Sources
`src <id> <kind> <path> [sha256:<hex>]`. The id is letters, digits and `_` (format 1's ids are `0`, `1` ...). A path
has forward slashes, no spaces, no empty, `.` or `..` parts, and no `:` except in an `xbox` path.

| Kind | Path | Found at (`Roots`) |
|---|---|---|
| `stock` | under the player's BFBC2 folder (build 795745) | `<stock root>/<path>` |
| `ported` | under a module's `ported` folder (format 1: xenolith `port-fbrb` output already on disk) | `<ported root>/<path>` |
| `xbox` | `<package id>:<path inside the package>`, for example `454108A800000002:levels/...`. The file is named by its content hash, never by the STFS container. | `<xbox root>/<package id>/<path>` (the extracted inner files; ONS-PORT-01b) |
| `port` | the id of an earlier `xbox` source | the port cache: xenolith `port-fbrb` of that source (ONS-PORT-01b) |
| `linux` | a file of DICE's BFBC2 Linux server | `<linux root>/<path>`. Used only if the user allows it (ONS-RECIPE-0 §2.8). |

A source with a hash is hashed before any entry is read from it. A different hash is refused, naming the source:
"another revision?". The hashes are memoised by path, length and modification time (`HashMemo`). The memo only saves
reading; it is never part of a key.

## Entries
`e <op>|<sha1>|<name>|<container columns>`, one per entry, in target order.

- `<sha1>` is the SHA-1 of the entry's bytes, 40 hex digits. It is empty only for a `x` marker.
- `<name>` is the entry's name in the target.
- `<container columns>` are opaque to the reader. FbRB's are `type|flags (8 hex)|size2|size`, as in format 1.

| Op | Format 1 | Bytes from |
|---|---|---|
| `copy <src>` | `<index>` | The source's entry with the same name. The match is the container's rule; FbRB's is case-insensitive, and the later of two entries wins. |
| `copy <src>=<name>` | `<index>=<name>` | The source's entry with another name. |
| `made <group>` | `m:<group>` | The made store, `<store>/<sha1[..2]>/<sha1>`, which producers fill. `group` names the producer family in reports. |
| `x` | `x` | Nothing: a *deleted* marker. |
| `<kind> <arg>` | none | An extension op, run by the `OpHandler` registered for `kind`. Reserved kinds: `dbx` (DBX delta, 01c), `shdb` (shader database composition, 01d), `apt` (movie graft, 01d), `conv` (one-entry conversion by a named stage, `conv havok.550:X1`, 01d), `run` (a producer, the escape hatch, 01e). |

An op kind is lower-case letters, digits, `.` and `-`. When an extension op's `arg` is the id of a body, that body
must be of the same kind.

## Bodies
```text
@<id> <kind>
<lines, verbatim: indentation, empty lines and # kept>
@end
```
A body holds the data of a multi-line op, for example a DBX delta's instance ops or a shader database's entry list.
The reader keeps a body's lines exactly. The op's handler gives them meaning, and documents its syntax with the round
that adds it. Only bodies may follow the first body.

## Assembly and its checks
`assemble(recipe, container, sources, options, memo, out)` works through these steps in order:

1. The container checks the layout and every entry's columns. For FbRB, an `async/ondemand_*` target must have
   DICE's stored on-demand layout.
2. Every `made` entry is looked up in the store and its SHA-1 checked. Every extension op must have a handler.
   Missing items are reported before any source is read.
3. Every source is found. A source that has a hash is hashed and compared.
4. Each source that `copy` ops use is read once, front to back. Its wanted entries stream into the stage folder and
   are hashed with SHA-1 as they go. A source of any size holds about one 1 MiB chunk plus the inflater's window.
5. The extension ops run in recipe order into the stage, and each result's SHA-1 is checked. A handler can read
   earlier staged entries by name, and any source entry.
6. The container packs the target into `<out>.assembling` through a hashing writer. The target's digest and length
   are compared with the recipe's.
   - `FileCheck::Require` (format 2): a mismatch removes the file, and nothing is installed.
   - `FileCheck::Report` (format 1): the file is kept, and the outcome reports whether it matches.
7. The file is renamed to `<out>`, and the stage folder is emptied.

Every failed check is a `Failure` (entry, op, source, what), and then nothing is written. `Err` is kept for things
that are not checks: an unreadable or truncated source, a write error, or a recipe the container refuses.

The stage holds the target's entries uncompressed while it is packed. That is the scratch disk a target needs, and
the outcome reports it as `stage_bytes`.

## Measurements (round ONS-PORT-01a)
The numbers are in `BENCHMARKS.md`, section "Recipe assembler (ONS-PORT-01a)".
