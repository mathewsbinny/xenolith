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
- A recipe's text is at most `MAX_RECIPE_BYTES` (64 MiB; the largest Onslaught recipe is about 5.6 MB). `read_file`
  and `read_bytes` refuse a longer file, and stop inflating a `.recipe.gz` at that length (a decompression bomb is
  refused, not read into memory).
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
src X1 xbox 454108A800000003:levels/ons_mp_002/level-00.fbrb sha256:<64 hex>
src P1 port X1 sha256:<64 hex>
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
| `target <path>` | yes, once | The file's path under its module, with forward slashes. The path rule below applies: a target that could leave the install folder is refused by the parser, in both formats. |
| `container <id>` | no, once | The container format. The default is `fbrb`, the only container so far. |
| `file <algo>:<hex> <length>` | yes, once | The target's digest and length. Format 2 uses `sha256`. |
| `layout <tokens>` | no, once | The container's layout. For FbRB these are FbrbTool's manifest tokens: `zipped=0/1`, `layout=align4096/gap64`, `hdr=<n>` (1 to `MAX_HEADER_ALIGN`, 4096: FbrbTool writes 1 or 4096, and the writer pads the header with up to `n` zeros, so a larger value is refused), `plen=size2`, `size2=minus64`; `gzip=zlib9` for a bundle whose gzip members another writer made (zlib level 9, header extra flags 2, OS 255: battlefield-opfor's writer of 2026-11), FbrbTool's otherwise. The whole-file container's layout is `whole`. |
| `needs stage <id> <version>` | no, repeated | A xenolith stage the ops need, with its output version. It is part of an installer's cache key (ISK). |

**The path rule** (`check_rel_path`; round ONS-RECIPE-HARDEN, from review finding B1). A target, and a source's path
under its root, is refused when it:
- is empty, or starts with `/`;
- contains `\`, `:` (so no drive prefix such as `C:` and no NTFS stream), or a control character;
- has an empty, `.` or `..` part;
- has a part ending in `.` or a space (Windows drops those);
- has a part that is a Windows device name (`CON`, `PRN`, `AUX`, `NUL`, `CONIN$`, `CONOUT$`, `COM1`-`COM9`,
  `LPT1`-`LPT9`, with or without an extension).

The assembler checks again: it writes only to `Recipe::out_path(root)`, the target joined part by part under the
install root the caller gives, so a recipe model built in code without the parser cannot leave the root either.

## Sources
`src <id> <kind> <path> [sha256:<hex>]`. The id is letters, digits and `_` (format 1's ids are `0`, `1` ...). A path
follows the path rule above and has no spaces (`check_source_path`, in both formats); an `xbox` path is
`<package id>:<path>`, the package id letters and digits and the path after the `:` under the rule; a `port` path is a
source id. The parser enforces this, so every `Sources` implementation gets it, not only `Roots`.

| Kind | Path | Found at (`Roots`) |
|---|---|---|
| `stock` | under the player's BFBC2 folder (build 795745) | `<stock root>/<path>` |
| `ported` | under a module's `ported` folder (format 1: xenolith `port-fbrb` output already on disk) | `<ported root>/<path>` |
| `xbox` | `<package id>:<path inside the package>`, for example `454108A800000003:levels/...`. The file is named by its content hash, never by the STFS container. | `XboxSources`: the store, `<store>/<sha256[..2]>/<sha256>` (see Xbox sources). `Roots`: `<xbox root>/<package id>/<path>`. |
| `port` | the id of an earlier `xbox` source; its hash is the ported output's | `XboxSources`: the port cache, xenolith `port-fbrb` of that source (see Xbox sources) |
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
| `<kind> <arg>` | none | An extension op, run by the `OpHandler` registered for `kind`. Reserved kinds: `dbx` (DBX delta, 01c), `shdb` (shader database composition, 01d), `apt` (movie graft, 01d), `conv` (one-entry conversion by a named stage, 01d and 01f), `run` (a producer, the escape hatch, 01e). |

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
- `!<kind>:<hex4>`: a two-byte value of that kind: exactly 4 hex digits, anything else is refused;
- `!!<kind>:<hex>`: raw bytes, for anything stored another way (for example a varint longer than it needs).

A value's kind is one hex digit (0 to F, the element's high nibble); a larger kind is refused.

**Limits** (round ONS-RECIPE-HARDEN). Every body:
- header lines in the order of the table above, each at most once (`origin`, `w8`, `head`, `tail`, `strings`);
- `strings fresh pad <n>`: `n` at most `MAX_PAD` (64 KiB), refused rather than allocated;
- tree lines nested at most `frostbite_core::dbxedit::MAX_DEPTH` (256) deep, checked before the applier goes a level
  deeper (a deeper body is an error, not a stack overflow);
- a base partition whose declared string count is more than its length / 4 is refused before anything is allocated;
- copy runs (`=a..z` elements, `s =a..z` strings) are charged the bytes they copy, before copying: an element its
  subtree's payloads plus two bytes per head and attribute, a string its length plus one. In all they copy at most
  `MAX_COPY_FACTOR` (4) times the bases' bytes (or string bytes) plus `COPY_SLACK` (1 MiB), and never more than the
  entry's declared size (`OpCx::declared_size`), or `MAX_DBX_BYTES` (256 MiB) when none is declared. A run may repeat
  a base element (the derive copies one twice when the target holds it twice), but one large element named many times
  is refused before it is copied (rounds ONS-FIX-2 and ONS-FIX-3, review findings S4 and R3-S1). The partition
  written is refused past the same limit. A run whose end is before its start, of elements or of strings, is refused,
  not read as empty (R3-N3);
- element copies are also charged the memory they are built in (round ONS-FIX-4, review finding R4-N1):
  `NODE_BYTES` (the built element's size) plus the payload and eight bytes per attribute, at most `MAX_COPY_FACTOR`
  times the bases' elements counted the same way plus `COPY_SLACK`, and never more than `MAX_COPY_MEMORY` (256 MiB).
  So runs of empty elements cannot build about forty times their bytes in memory before the output's size is checked.

**Values only.** A body marked `origin linux` may hold numbers, strings and references, but not:
- `!!` raw bytes, or a `!` value that is not two bytes (a hex blob);
- a `tail` other than `00`;
- number lists of more than `MAX_VALUES` (256) values (a blob in all but name);
- new strings (`s` lines other than `s =` runs) longer than `MAX_STRING_BYTES` (256 bytes as stored; a `u5` string is
  its prefix and a 36-character GUID), or holding control bytes or bytes that are not UTF-8 (`\xHH`).

`derive` refuses to write such a body, and the handler refuses to apply one (`values_only` lists every line that
breaks the rule). This follows the user's ruling of 2026-12-18 on Linux-origin partitions. Since the user's ruling
on review finding B2 (round ONS-PORT-01f) a body also holds at most `MAX_BODY_VALUES` (256) values in all: a
Linux-origin partition with more than that is no `dbx` op. Its `run` op stays until the round that owns it (the Xbox
world route, ONS-PORT-01f; the static cull trees, ONS-CULLTREE-1) replaces it.

**What the cap counts** (`body_count`; the user's ruling on review finding S1, round ONS-FIX-2): everything the body
takes from the partition it describes rather than from its bases. That is each header word (`w8`, `head`), each new
string (every `s` line that is not a `s =` run: quoted text or a `u5` GUID seed), each element head the body writes
(`+` new elements and `~` kept containers, whose tag and attributes the line restates), and each value after ` : `
(a number list: its numbers; any other value: its tokens). A `+` element with a value counts its head and its value.
Copies of a base's elements or strings (`=` runs) count nothing. 256 is accepted, 257 refused.

For a body not marked `origin linux` the cap check counts bytes too (`byte_count`; round ONS-FIX-3, review finding
R3-S3). Each item the values-only rule would refuse in a marked body is charged per four bytes, not as one: a `tail`
other than the closing zero, a `!!` raw value, and a new string longer than `MAX_STRING_BYTES`.

Since round ONS-FIX-4 (review finding R4-S3) those bytes are capped on proven bases too: a body whose bytes only the
byte rules see (`byte_count` less `body_count`) are more than `MAX_BODY_VALUES` is refused whatever its bases. On
proven bases the rest of the count is left to the strict rule below, which weighs data by their bytes the same way.

**The cap check** (`check_cap`; review finding S2, round ONS-FIX-2). Linux origin is not left to the body's own
marking. The derive checks every body it keeps, and again every `dbx` body of the written recipes, whatever its
marking (`ons_recipe::cap_failures`). A body marked `origin linux` must pass the values-only rule. Any other body that
takes more than `MAX_BODY_VALUES` from its partition must have every base proven to be the player's PC or Xbox data:
a `base` / `also` source that is a stock PC bundle, an Xbox file or a ported Xbox bundle, named by its content hash.
`base new` and staged bases prove nothing. A body that fails is not kept (the partition stays `run`), and the derive
refuses to write its output when the recheck of the written recipes finds one.

The recheck also refuses any DICE Linux server file (a `linux` source) that a public recipe's ops use: a `copy` of
one, or a body of any kind (`dbx`, `shdb`, `apt`, `conv`) naming it (round ONS-FIX-3, review finding R3-N1). A `dbx`
body names a source on its `base` / `also` lines only; the rest is partition data, where a value that reads `L1` is no
reference (round ONS-FIX-4, review finding R4-N2). The other kinds hold source references only, and are scanned whole.

The cap check trusts the `origin linux` marking to choose the values-only rule, and it does not measure where the data
of an unmarked body came from. A body over the cap on proven bases passes it, even though it may hold Linux data.
So `over_cap_with_proven_bases` in the report does not prove that those bodies hold no Linux data. The backstop for
Linux data in a body nothing marked is the strict rule below (review finding R3-N4), which weighs data by their bytes
since round ONS-FIX-4.

**Linux data counts whatever the bases** (the strict rule; round ONS-FIX-2, after review REVIEW-ONS2). Proven bases
do not exempt what a body writes that came from the Linux file. For each body it keeps, the Onslaught derive
(`ons_recipe::provenance`) sorts the data its partition holds and its bases do not. A datum is each number of a
number list, each other value, each text string, each attribute value, the bytes after the tree other than the
closing zero, and each string of the table that no element uses.

Data are weighed by their bytes (round ONS-FIX-4, review finding R4-S3), as the byte rules weigh a body: a text,
attribute value or unused string longer than `MAX_STRING_BYTES` counts once per four bytes, as do the bytes after the
tree, a value stored as raw bytes (neither a number list nor two bytes) and a number list's element wider than eight
bytes. Everything else counts one. A candidate's unused strings are matched against every string of its table.

Since round ONS-FIX-3 (the user's ruling on review finding R3-S2) data are matched as a multiset, not by identity.
Each occurrence in a pool covers at most one occurrence in the target, so a value the target repeats more often than
a candidate holds it counts past that. A number list (small-int lists included) is covered whole when a pool holds
the same list. Otherwise its elements are covered one by one: an element is covered only where a run of 8 elements
around it (the whole list when it is shorter, at least two) occurs in the same order in a list of the pool. A
one-element list is covered only by a whole list. So known values in a Linux arrangement count as written.

Runs are used up too (round ONS-FIX-4, review finding R4-S1): each occurrence of a run in a candidate covers at most
one written run, and a whole-list match uses up the runs of the candidate's list it takes (it is refused when an
earlier run already took one of them). The runs are found through one index of list positions sorted by the run that
starts there, eight bytes per position for every run length (review finding R4-N3).

Each written datum falls in one of four groups, in this order:
- *from a candidate*: a proven PC / Xbox base candidate of the partition covers it (the ported Xbox partition, the
  stock one, a stock grid revision). That is the player's own data.
- *port-made* (round ONS-FIX-4): a GUID or reference that is one of the port's seeds (the `u5` seeds above),
  recomputed from the partition's name, its references' prefixes and the GUIDs that the target, the candidates and,
  in the Xbox mode, the Linux world's partition of the same name name. That last source was added in round
  ONS-COMPACT-1: the compacted level partition no longer keeps the old GUIDs its seeds were made from, and the
  reference's partition it was swapped from still does.
- *Linux-only*: no candidate covers it and the Linux world does. In the Linux mode the Linux world is the target
  itself. In the Xbox mode it is every partition of the reference bundle, under any name (R3-S4), so data moved to
  another partition still count. The Linux world is matched by presence, not as a multiset (round ONS-FIX-4, review
  finding R4-S2): every written occurrence of a datum the Linux world holds is Linux-only, however often it repeats.
- *other*: in neither. That is the Xbox world route's own data.

The check fails closed (R3-S4). A body is refused when its target does not read as a binary partition with a root.
In the Xbox mode, a body is also refused when some of the Linux world does not read and the body writes data of
neither origin.

A body with more than `MAX_BODY_VALUES` (256) Linux-only data is not kept: the partition becomes a `run` op of
`onslaught.linux-world`. The derive refuses its output if a kept body passes the cap (`strict_summary`). The report's
`strict_check` lists every body with Linux-only data or more than 256 written data: where the data comes from,
whether it was kept, and the largest Linux-only count among kept bodies.

**Choosing bases.** `derive` takes the bases it is given; the caller picks them. The round's proof tool
(`examples/dbx_proof.rs`) tries, in order: the partition of the same name in the ported Xbox bundles, then in the
stock PC bundles; the same with `levels/ons_mp_00N` read as `levels/mp_00N`; the `_win32` / `_xenon` sibling of a
`_linux` partition; and, when no name matches, the partition whose GUID the made one's GUID was seeded from (the
uuid5 seeds above). It also tries each ported + stock pair, and keeps the smallest body. Round ONS-PORT-01e froze these rules for
recipe set `onslaught-r1` (`ports/bfbc2-console/src/ons_recipe.rs`, `dbx_candidates`): the ported candidate of a
name is the level's own port first, the stock one the PC level's own bundle first; ties keep the first try in the
order above.

**Linux material grids (round ONS-MAT-1).** DICE's Linux server `materials_linux` grids are a later data revision
than the PC client's `Materials_Win32` grid of the same level. `Levels/MP_005/materials_linux` is the stock
`Levels/MP_005/Materials_Win32` plus the material `Glass_NoPenetrate`, its 82 relations and 16 changed relation
values: 1,306 values against the PC sibling alone, over the per-body cap. 221 of those 223 instances are in the stock
`levels/mp_005gr/materials_win32` (Atacama Gold Rush) byte for byte, with the same GUIDs. So when no try above
reproduces a `materials_linux` partition within the values-only rule, the derive tries the stock sibling as `base`
with the PC level's later grids (`levels/<pc><suffix>/materials_win32.dbx`: `mp_005gr`, `mp_005sr`) as `also`, one at
a time and all together (`grid_revisions`), and keeps the smallest body. The fallback only runs after those tries
fail, so every partition the earlier rules already derive keeps its body.

**Base reads.** `DbxDelta` declares its bases through `OpHandler::reads`, so the assembler stages them during its
one pass over each source (see Handlers that read sources).

## The `shdb`, `apt` and `conv` ops (round ONS-PORT-01d)
Three ops of the Onslaught set that run a restored stage on the player's own files. Their bodies name source entries
(`<src>:<entry>`) and stage table rows; they hold no bytes. Each handler declares what it reads (`OpHandler::reads`).

**Bodies are checked before anything is read** (round ONS-FIX-2, review findings N1 and N5). Each handler's
`OpHandler::check` reads its body strictly in the assembler's step 2, so a malformed body is a failure named by
entry and op before any source is read. `apt`: `base` and `steps` once each, a row stage 13's table has, and
`console` once exactly when the row has the timer step. `conv` (`ons_ops::conv_stage`, the one reader the dispatcher,
the handlers and the check share): one `stage` line naming a known stage, then only that stage's keys. A single
key (`src`, `exe`, `from`, `classes`, `mcon`, `mset`) appears at most once. The required ones must be there:
`havok.550` needs `from` and `classes`; `markv.havok` needs `src` and `exe`; `markv.lod` needs `mcon` and `mset`;
`markv.set` needs `src`. `classes` and `exe` must name a stock source whose file is `BFBC2Game.exe`. A second
`stage` line is refused, not silently taken. `shdb`: the limits below.

**`apt`** (`ons_ops::AptOp`): stage 13's movie grafts on one `SwfMovie`.

```text
@A1 apt
base S12:Menu/hudlayer_shared.res
console X3:Menu/hudlayer_shared.res
steps ingame-00 Menu/hudlayer_shared.res
@end
```

`base` is the PC movie the stage patched, `steps` the row of stage 13's table (`onslaught::hud::patches`) whose steps
run on it in order (`onslaught::hud::graft_movie`), and `console` the Xbox HUD movie the stopwatch step takes its
parts from (only rows with that step have it).

**`conv`** (`ons_ops::ConvOp`, the op's one handler; it dispatches on `stage`): here, one of stage 8's Mark V
conversions. The `havok.550` stage is round ONS-PORT-01f's, [below](#the-conv-op-round-ons-port-01f).

```text
@C1 conv
stage markv.havok          | stage markv.lod <n>               | stage markv.set
src X2:<console resource>  | mcon X2:<console Single.res>      | src X2:<console MarkV_Mesh.res>
exe S40                    | mset X2:<console MarkV_Mesh.res>  | lod <the converted LOD 0 entry>
                           | mlod X2:<console LOD n mesh> ...  | lod <the converted LOD 1 entry> ...
                           | mdonor <level> S5:<dx9> S5:<dx10> S5:<dx11> ...
@end
```

`markv.havok` converts the console Havok resource with the class table read from `BFBC2Game.exe` (`exe`, a whole
stock file: a source no handler opens as a bundle). `markv.lod` converts LOD mesh `n` into the layouts of the donor
materials' databases (`mdonor`, one line per donor level of `markv::materials`). `markv.set` writes the console mesh
set with the converted LODs' sizes; its `lod` lines name entries of the same target made before it
(`OpCx::staged`).

**`shdb`** (`ons_shdb::ShdbOp`): a PC shader database (`Levels/<LV>/Shaders/Dx9|Dx10|Dx11_Single.res`). The op first
makes databases, its *pools*, by running stages on the player's files, then writes the target section by section
(parameter blocks, binding tables, register tables, vertex shaders, pixel shaders, programs with their keys, vertex
layouts, entry / fragment / mesh-part names, entry groups) as runs of pool records. Shape (indices
illustrative):

```text
@H4 shdb
dx 9
head <version> <flag>
pool b db S3:Levels/MP_002/Shaders/Dx9_Single.res         the PC map's database
pool m merge b                                            stage 7's merge on pool b
need m <entry name>                                       ... the entries it may take
donor m S7:Levels/MP_012CQ/Shaders/Dx9_Single.res         ... from the level's donors, in order
pool k markv m                                            stage 8's Mark V clones (Isla Inocentes)
mcon k X2:... / mset k ... / mlod k ... / mdonor k ...    ... its inputs, as `conv markv.lod`
pool x xlat k                                             the Onslaught shader pass on pool k
xbox x X2:Levels/ONS_MP_002/Shaders/Single.res            ... the Xbox 360 database it translates from
twins x S4:Levels/MP_002/Shaders/Dx9_Single.res           ... stock databases whose entry names it leaves alone
tex x pc S9:Textures/... [<name>]                         ... each texture it looks up and finds, first wins
params b.0+1520 x.1520+92 x.1520+92@1                     <pool>.<first>+<count>[@k]: runs of pool records
programs ...
fix programs 1873 2 1544                                  a reference set by hand: section, record, field, value
@end
```

**Limits** (round ONS-FIX-2, review findings S3 and S5; `ShdbOp::check` and `Body::validate`, before any pool is
made):
- at most `MAX_POOLS` (8) pools, of a known kind and with distinct names;
- a pool that is not `db` names a pool made before it as its base, and each pool is the base of at most one other;
- a run's end (`first + count`) must fit in `usize` (checked arithmetic, never a wrap or a panic), and a selector
  `@k` must be below `MAX_SECTION_RECORDS`;
- the runs write at most `MAX_SECTION_RECORDS` (131,072) records in one section and `MAX_RECORDS` (524,288) in all,
  counted before anything is pushed;
- the database stops at the entry's declared size (the FbRB `size` column, `OpCx::declared_size`; `MAX_DB_BYTES`,
  256 MiB, without one). It is refused when its records alone pass that size, before it is written.

The Onslaught bodies make 4 pools, each the base of one, and write at most 26,386 records in a section and 53,653 in
all.

A record that names another (a shader its parameter block, binding table and register table; a program its two
shaders and two parameter blocks; a group its programs) names it by content: the written record with the same bytes
(a shader or program with the same bytes of what it names). That is the last such record, or with `@k` the k-th
before the last (a content written fewer times takes its first). A reference no selector gives gets a `fix` line.
The text holds names, counts and indices only.

Why a composition: the reference module's databases are the shader pass run twice before ONS-RESTORE-MERGE made it
idempotent, so they hold the first run's orphaned shaders, parameter blocks and binding tables, and their stage 7
merge took a slightly different entry list (see `onslaught-stages.md`, "The shader pass"). Today's stages make every
live record; the runs write the orphans again where the reference has them (`@k`). No converter repeats the defect.

**Deriving them** (`ons_recipe::ext`): a made entry of producer `onslaught.shaders`, `onslaught.movies` or
`onslaught.markv` gets its op only when the body, run in-process, gives the reference's SHA-1; else it stays `run`
and the report row (`ext`) says why. `apt` tries the stock movies of the entry's name (the PC map's level first) and,
for the stopwatch row, the Xbox `mp2_common` HUD movies. `shdb` takes the PC map's database (`Package` over `Dist`,
`pick_database`), for an `ONS_MP_00N` database the merge with `need` = the target's entries the base lacks and the
donors of `onslaught::shaders::donors`, stage 8's pool on Isla Inocentes, and the pass with the level's twins (the
stock `Dist` level) and the texture index of the pass (the level bundle's own textures, the stock `Dist` `mp_common`
level's, the Xbox level's; the names it finds are recorded as `tex` lines). The plan is checked by composing it
again, and the body by running it from its lines alone.

## The `run` op (round ONS-PORT-01e)
`e run <body id>|<sha1>|<name>|...` names a *producer*: the code that makes an entry no data op expresses yet. It is
the escape hatch of the interim recipe set (ONS-RECIPE-0 §2.6); the final bar is no `run` op. One body per producer
in a recipe, shared by its entries:

```text
@R1 run
producer onslaught.shaders
made-by ONS-RESTORE-1 stage 7 (shaders) + the port-onslaught shader pass, applied twice by the 2026-12-02 translator
replaced-by ONS-PORT-01d: shdb (donor copies + xlat entries)
@end
```

The entry's SHA-1 pins the bytes like any op. An installer has no `run` handler until a producer exists for it, so
its assembler refuses a recipe with `run` ops before it reads any source ("no handler for op `run`"). The derive's
own check (`ons_recipe::RunStore`) takes the bytes from a store the derive fills from the reference: it proves the
entry's place and hash, not a producer.

## The `conv` op (round ONS-PORT-01f)
`e conv <body id>|<sha1>|<name>|...` converts one entry of a source with a named stage. The body names the stage,
the source entry and any further input. The op has one handler, `ons_ops::ConvOp`: it sends `havok.550` bodies to
`ons_world::Conv`, the Mark V stages to round ONS-PORT-01d's code, and refuses a stage it does not know:

```text
@C1 conv
stage havok.550
from X1
classes S9
@end
```

`havok.550` reads the entry of the same name from `from` (an Xbox level bundle: a big-endian HavokPhysicsData) and
writes it as the PC one (`x360_frostbite::havok_port`), with the Havok class table read from `classes`, the stock
`BFBC2Game.exe` source. Round ONS-PORT-01d's stages share the same handler, chosen by `stage`. In one recipe
the `conv` bodies of both rounds share one numbering (`C1`, `C2`, ... in entry order; one `havok.550` body per
source bundle), and `classes` and `exe` name the same `BFBC2Game.exe` source.

## Whole-file targets (`container file`, round ONS-PORT-01e)
A target that is one source file byte for byte (Onslaught's `ai/levels/<level>/<kind>/pathdata.hpd`, files of the
Xbox package) uses the whole-file container, `xenolith_recipe::WholeFile`: layout `whole`, exactly one entry whose
columns are the file's length, any source file read as one entry.

```text
# ons-recipe 2
set onslaught-r1
target ai/levels/ons_mp_002/infantry/pathdata.hpd
container file
file sha256:<64 hex> 4154480
layout whole
src X1 xbox 454108A800000003:ai/levels/ons_mp_002/infantry/pathdata.hpd sha256:<64 hex>
e copy X1|<sha1>|ai/levels/ons_mp_002/infantry/pathdata.hpd|4154480
```

## Handlers that read sources (round ONS-PORT-01e)
`OpHandler::reads(recipe, entry)` lists the `(source id, entry name)` pairs a handler will read through
`OpCx::read_source_entry`. The assembler streams them to the stage in the same single pass over each source as the
`copy` entries, and `read_source_entry` serves them from there. A source only handlers read is hashed and checked
like any other. Without it a read streams its source from the start: for a zipped FbRB that inflates everything
before the entry, once per op (thousands of `dbx` bases per Onslaught `dist` level bundle).

## Deriving the Onslaught recipes (round ONS-PORT-01e)
`xenolith ons-recipe derive --reference <module> --bfbc2 <dir> --set <xbox set> --xbox <package|folder>...
--scratch <dir> --out <recipes dir> [--alternate <package>]...` writes one `<target>.recipe.gz` per target of the
four levels (`ons_mp_005gr` excluded), `SET.toml` (set id, targets with SHA-256 and length, stage versions, the
reference and the tool's revision) and `derive-report.json`. Per entry the first op that reproduces it wins:
`x`; `copy` (stock before raw Xbox before ported; the same name before another name; the bundle covering most of
the target; index order); `dbx` (the bases above, smallest body); since round ONS-PORT-01d `shdb`, `apt` or `conv`
for the made entries of the Onslaught stages (above); `run`. Every written recipe is read back from its
file and assembled from the player-side sources, and must equal the reference byte for byte. `--alternate` compares
another package with the pinned files: sources are keyed by content hash, so a file that hashes the same serves.
The scratch folder holds EA bytes (the Xbox store, the port cache, the run store): delete it after use.

**`--world linux|xbox`** (round ONS-PORT-01f; default `linux`). `linux` writes set `onslaught-r1`: the stage-2 world
(each level's model-group Havok resources and partitions) stays the reference's Linux-server world, as `run` ops.
`xbox` writes set `onslaught-r2`: the world comes from the ported Xbox level instead (`ports/bfbc2-console/src/ons_world.rs`).
The model-group resources are `conv havok.550` ops. The `*_HavokAsset.dbx` and static cull trees are the ported Xbox
copies. The level partition is the reference's, with its Linux world entities swapped for the Xbox ones and the
cull slots (`Enumeration`) of its shared objects set to the Xbox values. Since round ONS-COMPACT-1 (stage
`onslaught.world` 1) its string table is then compacted: the strings no element uses (the dropped Linux world's GUIDs,
and those the reference already left unused) are dropped and the indexes renumbered (`EditDbx::compact_strings`).
DICE's own partitions hold no unused string (the suite's DBX spec, DBX-STR-3), and the game reads strings only
through the partition's own indexes, so nothing else changes; `ons_world::compaction_proof` checks that the tree,
values and references are the same. The partition then carries no dead Linux strings, and its body stays a `dbx` op
under the strict rule. Every level then passes the world check
(LEVEL-MG-5/6/7, HAVOK-RUN-3). Every changed entry is a row of `DIFFERENCES.toml` (kind `world-source`) with its
cause. The report's `world_report` holds the semantic Havok compare of each resource against the reference, with
DICE's own Linux-vs-PC-client pair as the envelope. `xbox` stays unselected until a live check passes.

**Linux-origin partitions** (`is_linux`, frozen for `onslaught-r1`): `materials_linux`; a partition whose GUID the
restored port seeded from `opfor-linux:<name>` (the GUID is searched for in the whole partition, in either letter
case; before round ONS-FIX-2 only in the first 64 KiB); every world Havok asset partition of the level. Since round
ONS-RECIPE-HARDEN a partition is also Linux-origin when it is the *twin* of one seen earlier in the same level
(`LinuxSeen`): the same entry name, or the same values (a SHA-1 over every non-text value of the tree, in file order,
with its kind and length; at least 16 values). This marks the `dist` copies of the Linux world partitions
(`StaticCullTree` ...), which keep the stock GUIDs so the seed test misses them, yet carry the same values. The derive
lists `levels/<lv>` before `dist/levels/<lv>`, so the `levels` copy is always seen first. Each report row lists its
twins (`linux_twins`: entry and `name`, `values` or `shared-values`), and the report counts them.

A copy with one value changed, or under another name, is neither kind of twin. So since round ONS-FIX-2 (review finding
S2) each Linux-origin partition also keeps its *Linux-only values*: the values it holds that none of its PC / Xbox
base candidates hold. A later partition of any level that holds at least 16 of them that its own base candidates do
not hold, and either at least half of them or more than `MAX_BODY_VALUES`, is Linux-origin as well
(`shared-values`). Within one bundle, the partitions the rules above mark are all found before any twin test, so
the entry order does not matter. The report's `cap_check` gives the counts of the cap check: dbx bodies, Linux-origin
ones and their largest count, and the bodies over the cap that pass by their proven bases.

## Xbox sources (round ONS-PORT-01b)
`xenolith_recipe::xbox` turns the player's Xbox 360 packages into `xbox` and `port` sources.

**The package set** (`# xbox-set 1`, one per recipe set; Onslaught's is
`ports/bfbc2-console/data/onslaught-xbox-1.set`) pins the packages and the inner files the recipes read. It holds
hashes and names, no bytes:

