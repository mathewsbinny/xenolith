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

## The `dbx` op (round ONS-PORT-01c)
`e dbx <body id>|<sha1>|<name>|...` makes a DBX partition from base partitions (none, one, or up to four) and a delta
body. The handler is `frostbite_recipe::dbx::DbxDelta`; `frostbite_recipe::dbx::derive` writes bodies and checks each
one by applying it.

A body describes the whole output, so applying it gives back every byte: the header's two free words, the string
table in its stored order, the tree, and the bytes after the tree. The string table's order is part of the output
(three of ONS-RESTORE-1's level partitions differed only in the order of their external references) and is carried
as it is.

```text
@D17 dbx
base P1:Levels/ONS_MP_002.dbx
also S1:Levels/MP_002.dbx
head 0
strings fresh
s =0..412
s "a new string"
s u5 "opfor-soldier:objects/soldiers/opfor_ons_us/ons_assault:11111111-2222-3333-4444-555555555555"
s =413..520
s =2:96..340
tree
~0 partition guid=... primaryInstance=...
 =0..12
 ~13 instance guid=... type=Entity.SoldierEntityData
  =0..3
  +field name=Name : Levels/ONS_MP_002
  +field name=Transform : #4 1.0 0 0 0 0 1.0 0 0 0 0 1.0 0 12.5 3.25 -7.0 0
 +instance guid=... type=...
  +field name=Enabled : !6:0101
 =14..900
 =2:3..1180
 ~2:1181 instance guid=... type=Entity.ReferenceObjectData
  =0..2
  +field name=Enabled : !6:0100
@end
```

Header lines, in this order; each is left out when it has its default:

| Line | Meaning | Default |
|---|---|---|
| `base new` / `base <src>:<entry>` / `base =<entry>` | No base; an entry of a source; an entry made earlier in the same target | (required, first) |
| `also <src>:<entry>` / `also =<entry>` | Another base (base 2, 3, 4 in order), for a partition merged from more than one | none |
| `origin linux` | The partition's content came from DICE's Linux server files: values only (below) | not of Linux origin |
| `w8 <n>` | The header word at offset 8 | 24 + the string area's length |
| `head <n>` | The header word at offset 12 (DbxEdit's kept word) | the base's, or 0 |
| `tail <hex>` | The bytes after the tree (its closing zero and anything after it) | the base's, or `00` |
| `strings asis` | The base's string area, byte for byte | |
| `strings fresh [pad <n>]` | A fresh table (offsets, then each string and a zero), then `n` zero bytes, made of the `s` lines | |
| `tree` | The tree lines follow | (required) |

String lines (`strings fresh` only), in table order:
- `s =<a>..<z>` or `s =<a>`: base 1's strings `a` to `z`; `s =<k>:<a>..<z>`: base `k`'s.
- `s <string>`: a new string.
- `s u5 <seed> [<prefix>]`: `prefix` + `uuid5(NAMESPACE_URL, seed)` in upper case, the port's deterministic GUIDs
  (`dbxbin.new_guid`). The derive writes a new GUID string this way when one of the restored port's seeds gives it:
  `opfor-linux:<partition>`, `opfor:<partition>` (renamed partitions), `opfor-soldier:<partition>:<old GUID>`
  (stage 6's blueprints), `opfor:gamemodes/onslaught:<GUID>` (stage 3). The partition is the entry name in lower
  case, with or without `.dbx`.

A base string goes to its first place in a run. A base string that no run names goes to the first output string of
the same text. An element that uses a base string with no place in the output cannot be copied. Each base has its
own map.

Tree lines describe a container's children in order, one space of indentation per level. Their parent is the
roots at level 0, a kept container's children below a `~` line, and a new container's children below a `+` line.
`<k>:` before an index names base `k` (none: base 1). Each line refers to a list of base children per base: at level
0, each base's roots; below `~<k>:<a>`, base `k`'s element `a`'s children, and when that element is a root, every
other base's first root's children (a second base's instances join the partition); below a `+` line, none.
- `=<a>..<z>` or `=<a>`: the base list's children `a` to `z`, copied with their subtrees, string indexes moved to
  the output's.
- `~<a> <head>`: the base list's child `a`, with a new head; its children are the lines below.
- `+<head>`: a new container; its children are the lines below, all `+`.
- `+<head> : <value>`: a new value.

A head is `<tag> <name>=<value> ...`, then `%<hex>` when a container's flag byte is not 0. Strings are bare when they
are printable ASCII without `"`, `\` or `=` and do not start with `#`, `!`, `@` or `%`. Otherwise they are quoted,
with `\\`, `\"`, `\n`, `\r`, `\t` and `\xHH` escapes; `\xHH` also covers bytes that are not UTF-8. A string in a head
or a text value is the first string of that text in the output's table; `@<n>` names string `n` when an element uses
a later duplicate.

Values:
- a string: a text value;
- `#<size> v ...`: numbers. Sizes 4 and 8 are written as floats in Rust's shortest round-trip text when their
  exponent is normal, else as signed whole numbers. Hash and id fields are always written as whole numbers. Sizes 1 and
  2 are written as unsigned whole numbers. A token with `.`, `e`, `inf` or `NaN` reads as a float;
- `!<kind>:<hex4>`: a two-byte value of that kind;
- `!!<kind>:<hex>`: raw bytes, for anything stored another way (for example a varint longer than it needs).

**Values only.** A body marked `origin linux` may hold numbers, strings and references, but not `!!` raw bytes, a
`tail` other than `00`, or number lists of more than 256 values (a blob in all but name). `derive` refuses to write
such a body, and the handler refuses to apply one. This follows the user's ruling of 2026-12-18 on Linux-origin
partitions.

**Choosing bases.** `derive` takes the bases it is given; the caller picks them. The round's proof tool
(`examples/dbx_proof.rs`) tries, in order: the partition of the same name in the ported Xbox bundles, then in the
stock PC bundles; the same with `levels/ons_mp_00N` read as `levels/mp_00N`; the `_win32` / `_xenon` sibling of a
`_linux` partition; and, when no name matches, the partition whose GUID the made one's GUID was seeded from (the
uuid5 seeds above). It also tries each ported + stock pair, and keeps the smallest body. Round ONS-PORT-01e decides
which of these rules the generator keeps.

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
