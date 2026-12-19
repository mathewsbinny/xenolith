//! A partition as the delta sees it: the header's two free words, the string table (as its strings and as its stored
//! area), the tree (read by DbxEdit's reader, [`frostbite_core::dbxedit::read`]) and the bytes after it; and the
//! writer of a delta's output.

use frostbite_core::dbx::edit::{EditDbx, NodeId};
use frostbite_core::dbx::{CONTAINER, MAGIC, put_varint};

/// A binary partition, read.
pub(crate) struct Doc {
    /// The header word at offset 8 (`24 + area length` in every file the suite writes).
    pub w8: u32,
    /// The header word at offset 12 (DbxEdit's kept word).
    pub head: u32,
    /// The strings, as bytes (duplicates included).
    pub strings: Vec<Vec<u8>>,
    /// The string area as stored (offsets, then the strings).
    pub area: Vec<u8>,
    /// The tree.
    pub tree: EditDbx,
}

fn be(data: &[u8], at: usize) -> Result<u32, String> {
    data.get(at..at + 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_be_bytes)
        .ok_or_else(|| "the header runs past the end".to_owned())
}

impl Doc {
    /// Reads a binary partition.
    ///
    /// # Errors
    /// Not a binary `.dbx`, or one DbxEdit's reader refuses.
    pub fn read(data: &[u8]) -> Result<Self, String> {
        if !(data.len() > 24 && data.starts_with(MAGIC)) {
            return Err(
                "not a binary .dbx (DbxEdit keeps such a file as its bytes; a delta has nothing to edit)".into(),
            );
        }
        let w8 = be(data, 8)?;
        let head = be(data, 12)?;
        let area_len = be(data, 16)? as usize;
        let count = be(data, 20)? as usize;
        let area = 24usize
            .checked_add(area_len)
            .and_then(|end| data.get(24..end))
            .ok_or_else(|| "the string area runs past the end".to_owned())?
            .to_vec();
        // each string has a 4-byte offset in the file: a count past that is refused before anything is allocated
        if count > data.len() / 4 {
            return Err(format!("{count} strings declared in a {}-byte file", data.len()));
        }
        let base = 24 + 4 * count;
        let mut strings = Vec::with_capacity(count);
        for i in 0..count {
            let off = be(data, 24 + 4 * i)? as usize;
            let tail = base
                .checked_add(off)
                .and_then(|at| data.get(at..))
                .ok_or_else(|| format!("string {i} starts past the end"))?;
            let len = tail
                .iter()
                .position(|&b| b == 0)
                .ok_or_else(|| format!("string {i} has no end"))?;
            strings.push(tail.get(..len).unwrap_or_default().to_vec());
        }
        let tree = frostbite_core::dbxedit::read(data).map_err(|f| f.to_string())?;
        Ok(Self {
            w8,
            head,
            strings,
            area,
            tree,
        })
    }

    /// The bytes after the tree (its closing zero and whatever follows).
    pub fn trailing(&self) -> &[u8] {
        self.tree.trailing()
    }
}

/// A fresh string area: each string's offset, then the strings, each ended by a zero (DbxEdit's and
/// `EditDbx::write`'s table once a string was added).
pub(crate) fn fresh_area(strings: &[Vec<u8>]) -> Vec<u8> {
    let mut offs = Vec::with_capacity(4 * strings.len());
    let mut blob = Vec::new();
    for s in strings {
        offs.extend_from_slice(&(blob.len() as u32).to_be_bytes());
        blob.extend_from_slice(s);
        blob.push(0);
    }
    offs.extend(blob);
    offs
}

/// An element of a delta's output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ONode {
    pub tag: u32,
    pub kind: u8,
    pub attrs: Vec<(u32, u32)>,
    pub cbyte: u8,
    /// A value's bytes as stored (empty for a container).
    pub payload: Vec<u8>,
    /// A container's children.
    pub children: Option<Vec<ONode>>,
}

/// What a delta's output is made of.
pub(crate) struct Out {
    pub w8: Option<u32>,
    pub head: u32,
    pub area: Vec<u8>,
    pub count: u32,
    pub roots: Vec<ONode>,
    pub trailing: Vec<u8>,
}

fn put_node(tree: &mut Vec<u8>, n: &ONode, depth: usize) -> Result<(), String> {
    if depth > frostbite_core::dbxedit::MAX_DEPTH {
        return Err("elements nested too deep".into());
    }
    if n.attrs.len() > 15 {
        return Err("an element with more than 15 attributes".into());
    }
    put_varint(tree, u64::from(n.tag));
    tree.push((n.kind << 4) | n.attrs.len() as u8);
    for &(k, v) in &n.attrs {
        put_varint(tree, u64::from(k));
        put_varint(tree, u64::from(v));
    }
    if n.kind == CONTAINER {
        tree.push(n.cbyte);
        for c in n.children.as_deref().unwrap_or_default() {
            put_node(tree, c, depth + 1)?;
        }
        tree.push(0);
    } else {
        tree.extend_from_slice(&n.payload);
    }
    Ok(())
}

impl Out {
    /// The partition's bytes.
    ///
    /// # Errors
    /// An element with more than 15 attributes, or nested too deep.
    pub fn write(&self) -> Result<Vec<u8>, String> {
        let mut tree = Vec::new();
        for r in &self.roots {
            put_node(&mut tree, r, 0)?;
        }
        let mut out = Vec::with_capacity(24 + self.area.len() + tree.len() + self.trailing.len());
        out.extend_from_slice(MAGIC);
        let w8 = self.w8.unwrap_or(24 + self.area.len() as u32);
        for w in [w8, self.head, self.area.len() as u32, self.count] {
            out.extend_from_slice(&w.to_be_bytes());
        }
        out.extend_from_slice(&self.area);
        out.extend(tree);
        out.extend_from_slice(&self.trailing);
        Ok(out)
    }
}

/// The children of `n` in `d` (none for a value).
pub(crate) fn kids(d: &EditDbx, n: NodeId) -> &[NodeId] {
    d.children(n).unwrap_or_default()
}

/// The partition's `guid` and `primaryInstance` attributes, read from the first element only (no tree): what a
/// derive indexes every base partition by, to find the base of a partition whose GUID a port seed made from it.
#[must_use]
pub fn partition_guids(data: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    if !(data.len() > 24 && data.starts_with(MAGIC)) {
        return None;
    }
    let area_len = be(data, 16).ok()? as usize;
    let count = be(data, 20).ok()? as usize;
    let string = |i: u32| -> Option<&[u8]> {
        if i as usize >= count {
            return None;
        }
        let off = be(data, 24 + 4 * i as usize).ok()? as usize;
        let tail = data.get(24 + 4 * count + off..)?;
        tail.get(..tail.iter().position(|&b| b == 0)?)
    };
    let mut pos = 24 + area_len;
    let _tag = frostbite_core::varint::read_i32(data, &mut pos)?;
    let head = *data.get(pos)?;
    pos += 1;
    let (mut guid, mut primary) = (Vec::new(), Vec::new());
    for _ in 0..(head & 0xF) {
        let k = frostbite_core::varint::read_i32(data, &mut pos)? as u32;
        let v = frostbite_core::varint::read_i32(data, &mut pos)? as u32;
        match string(k)? {
            b"guid" => guid = string(v)?.to_vec(),
            b"primaryInstance" => primary = string(v)?.to_vec(),
            _ => {}
        }
    }
    Some((guid, primary))
}