```text
# xbox-set 1
set onslaught-xbox-1
package 454108A800000003 454108A8 00000002 0c5869b3...e51f 1765335040 Battlefield Bad Company 2 Update #3
file 454108A800000003:levels/ons_mp_002/level-00.fbrb sha256:<64 hex> 23588789
```

A `package` line gives the id the recipes use (the file name the console stores the package under), the title id,
the content type, the content id, the package file's length and its display name. A `file` line gives
`<package id>:<path inside>` (spelt as the package's file table spells it), the SHA-256 and the length. The path inside
follows the recipe path rule (no `:`, no drive, no `..`).

**Identifying a package.** `identify` reads the STFS header. A package file is matched to a pinned package by title id,
content type and **content id**. The content id (header `0x32C`) is the SHA-1 of the header's signed part, which
carries the top hash table's hash. So it changes with any byte of the package's files, and it does not change with
the licence or signature blocks: one content id is one revision of the files. The package file's own length and hash
are not checked, because two copies of one revision can differ in those blocks. A folder the package was extracted
into has no header: it may serve any pinned file, and each file is checked by its SHA-256 alone.

**The store.** `XboxStore::extract(set, inputs, wanted)` reads each wanted file once from a matching package file (in
1 MiB runs, `stfs::Package::read_to`) or from a folder (path matched without case). It hashes the file as it writes
`<sha256>.part<pid>` (the writing process's id, so two installers filling one store never share a file), and renames it to `<store>/<sha256[..2]>/<sha256>` only when the SHA-256 and length are the pin's. A
file already in the store with its length is kept. Each failure is a `Refusal` that names the file and says what the
player should give: the package id, display name and content id, or "is revision X; this set needs Y" for another
revision of a pinned package. Package files of the title that the set does not read are listed with the packages it
does read.

**The port cache.** A `Porter` (in xenolith, `xenolith_port_bfbc2_console::xbox_port::FbrbPorter`:
`port-fbrb --game bfbc2 --platform x360`, the command's own call, built with the `xma` feature) converts a stored
inner file. `PortCache` files the output under
`sha256("xenolith port cache 1\n" + porter id + "\n" + versions + "\n" + input sha256)`. Here `versions` is the
`id=version` list of the stages the porter runs (`PORT_STAGES`, from `xenolith contract`'s `stage_versions`). A stage
bump gives a new key, so the bundle is ported again. A `<key>.txt` record beside the output names the porter,
versions, input and output hash. An output whose length is not the record's is made again.

**Resolving sources.** `XboxSources { roots, set, store, cache, porter }` implements `Sources`. An `xbox` source
resolves to the store by its hash, or by the pin's hash when it names none. A `port` source resolves to the cache
entry of its `xbox` source. Every other kind resolves through `Roots`. `prepare(recipes, inputs)` runs design steps
2-3 before `assemble`:
1. It collects the `xbox` sources. A source the set does not pin, or that names another hash, is an error before
   anything is read.
2. It files their inner files into the store.
3. It makes each `port` source in the cache, once per input.
4. It reports a port whose output hash is not the one the recipe names (`port_mismatch`): the recipes were derived
   with another converter revision.

`assemble` then checks every source's hash as usual.

`assemble(recipe, container, sources, options, memo, out_root)` works through these steps in order:

0. The caller's `Options` say what it installs: `Options::new(family, min_version, file_check, stage)`. A recipe of
   another family, or of a format older than `min_version`, is refused (`Err`). The file check is the caller's: a
   format-1 file cannot lower it (before round ONS-RECIPE-HARDEN, `Options::for_recipe` let a `# bf1943-recipe 1`
   line choose `Report`). The output is `Recipe::out_path(out_root)` (the path rule, checked again).
1. The container checks the layout and every entry's columns. For FbRB, an `async/ondemand_*` target must have
   DICE's stored on-demand layout.
2. Every `made` entry is looked up in the store and its SHA-1 checked. Every extension op must have a handler, and
   the handler checks its body (`OpHandler::check`: syntax and limits, round ONS-FIX-2). Missing items and refused
   bodies are reported before any source is read.
3. Every source is found. A source that has a hash is hashed and compared.
4. Each source that `copy` ops use is read once, front to back. Its wanted entries stream into the stage folder and
   are hashed with SHA-1 as they go. A source of any size holds about one 1 MiB chunk plus the inflater's window.
5. The extension ops run in recipe order into the stage, and each result's SHA-1 is checked. A handler can read
   earlier staged entries by name, and any source entry. An op's output stops at the length its entry's columns
   declare (`Container::entry_size`: FbRB's `size` column, a whole file's length). A byte past it is a failure, and
   the handler sees the length as `OpCx::declared_size` (round ONS-FIX-2, review finding S3).
6. The container packs the target into `<out>.assembling` through a hashing writer. The target's digest and length
   are compared with the recipe's.
   - `FileCheck::Require` (every Onslaught install): a mismatch removes the file, and nothing is installed.
   - `FileCheck::Report` (BF1943's format-1 recipes, whose tests and hand-made files carry placeholder hashes; the
     caller chooses it): the file is kept, and the outcome reports whether it matches.
7. The file is renamed to `<out>`, and the stage folder is emptied. Each process stages in its own `p<pid>` folder
   inside the caller's stage folder, so two installers sharing one stage folder do not clear each other's files.
   Only the `p<pid>` folder is removed. The caller's folder is removed (when empty) only if this call created it
   (round ONS-FIX-2, review finding N2).

The target is never written through a link (round ONS-FIX-2, review finding N3). Before and after its folders are
made, no folder between `out_root` and the target may be a symbolic link or, on Windows, any reparse point (a
junction). The target's folder, resolved, must lie under `out_root` resolved. A target that is itself a link is
refused too. `out_root` may itself be a link: that is the caller's choice.

`Outcome::ok()` is true only when the file was written **and** its digest and length are the recipe's
(`file_identical`): a file kept under `FileCheck::Report` that differs is not ok.

Every failed check is a `Failure` (entry, op, source, what), and then nothing is written. `Err` is kept for things
that are not checks: an unreadable or truncated source, a write error, or a recipe the container refuses.

The stage holds the target's entries uncompressed while it is packed. That is the scratch disk a target needs, and
the outcome reports it as `stage_bytes`.

## Format 1's canonical form
BF1943's format-1 files are written back byte for byte only when they are canonical: no comments or empty lines, no
CR, lower-case hex, LF line ends and a final newline (what `to_v1_text` writes; every file in battlefield-opfor's
`assets/bf1943/recipes` is). A hand-edited file with a comment or upper-case hex reads the same, but is written back in
the canonical form. The path rule and "no spaces in a source path" apply to format 1 as well, so every format-1
recipe can be written as format 2.

## Measurements (round ONS-PORT-01a)
The numbers are in `BENCHMARKS.md`, section "Recipe assembler (ONS-PORT-01a)".
