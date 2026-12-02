//! BFBC1 Kynogon HPD v1 -> Frostbite 1.5 Kynogon HPD v2 navmesh upgrader.
#![deny(unsafe_code)]

use std::collections::{BTreeMap, HashMap};

use super::Bfbc1Error;
/// Summary report produced by [`upgrade_kynogon_hpd`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HpdUpgradeReport {
    /// Number of navmesh sectors upgraded.
    pub sectors: usize,
    /// Total graph nodes preserved across all sectors.
    pub nodes: usize,
    /// Total graph edges compacted from 20 bytes to 12 bytes.
    pub edges: usize,
    /// Number of sector trailing meshes converted from `Kynogon InPlace Mesh` to `KynogonRuntimeMesh`.
    pub meshes_converted: usize,
}

const HPD_V1_MAGIC: u32 = 0x3FA6_6666; // 1.3f
const HPD_V1_HDR_LEN: usize = 0x84;
const HPD_V2_HDR_LEN: usize = 0x9C;
const HPD_SECTOR_ENTRY_LEN: usize = 48;
const HPD_NODE_LEN: usize = 36;
const HPD_V1_EDGE_LEN: usize = 20;
const HPD_V2_EDGE_LEN: usize = 12;

const INPLACE_MESH_MARKER: &[u8; 20] = b"Kynogon InPlace Mesh";
const RUNTIME_MESH_MARKER: &[u8; 20] = b"KynogonRuntimeMesh\0\0";
const INPLACE_MESH_HDR_LEN: usize = 0x44;
const INPLACE_AREA_LEN: usize = 0x64;
const RUNTIME_MESH_HDR_LEN: usize = 0x50;
const RUNTIME_AREA_HDR_LEN: usize = 0x50;
const NULL_OFFSET: u32 = u32::MAX;

fn hpd_u32_le(buf: &[u8], off: usize) -> Option<u32> {
    let bytes: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(u32::from_le_bytes(bytes))
}

fn hpd_f32_le(buf: &[u8], off: usize) -> Option<f32> {
    let bytes: [u8; 4] = buf.get(off..off + 4)?.try_into().ok()?;
    Some(f32::from_le_bytes(bytes))
}

fn hpd_vec3_le(buf: &[u8], off: usize) -> Result<[f32; 3], Bfbc1Error> {
    let x = hpd_f32_le(buf, off).ok_or_else(|| Bfbc1Error::Hpd(format!("truncated vec3.x at {off:#x}")))?;
    let y = hpd_f32_le(buf, off.saturating_add(4))
        .ok_or_else(|| Bfbc1Error::Hpd(format!("truncated vec3.y at {off:#x}")))?;
    let z = hpd_f32_le(buf, off.saturating_add(8))
        .ok_or_else(|| Bfbc1Error::Hpd(format!("truncated vec3.z at {off:#x}")))?;
    Ok([x, y, z])
}

fn push_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn push_vec3(out: &mut Vec<u8>, v: [f32; 3]) {
    for c in v {
        push_f32(out, c);
    }
}

fn patch_u32(out: &mut [u8], at: usize, v: u32) -> Result<(), Bfbc1Error> {
    let dst = out
        .get_mut(at..at.saturating_add(4))
        .ok_or_else(|| Bfbc1Error::Hpd(format!("patch offset {at:#x} out of bounds")))?;
    dst.copy_from_slice(&v.to_le_bytes());
    Ok(())
}

fn to_u32(v: usize, what: &str) -> Result<u32, Bfbc1Error> {
    u32::try_from(v).map_err(|_| Bfbc1Error::Hpd(format!("{what} ({v}) exceeds u32")))
}

struct ParsedPortal {
    p0: [f32; 3],
    p1: [f32; 3],
    raw_target: u32,
    target: usize,
}

struct ParsedBorderPortal {
    p0: [f32; 3],
    p1: [f32; 3],
    neighbour_sid: u32,
    neighbour_tile_x: u32,
    neighbour_tile_z: u32,
    neighbour_layer: u32,
    direction: [f32; 3],
}

struct ParsedCell {
    direction: [f32; 3],
    points: Vec<[f32; 3]>,
}

struct ParsedArea {
    ids: [u32; 4],
    values: [f32; 4],
    portals: Vec<ParsedPortal>,
    border_portals: Vec<ParsedBorderPortal>,
    d_lines: Vec<Vec<[f32; 3]>>,
    outline: Vec<Vec<[f32; 3]>>,
    cells: Vec<ParsedCell>,
}

struct ParsedTileItem {
    area: usize,
    min_y: f32,
    max_y: f32,
}

fn read_polyline_table(
    mesh: &[u8],
    count: usize,
    counts_off: usize,
    ptrs_off: usize,
    label: &str,
) -> Result<Vec<Vec<[f32; 3]>>, Bfbc1Error> {
    if count == 0 {
        return Ok(Vec::new());
    }
    let mut lines = Vec::with_capacity(count);
    for k in 0..count {
        let n_pts = hpd_u32_le(mesh, counts_off.saturating_add(k.saturating_mul(4)))
            .ok_or_else(|| Bfbc1Error::Hpd(format!("{label} count[{k}] out of bounds")))? as usize;
        let points_offset = hpd_u32_le(mesh, ptrs_off.saturating_add(k.saturating_mul(4)))
            .ok_or_else(|| Bfbc1Error::Hpd(format!("{label} ptr[{k}] out of bounds")))?
            as usize;
        let mut pts = Vec::with_capacity(n_pts);
        for p in 0..n_pts {
            pts.push(hpd_vec3_le(mesh, points_offset.saturating_add(p.saturating_mul(12)))?);
        }
        lines.push(pts);
    }
    Ok(lines)
}

fn parse_inplace_area(
    mesh: &[u8],
    ao: usize,
    sector_id: u32,
    radius: f32,
    pitch: f32,
) -> Result<ParsedArea, Bfbc1Error> {
    if ao.saturating_add(INPLACE_AREA_LEN) > mesh.len() {
        return Err(Bfbc1Error::Hpd(format!("InPlace area at {ao:#x} out of bounds")));
    }
    let tile_x = hpd_u32_le(mesh, ao + 0x04).unwrap_or(0);
    let tile_z = hpd_u32_le(mesh, ao + 0x08).unwrap_or(0);
    let layer = hpd_u32_le(mesh, ao + 0x0C).unwrap_or(0);
    let max_y = hpd_f32_le(mesh, ao + 0x10).unwrap_or(0.0);
    let min_y = hpd_f32_le(mesh, ao + 0x14).unwrap_or(0.0);

    // Table 0 (A records): always 0 in BFBC1
    let n_a = hpd_u32_le(mesh, ao + 0x18).unwrap_or(0);
    if n_a != 0 {
        return Err(Bfbc1Error::Hpd(format!(
            "unsupported InPlace A records ({n_a}) at {ao:#x}"
        )));
    }

    // Table 1 (B: internal portals)
    let n_b = hpd_u32_le(mesh, ao + 0x24).unwrap_or(0) as usize;
    let b_segs_off = hpd_u32_le(mesh, ao + 0x28).unwrap_or(NULL_OFFSET) as usize;
    let b_tgts_off = hpd_u32_le(mesh, ao + 0x2C).unwrap_or(NULL_OFFSET) as usize;
    let mut portals = Vec::with_capacity(n_b);
    for k in 0..n_b {
        let seg_o = b_segs_off.saturating_add(k.saturating_mul(24));
        let p0 = hpd_vec3_le(mesh, seg_o)?;
        let p1 = hpd_vec3_le(mesh, seg_o.saturating_add(12))?;
        let raw_target = hpd_u32_le(mesh, b_tgts_off.saturating_add(k.saturating_mul(4)))
            .ok_or_else(|| Bfbc1Error::Hpd(format!("portal target[{k}] out of bounds")))?;
        portals.push(ParsedPortal {
            p0,
            p1,
            raw_target,
            target: 0,
        });
    }

    // Table 2 (C: border portals + neighbour link descriptors)
    let n_c = hpd_u32_le(mesh, ao + 0x30).unwrap_or(0) as usize;
    let c_segs_off = hpd_u32_le(mesh, ao + 0x34).unwrap_or(NULL_OFFSET) as usize;
    let c_info_off = hpd_u32_le(mesh, ao + 0x38).unwrap_or(NULL_OFFSET) as usize;
    let mut border_portals = Vec::with_capacity(n_c);
    for k in 0..n_c {
        let seg_o = c_segs_off.saturating_add(k.saturating_mul(24));
        let p0 = hpd_vec3_le(mesh, seg_o)?;
        let p1 = hpd_vec3_le(mesh, seg_o.saturating_add(12))?;
        let info_o = c_info_off.saturating_add(k.saturating_mul(28));
        let neighbour_sid =
            hpd_u32_le(mesh, info_o).ok_or_else(|| Bfbc1Error::Hpd(format!("border info[{k}] out of bounds")))?;
        let neighbour_tile_x = hpd_u32_le(mesh, info_o.saturating_add(4)).unwrap_or(0);
        let neighbour_tile_z = hpd_u32_le(mesh, info_o.saturating_add(8)).unwrap_or(0);
        let neighbour_layer = hpd_u32_le(mesh, info_o.saturating_add(12)).unwrap_or(0);
        let direction = hpd_vec3_le(mesh, info_o.saturating_add(16))?;
        border_portals.push(ParsedBorderPortal {
            p0,
            p1,
            neighbour_sid,
            neighbour_tile_x,
            neighbour_tile_z,
            neighbour_layer,
            direction,
        });
    }

    // Table 3 (D: detail lines)
    let n_d = hpd_u32_le(mesh, ao + 0x3C).unwrap_or(0) as usize;
    let d_cnts_off = hpd_u32_le(mesh, ao + 0x40).unwrap_or(NULL_OFFSET) as usize;
    let d_ptrs_off = hpd_u32_le(mesh, ao + 0x44).unwrap_or(NULL_OFFSET) as usize;
    let d_lines = read_polyline_table(mesh, n_d, d_cnts_off, d_ptrs_off, "D line")?;

    // Table 4 (E: outline lines)
    let n_e = hpd_u32_le(mesh, ao + 0x48).unwrap_or(0) as usize;
    let e_cnts_off = hpd_u32_le(mesh, ao + 0x4C).unwrap_or(NULL_OFFSET) as usize;
    let e_ptrs_off = hpd_u32_le(mesh, ao + 0x50).unwrap_or(NULL_OFFSET) as usize;
    let outline = read_polyline_table(mesh, n_e, e_cnts_off, e_ptrs_off, "E outline")?;

    // Table 5 (F: cells)
    let n_f = hpd_u32_le(mesh, ao + 0x54).unwrap_or(0) as usize;
    let f_cnts_off = hpd_u32_le(mesh, ao + 0x58).unwrap_or(NULL_OFFSET) as usize;
    let f_ptrs_off = hpd_u32_le(mesh, ao + 0x5C).unwrap_or(NULL_OFFSET) as usize;
    let f_dirs_off = hpd_u32_le(mesh, ao + 0x60).unwrap_or(NULL_OFFSET) as usize;
    let mut cells = Vec::with_capacity(n_f);
    for k in 0..n_f {
        let n_pts = hpd_u32_le(mesh, f_cnts_off.saturating_add(k.saturating_mul(4)))
            .ok_or_else(|| Bfbc1Error::Hpd(format!("F cell count[{k}] out of bounds")))? as usize;
        let pts_off = hpd_u32_le(mesh, f_ptrs_off.saturating_add(k.saturating_mul(4)))
            .ok_or_else(|| Bfbc1Error::Hpd(format!("F cell ptr[{k}] out of bounds")))? as usize;
        let direction = hpd_vec3_le(mesh, f_dirs_off.saturating_add(k.saturating_mul(12)))?;
        let mut points = Vec::with_capacity(n_pts);
        for p in 0..n_pts {
            points.push(hpd_vec3_le(mesh, pts_off.saturating_add(p.saturating_mul(12)))?);
        }
        cells.push(ParsedCell { direction, points });
    }

    Ok(ParsedArea {
        ids: [sector_id, tile_x, tile_z, layer],
        values: [radius, pitch, max_y, min_y],
        portals,
        border_portals,
        d_lines,
        outline,
        cells,
    })
}

fn serialize_runtime_area(area: &ParsedArea) -> Result<Vec<u8>, Bfbc1Error> {
    let mut blob = Vec::new();
    let mut off = [NULL_OFFSET; 6];

    // B: internal portals (targets patched once all areas are placed)
    if !area.portals.is_empty() {
        off[1] = to_u32(RUNTIME_AREA_HDR_LEN, "B offset")?;
        for p in &area.portals {
            push_vec3(&mut blob, p.p0);
            push_vec3(&mut blob, p.p1);
            push_u32(&mut blob, 0);
            push_u32(&mut blob, 0);
        }
    }

    // C: border portals
    if !area.border_portals.is_empty() {
        off[2] = to_u32(RUNTIME_AREA_HDR_LEN + blob.len(), "C offset")?;
        for c in &area.border_portals {
            push_vec3(&mut blob, c.p0);
            push_vec3(&mut blob, c.p1);
            push_u32(&mut blob, NULL_OFFSET);
            push_u32(&mut blob, NULL_OFFSET);
            push_vec3(&mut blob, c.direction);
        }
    }

    // D & E: polyline tables
    let [_, _, _, ref mut d_off, ref mut e_off, _] = off;
    for (slot_off, lists) in [(d_off, &area.d_lines), (e_off, &area.outline)] {
        if lists.is_empty() {
            continue;
        }
        let tab = RUNTIME_AREA_HDR_LEN + blob.len();
        *slot_off = to_u32(tab, "polyline table offset")?;
        let mut q = tab + (lists.len() + 1) * 4;
        for pts in lists {
            push_u32(&mut blob, to_u32(q, "polyline point offset")?);
            q += pts.len() * 12;
        }
        push_u32(&mut blob, to_u32(q, "polyline end offset")?);
        for pts in lists {
            for &pt in pts {
                push_vec3(&mut blob, pt);
            }
        }
    }

    // F: cell table + terminating row + points
    if !area.cells.is_empty() {
        let tab = RUNTIME_AREA_HDR_LEN + blob.len();
        off[5] = to_u32(tab, "F table offset")?;
        let mut q = tab + (area.cells.len() + 1) * 16;
        for cell in &area.cells {
            push_u32(&mut blob, to_u32(q, "F cell offset")?);
            push_vec3(&mut blob, cell.direction);
            q += cell.points.len() * 12;
        }
        push_u32(&mut blob, to_u32(q, "F end offset")?);
        push_vec3(&mut blob, [0.0, 0.0, 0.0]);
        for cell in &area.cells {
            for &pt in &cell.points {
                push_vec3(&mut blob, pt);
            }
        }
    }

    let counts = [
        0usize,
        area.portals.len(),
        area.border_portals.len(),
        area.d_lines.len(),
        area.outline.len(),
        area.cells.len(),
    ];
    let mut out = Vec::with_capacity(RUNTIME_AREA_HDR_LEN + blob.len());
    for id in area.ids {
        push_u32(&mut out, id);
    }
    for v in area.values {
        push_f32(&mut out, v);
    }
    for (c, o) in counts.into_iter().zip(off) {
        push_u32(&mut out, to_u32(c, "area table count")?);
        push_u32(&mut out, o);
    }
    out.extend_from_slice(&blob);
    Ok(out)
}

type NeighbourTileKey = (u32, u32, u32);
type NeighbourLinkGroups = BTreeMap<u32, BTreeMap<NeighbourTileKey, Vec<(usize, usize)>>>;

/// Converts a Frostbite 1.0 (BFBC1) `"Kynogon InPlace Mesh"` sector payload into a
/// Frostbite 1.5 (BFBC2 PC) `"KynogonRuntimeMesh\0\0"` payload (`CV8b`).
///
/// If `mesh` already begins with `"KynogonRuntimeMesh\0\0"`, it is returned verbatim.
/// `sector_id` is the HPD sector table ID for this sector; `sid_map` maps BFBC1 `InPlace Mesh`
/// internal sector IDs (`+0x18`) to their corresponding HPD sector table IDs for neighbour links.
///
/// # Errors
/// Returns [`Bfbc1Error::Hpd`] if the input is truncated, malformed, or references an unknown area.
#[allow(clippy::too_many_lines)]
pub fn convert_inplace_mesh_to_runtime(
    mesh: &[u8],
    sector_id: u32,
    sid_map: &HashMap<u32, u32>,
) -> Result<(Vec<u8>, bool), Bfbc1Error> {
    if mesh.starts_with(RUNTIME_MESH_MARKER) {
        return Ok((mesh.to_vec(), false));
    }
    if !mesh.starts_with(INPLACE_MESH_MARKER) {
        return Err(Bfbc1Error::Hpd(
            "sector mesh is neither InPlace Mesh nor RuntimeMesh".into(),
        ));
    }
    if mesh.len() < INPLACE_MESH_HDR_LEN {
        return Err(Bfbc1Error::Hpd(format!(
            "InPlace Mesh header truncated ({} bytes < {INPLACE_MESH_HDR_LEN})",
            mesh.len()
        )));
    }

    let version = hpd_u32_le(mesh, 0x14).unwrap_or(2);
    let tile_size = hpd_f32_le(mesh, 0x1C).unwrap_or(0.0);
    let resolution = if tile_size > 0.0 { 1.0 / tile_size } else { 0.0 };
    let pitch = hpd_f32_le(mesh, 0x20).unwrap_or(0.0);
    let rect = [
        hpd_f32_le(mesh, 0x24).unwrap_or(0.0),
        hpd_f32_le(mesh, 0x28).unwrap_or(0.0),
        hpd_f32_le(mesh, 0x2C).unwrap_or(0.0),
        hpd_f32_le(mesh, 0x30).unwrap_or(0.0),
    ];
    let tiles_x = hpd_u32_le(mesh, 0x34).unwrap_or(0);
    let tiles_z = hpd_u32_le(mesh, 0x38).unwrap_or(0);
    let radius = hpd_f32_le(mesh, 0x40).unwrap_or(0.0);

    let ntiles = (tiles_x as usize)
        .checked_mul(tiles_z as usize)
        .ok_or_else(|| Bfbc1Error::Hpd("InPlace Mesh tile count overflow".into()))?;
    let ptrs_off = INPLACE_MESH_HDR_LEN;
    let cnts_off = ptrs_off
        .checked_add(
            ntiles
                .checked_add(tiles_x as usize)
                .and_then(|v| v.checked_mul(4))
                .ok_or_else(|| Bfbc1Error::Hpd("InPlace Mesh tile table overflow".into()))?,
        )
        .ok_or_else(|| Bfbc1Error::Hpd("InPlace Mesh tile counts offset overflow".into()))?;
    let grid_end = cnts_off
        .checked_add(ntiles.saturating_mul(4))
        .ok_or_else(|| Bfbc1Error::Hpd("InPlace Mesh grid end overflow".into()))?;
    if grid_end > mesh.len() {
        return Err(Bfbc1Error::Hpd("InPlace Mesh tile grid exceeds mesh size".into()));
    }

    let mut tiles: Vec<Vec<ParsedTileItem>> = Vec::with_capacity(ntiles);
    let mut areas: Vec<ParsedArea> = Vec::new();
    let mut ao_to_idx: HashMap<u32, usize> = HashMap::new();

    for t in 0..ntiles {
        let ptr = hpd_u32_le(mesh, ptrs_off + t * 4).unwrap_or(NULL_OFFSET);
        let cnt = hpd_u32_le(mesh, cnts_off + t * 4).unwrap_or(0) as usize;
        if ptr == NULL_OFFSET || cnt == 0 {
            tiles.push(Vec::new());
            continue;
        }
        let mut items = Vec::with_capacity(cnt);
        for a in 0..cnt {
            let ao = (ptr as usize)
                .checked_add(a.saturating_mul(INPLACE_AREA_LEN))
                .ok_or_else(|| Bfbc1Error::Hpd("InPlace area offset overflow".into()))?;
            let ao_u32 = to_u32(ao, "InPlace area offset")?;
            let area = parse_inplace_area(mesh, ao, sector_id, radius, pitch)?;
            let min_y = area.values[3];
            let max_y = area.values[2];
            let idx = areas.len();
            ao_to_idx.insert(ao_u32, idx);
            areas.push(area);
            items.push(ParsedTileItem {
                area: idx,
                min_y,
                max_y,
            });
        }
        tiles.push(items);
    }

    // Resolve internal portal targets
    for area in &mut areas {
        for p in &mut area.portals {
            p.target = *ao_to_idx.get(&p.raw_target).ok_or_else(|| {
                Bfbc1Error::Hpd(format!(
                    "portal references unknown InPlace area offset {:#x}",
                    p.raw_target
                ))
            })?;
        }
    }

    // Build NeighbourLink groups: nsid -> (ntx, ntz, nlayer) -> Vec<(area_idx, rel_offset_in_area)>
    let mut link_groups: NeighbourLinkGroups = BTreeMap::new();
    for (ai, area) in areas.iter().enumerate() {
        let c_base = RUNTIME_AREA_HDR_LEN + area.portals.len() * 0x20;
        for (ci, bp) in area.border_portals.iter().enumerate() {
            if bp.neighbour_sid == NULL_OFFSET {
                continue;
            }
            let nsid = sid_map.get(&bp.neighbour_sid).copied().unwrap_or(bp.neighbour_sid);
            let key = (bp.neighbour_tile_x, bp.neighbour_tile_z, bp.neighbour_layer);
            link_groups
                .entry(nsid)
                .or_default()
                .entry(key)
                .or_default()
                .push((ai, c_base + ci * 0x2C));
        }
    }

    // Serialize RuntimeMesh bodies
    let bodies: Vec<Vec<u8>> = areas
        .iter()
        .map(serialize_runtime_area)
        .collect::<Result<Vec<_>, _>>()?;

    // Serialize RuntimeMesh record (matching bc2_formats::kymesh::write)
    let mut out = Vec::with_capacity(mesh.len());
    out.extend_from_slice(RUNTIME_MESH_MARKER); // 0x00..0x14
    out.extend_from_slice(&(version as u16).to_le_bytes()); // 0x14: version
    out.extend_from_slice(&0u16.to_le_bytes()); // 0x16: flags
    push_u32(&mut out, 0); // 0x18: loaded
    push_u32(&mut out, sector_id); // 0x1C: sector_id
    push_f32(&mut out, resolution); // 0x20: resolution (1 / tile_size)
    push_f32(&mut out, pitch); // 0x24: pitch
    for r in rect {
        push_f32(&mut out, r); // 0x28..0x38: rect
    }
    push_u32(&mut out, tiles_x); // 0x38
    push_u32(&mut out, tiles_z); // 0x3C
    push_f32(&mut out, radius); // 0x40
    out.extend_from_slice(&[0u8; 12]); // 0x44..0x50: tile_tab, n_links, links_off
    debug_assert_eq!(out.len(), RUNTIME_MESH_HDR_LEN);

    let tab = out.len();
    out.resize(tab + (ntiles + 1) * 4, 0);

    let mut tile_offs = Vec::with_capacity(ntiles + 1);
    let mut area_off: Vec<Option<usize>> = vec![None; bodies.len()];
    for items in &tiles {
        tile_offs.push(out.len());
        push_u32(&mut out, to_u32(items.len(), "tile item count")?);
        let item_pos = out.len();
        out.resize(item_pos + items.len() * 12 + if items.is_empty() { 0 } else { 4 }, 0);
        for it in items {
            let slot = area_off
                .get_mut(it.area)
                .ok_or_else(|| Bfbc1Error::Hpd("tile item area index out of bounds".into()))?;
            if slot.is_none() {
                *slot = Some(out.len());
                let body = bodies
                    .get(it.area)
                    .ok_or_else(|| Bfbc1Error::Hpd("missing serialized area body".into()))?;
                out.extend_from_slice(body);
            }
        }
        for (k, it) in items.iter().enumerate() {
            let at = item_pos + k * 12;
            let place = area_off
                .get(it.area)
                .copied()
                .flatten()
                .ok_or_else(|| Bfbc1Error::Hpd("unplaced area".into()))?;
            patch_u32(&mut out, at, to_u32(place, "area offset")?)?;
            patch_u32(&mut out, at + 4, it.min_y.to_bits())?;
            patch_u32(&mut out, at + 8, it.max_y.to_bits())?;
        }
        if !items.is_empty() {
            let end = to_u32(out.len(), "tile end offset")?;
            patch_u32(&mut out, item_pos + items.len() * 12, end)?;
        }
    }
    tile_offs.push(out.len());
    out.extend_from_slice(&[0u8; 4]); // end_slot

    for (i, &to) in tile_offs.iter().enumerate() {
        patch_u32(&mut out, tab + i * 4, to_u32(to, "tile table entry")?)?;
    }

    let placed: Vec<usize> = area_off
        .iter()
        .map(|o| o.ok_or_else(|| Bfbc1Error::Hpd("area not placed by any tile".into())))
        .collect::<Result<Vec<_>, _>>()?;

    // Patch B portal target (offset, size)
    for (area, &base) in areas.iter().zip(&placed) {
        for (k, p) in area.portals.iter().enumerate() {
            let target = *placed
                .get(p.target)
                .ok_or_else(|| Bfbc1Error::Hpd("portal target index out of bounds".into()))?;
            let size = bodies
                .get(p.target)
                .ok_or_else(|| Bfbc1Error::Hpd("portal target body missing".into()))?
                .len();
            let at = base + RUNTIME_AREA_HDR_LEN + k * 0x20 + 0x18;
            patch_u32(&mut out, at, to_u32(target, "portal target offset")?)?;
            patch_u32(&mut out, at + 4, to_u32(size, "portal target size")?)?;
        }
    }

    // Write NeighbourLinks
    let n_links = link_groups.len();
    let links_off = if n_links == 0 {
        NULL_OFFSET
    } else {
        let table = out.len();
        out.resize(table + n_links * 12, 0);
        for (k, (&nsid, objs)) in link_groups.iter().enumerate() {
            let lst = out.len();
            out.resize(lst + objs.len() * 4, 0);
            patch_u32(&mut out, table + k * 12, nsid)?;
            patch_u32(&mut out, table + k * 12 + 4, to_u32(objs.len(), "link obj count")?)?;
            patch_u32(&mut out, table + k * 12 + 8, to_u32(lst, "link obj list offset")?)?;
            for (j, (&(ntx, ntz, nlayer), refs)) in objs.iter().enumerate() {
                let here = to_u32(out.len(), "link obj offset")?;
                patch_u32(&mut out, lst + j * 4, here)?;
                push_u32(&mut out, ntx);
                push_u32(&mut out, ntz);
                push_u32(&mut out, nlayer);
                push_u32(&mut out, to_u32(refs.len(), "link ref count")?);
                for &(ai, rel) in refs {
                    let base = *placed
                        .get(ai)
                        .ok_or_else(|| Bfbc1Error::Hpd("link ref area out of bounds".into()))?;
                    push_u32(&mut out, to_u32(base + rel, "link ref ptr")?);
                }
            }
        }
        to_u32(table, "link table offset")?
    };

    patch_u32(&mut out, 0x44, to_u32(tab, "tile table offset")?)?;
    patch_u32(&mut out, 0x48, to_u32(n_links, "link count")?)?;
    patch_u32(&mut out, 0x4C, links_off)?;
    let trailer_off = to_u32(out.len(), "mesh trailer offset")?;
    push_u32(&mut out, trailer_off);
    push_u32(&mut out, 0);
    Ok((out, true))
}

fn collect_inplace_sid_map(
    data: &[u8],
    hdr_len: usize,
    sector_count: usize,
    edge_len: usize,
    pay_base: usize,
) -> HashMap<u32, u32> {
    let mut sid_map = HashMap::with_capacity(sector_count);
    for i in 0..sector_count {
        let epos = hdr_len + i * HPD_SECTOR_ENTRY_LEN;
        let Some(tbl_sid) = hpd_u32_le(data, epos) else {
            continue;
        };
        let sz = hpd_u32_le(data, epos + 0x20).unwrap_or(0) as usize;
        let off = hpd_u32_le(data, epos + 0x24).unwrap_or(0) as usize;
        let Some(s_start) = pay_base.checked_add(off) else {
            continue;
        };
        let Some(s_end) = s_start.checked_add(sz) else {
            continue;
        };
        let Some(sec) = data.get(s_start..s_end).filter(|s| s.len() >= 8) else {
            continue;
        };
        let n_nodes = hpd_u32_le(sec, 0).unwrap_or(0) as usize;
        let n_edges = hpd_u32_le(sec, 4).unwrap_or(0) as usize;
        let mesh_off = 8usize
            .saturating_add(n_nodes.saturating_mul(HPD_NODE_LEN))
            .saturating_add(n_edges.saturating_mul(edge_len));
        if let Some(tail) = sec.get(mesh_off..)
            && tail.starts_with(INPLACE_MESH_MARKER)
            && let Some(msid) = hpd_u32_le(tail, 0x18)
        {
            sid_map.insert(msid, tbl_sid);
        }
    }
    sid_map
}

#[allow(clippy::too_many_arguments)]
fn upgrade_hpd_sector(
    data: &[u8],
    hdr_len: usize,
    in_edge_len: usize,
    i: usize,
    pay_base: usize,
    sid_map: &HashMap<u32, u32>,
    new_table: &mut Vec<u8>,
    new_payload: &mut Vec<u8>,
    report: &mut HpdUpgradeReport,
) -> Result<(), Bfbc1Error> {
    let epos = hdr_len + i * HPD_SECTOR_ENTRY_LEN;
    let entry_slice = data
        .get(epos..epos + HPD_SECTOR_ENTRY_LEN)
        .ok_or_else(|| Bfbc1Error::Hpd(format!("sector {i} header out of bounds")))?;
    let mut entry = [0u8; HPD_SECTOR_ENTRY_LEN];
    entry.copy_from_slice(entry_slice);
    let tbl_sid = hpd_u32_le(&entry, 0).unwrap_or(0);
    let old_sz = hpd_u32_le(&entry, 0x20).unwrap_or(0) as usize;
    let old_off = hpd_u32_le(&entry, 0x24).unwrap_or(0) as usize;
    let s_start = pay_base
        .checked_add(old_off)
        .ok_or_else(|| Bfbc1Error::Hpd(format!("sector {i} offset overflow")))?;
    let s_end = s_start
        .checked_add(old_sz)
        .ok_or_else(|| Bfbc1Error::Hpd(format!("sector {i} size overflow")))?;
    let Some(sec) = data.get(s_start..s_end).filter(|_| old_sz >= 8) else {
        return Err(Bfbc1Error::Hpd(format!(
            "sector {i} range {s_start:#x}..{s_end:#x} out of bounds"
        )));
    };
    let n_nodes = hpd_u32_le(sec, 0).unwrap_or(0) as usize;
    let n_edges = hpd_u32_le(sec, 4).unwrap_or(0) as usize;
    let nodes_end = 8usize
        .checked_add(n_nodes.saturating_mul(HPD_NODE_LEN))
        .ok_or_else(|| Bfbc1Error::Hpd(format!("sector {i} node table overflow")))?;
    let edges_end = nodes_end
        .checked_add(n_edges.saturating_mul(in_edge_len))
        .ok_or_else(|| Bfbc1Error::Hpd(format!("sector {i} edge table overflow")))?;
    let (Some(nodes_part), Some(edges_part), Some(mesh_tail)) = (
        sec.get(..nodes_end),
        sec.get(nodes_end..edges_end),
        sec.get(edges_end..),
    ) else {
        return Err(Bfbc1Error::Hpd(format!(
            "sector {i} graph ({n_nodes} nodes, {n_edges} edges) exceeds sector size {}",
            sec.len()
        )));
    };

    let new_off = new_payload.len();
    // Copy header + nodes verbatim
    new_payload.extend_from_slice(nodes_part);
    // Compact 20-byte edges -> 12-byte edges (tag, from, to), or copy 12-byte edges verbatim
    if in_edge_len == HPD_V1_EDGE_LEN {
        for edge in edges_part.as_chunks::<HPD_V1_EDGE_LEN>().0 {
            if let Some(compact) = edge.get(..HPD_V2_EDGE_LEN) {
                new_payload.extend_from_slice(compact);
            }
        }
    } else {
        new_payload.extend_from_slice(edges_part);
    }
    // Convert trailing Kynogon InPlace Mesh -> Frostbite 1.5 KynogonRuntimeMesh (`CV8b`)
    if mesh_tail.starts_with(INPLACE_MESH_MARKER) {
        let (converted, did_convert) = convert_inplace_mesh_to_runtime(mesh_tail, tbl_sid, sid_map)?;
        new_payload.extend_from_slice(&converted);
        if did_convert {
            report.meshes_converted += 1;
        }
    } else {
        new_payload.extend_from_slice(mesh_tail);
    }
    let new_sz = new_payload.len() - new_off;

    if let Some(dst) = entry.get_mut(0x20..0x24) {
        dst.copy_from_slice(&(new_sz as u32).to_le_bytes());
    }
    if let Some(dst) = entry.get_mut(0x24..0x28) {
        dst.copy_from_slice(&(new_off as u32).to_le_bytes());
    }
    new_table.extend_from_slice(&entry);

    report.nodes += n_nodes;
    report.edges += n_edges;
    Ok(())
}

/// Upgrades a Frostbite 1.0 (BFBC1) Kynogon HPD v1 (`1.3f` magic, 20-byte edges) navmesh file
/// into Frostbite 1.5 (BFBC2 PC) Kynogon HPD v2 (`"Kynogon HPD\0"`, version `2.2`, 12-byte edges)
/// with Frostbite 1.5 `"KynogonRuntimeMesh\0\0"` sector meshes (`CV8b`).
///
/// Also accepts an HPD v2 file whose sectors still hold `"Kynogon InPlace Mesh"` payloads and
/// upgrades those sector meshes in-place while preserving the HPD v2 header and graph.
///
/// # Errors
/// Returns [`Bfbc1Error::Hpd`] if the input is truncated or does not match Kynogon HPD v1/v2.
#[allow(clippy::too_many_lines)]
pub fn upgrade_kynogon_hpd(data: &[u8]) -> Result<(Vec<u8>, HpdUpgradeReport), Bfbc1Error> {
    let (is_v2, hdr_len, sector_count, in_edge_len) = if data.starts_with(b"Kynogon HPD\0") {
        if data.len() < HPD_V2_HDR_LEN {
            return Err(Bfbc1Error::Hpd(format!(
                "HPD v2 too small ({} bytes < {HPD_V2_HDR_LEN})",
                data.len()
            )));
        }
        let sc = hpd_u32_le(data, 0x14).unwrap_or(0) as usize;
        (true, HPD_V2_HDR_LEN, sc, HPD_V2_EDGE_LEN)
    } else {
        if data.len() < HPD_V1_HDR_LEN {
            return Err(Bfbc1Error::Hpd(format!(
                "HPD too small ({} bytes < {HPD_V1_HDR_LEN})",
                data.len()
            )));
        }
        let magic = hpd_u32_le(data, 0).unwrap_or(0);
        if magic != HPD_V1_MAGIC {
            return Err(Bfbc1Error::Hpd(format!(
                "unexpected HPD v1 magic {magic:#010x} (expected {HPD_V1_MAGIC:#010x})"
            )));
        }
        let sc = hpd_u32_le(data, 4).unwrap_or(0) as usize;
        let node_size = hpd_u32_le(data, 0x7C).unwrap_or(0) as usize;
        let edge_size = hpd_u32_le(data, 0x80).unwrap_or(0) as usize;
        if node_size != HPD_NODE_LEN || edge_size != HPD_V1_EDGE_LEN {
            return Err(Bfbc1Error::Hpd(format!(
                "unsupported HPD v1 node/edge sizes ({node_size}/{edge_size}, expected {HPD_NODE_LEN}/{HPD_V1_EDGE_LEN})"
            )));
        }
        (false, HPD_V1_HDR_LEN, sc, HPD_V1_EDGE_LEN)
    };

    let tbl_end = hdr_len
        .checked_add(sector_count.saturating_mul(HPD_SECTOR_ENTRY_LEN))
        .ok_or_else(|| Bfbc1Error::Hpd("sector table overflow".into()))?;
    if tbl_end > data.len() {
        return Err(Bfbc1Error::Hpd(format!(
            "sector table end {tbl_end:#x} exceeds file size {:#x}",
            data.len()
        )));
    }

    // Locate payload base from the last sector entry's (offset + size)
    let pay_base = if sector_count == 0 {
        tbl_end
    } else {
        let last_off_pos = hdr_len + (sector_count - 1) * HPD_SECTOR_ENTRY_LEN;
        let last_sz = hpd_u32_le(data, last_off_pos + 0x20).unwrap_or(0) as usize;
        let last_off = hpd_u32_le(data, last_off_pos + 0x24).unwrap_or(0) as usize;
        let total_pay = last_off
            .checked_add(last_sz)
            .ok_or_else(|| Bfbc1Error::Hpd("sector payload length overflow".into()))?;
        if total_pay > data.len() {
            return Err(Bfbc1Error::Hpd(format!(
                "sector payload ({total_pay}) exceeds file size ({})",
                data.len()
            )));
        }
        data.len() - total_pay
    };
    if pay_base < tbl_end {
        return Err(Bfbc1Error::Hpd(format!(
            "computed payload base {pay_base:#x} overlaps sector table end {tbl_end:#x}"
        )));
    }

    let sid_map = collect_inplace_sid_map(data, hdr_len, sector_count, in_edge_len, pay_base);
    if is_v2 && sid_map.is_empty() {
        // Already HPD v2 with no InPlace Mesh sectors remaining
        return Ok((
            data.to_vec(),
            HpdUpgradeReport {
                sectors: sector_count,
                nodes: 0,
                edges: 0,
                meshes_converted: 0,
            },
        ));
    }

    // Build HPD v2 header (0x9C bytes)
    let mut out = Vec::with_capacity(data.len());
    if is_v2 {
        let hdr = data
            .get(..HPD_V2_HDR_LEN)
            .ok_or_else(|| Bfbc1Error::Hpd("HPD v2 header out of bounds".into()))?;
        out.extend_from_slice(hdr);
    } else {
        out.extend_from_slice(b"Kynogon HPD\0"); // 0x00..0x0C
        out.extend_from_slice(&2u32.to_le_bytes()); // 0x0C: version = 2
        out.extend_from_slice(&2u32.to_le_bytes()); // 0x10: minor = 2
        out.extend_from_slice(&(sector_count as u32).to_le_bytes()); // 0x14: sector_count
        out.extend_from_slice(&1u32.to_le_bytes()); // 0x18
        out.extend_from_slice(&[0u8; 16]); // 0x1C..0x2C
        out.extend_from_slice(&2u32.to_le_bytes()); // 0x2C
        out.extend_from_slice(&0u32.to_le_bytes()); // 0x30
        out.extend_from_slice(&8u32.to_le_bytes()); // 0x34 (FB1.5 uses 8 vs FB1.0's 6)
        out.extend_from_slice(&[0u8; 0x8C - 0x38]); // 0x38..0x8C: 21 zero u32s
        out.extend_from_slice(&(HPD_NODE_LEN as u32).to_le_bytes()); // 0x8C: node_size = 36
        out.extend_from_slice(&(HPD_V2_EDGE_LEN as u32).to_le_bytes()); // 0x90: edge_size = 12
        out.extend_from_slice(&1u32.to_le_bytes()); // 0x94
        out.extend_from_slice(&0u32.to_le_bytes()); // 0x98
    }
    debug_assert_eq!(out.len(), HPD_V2_HDR_LEN);

    let mut new_table = Vec::with_capacity(sector_count * HPD_SECTOR_ENTRY_LEN);
    let mut new_payload = Vec::with_capacity(data.len().saturating_sub(pay_base));
    let mut report = HpdUpgradeReport {
        sectors: sector_count,
        nodes: 0,
        edges: 0,
        meshes_converted: 0,
    };

    for i in 0..sector_count {
        upgrade_hpd_sector(
            data,
            hdr_len,
            in_edge_len,
            i,
            pay_base,
            &sid_map,
            &mut new_table,
            &mut new_payload,
            &mut report,
        )?;
    }

    out.extend_from_slice(&new_table);
    out.extend_from_slice(&new_payload);
    Ok((out, report))
}

/// Trailing Kynogon navmesh payload kind inside an HPD sector (`CV8a`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KynogonMeshFormat {
    /// Frostbite 1.0 (BFBC1) `"Kynogon InPlace Mesh"` sector payload.
    InPlaceMesh,
    /// Frostbite 1.5 (BFBC2 PC) `"Kynogon RuntimeMesh"` sector payload.
    RuntimeMesh,
    /// Unrecognized or empty trailing mesh payload.
    Unknown,
}

/// Decoded per-sector mesh layout descriptor produced by [`inspect_hpd_mesh_layouts`] (`CV8a`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KynogonSectorMeshLayout {
    /// Zero-based sector index.
    pub sector_index: usize,
    /// Number of graph nodes in the sector.
    pub nodes: usize,
    /// Number of graph edges in the sector.
    pub edges: usize,
    /// Byte offset of the trailing mesh payload within the sector.
    pub mesh_offset_in_sector: usize,
    /// Byte length of the trailing mesh payload.
    pub mesh_size: usize,
    /// Detected Kynogon mesh payload format.
    pub format: KynogonMeshFormat,
}

/// Decode and compare trailing Kynogon `InPlace Mesh` vs `RuntimeMesh` sector layouts for an
/// HPD v1 (`1.3f`) or HPD v2 (`"Kynogon HPD\0"`) file (`CV8a`).
///
/// # Errors
/// Returns [`Bfbc1Error::Hpd`] if the header or sector table is truncated or unrecognized.
pub fn inspect_hpd_mesh_layouts(data: &[u8]) -> Result<Vec<KynogonSectorMeshLayout>, Bfbc1Error> {
    let (hdr_len, sector_count, edge_len) = if data.starts_with(b"Kynogon HPD\0") {
        if data.len() < HPD_V2_HDR_LEN {
            return Err(Bfbc1Error::Hpd("truncated HPD v2 header".into()));
        }
        let sc = hpd_u32_le(data, 0x14).unwrap_or(0) as usize;
        (HPD_V2_HDR_LEN, sc, HPD_V2_EDGE_LEN)
    } else if hpd_u32_le(data, 0) == Some(HPD_V1_MAGIC) {
        if data.len() < HPD_V1_HDR_LEN {
            return Err(Bfbc1Error::Hpd("truncated HPD v1 header".into()));
        }
        let sc = hpd_u32_le(data, 4).unwrap_or(0) as usize;
        (HPD_V1_HDR_LEN, sc, HPD_V1_EDGE_LEN)
    } else {
        return Err(Bfbc1Error::Hpd("unrecognized HPD header magic".into()));
    };

    let tbl_end = hdr_len
        .checked_add(sector_count.saturating_mul(HPD_SECTOR_ENTRY_LEN))
        .ok_or_else(|| Bfbc1Error::Hpd("sector table overflow".into()))?;
    if tbl_end > data.len() {
        return Err(Bfbc1Error::Hpd("sector table exceeds file size".into()));
    }
    let pay_base = if sector_count == 0 {
        tbl_end
    } else {
        let last = hdr_len + (sector_count - 1) * HPD_SECTOR_ENTRY_LEN;
        let last_sz = hpd_u32_le(data, last + 0x20).unwrap_or(0) as usize;
        let last_off = hpd_u32_le(data, last + 0x24).unwrap_or(0) as usize;
        let total = last_off
            .checked_add(last_sz)
            .ok_or_else(|| Bfbc1Error::Hpd("payload overflow".into()))?;
        data.len()
            .checked_sub(total)
            .ok_or_else(|| Bfbc1Error::Hpd("payload exceeds file size".into()))?
    };

    let mut out = Vec::with_capacity(sector_count);
    for i in 0..sector_count {
        let epos = hdr_len + i * HPD_SECTOR_ENTRY_LEN;
        let sz = hpd_u32_le(data, epos + 0x20).unwrap_or(0) as usize;
        let off = hpd_u32_le(data, epos + 0x24).unwrap_or(0) as usize;
        let s_start = pay_base
            .checked_add(off)
            .ok_or_else(|| Bfbc1Error::Hpd(format!("sector {i} offset overflow")))?;
        let s_end = s_start
            .checked_add(sz)
            .ok_or_else(|| Bfbc1Error::Hpd(format!("sector {i} size overflow")))?;
        let sec = data
            .get(s_start..s_end)
            .filter(|s| s.len() >= 8)
            .ok_or_else(|| Bfbc1Error::Hpd(format!("sector {i} out of bounds")))?;
        let nodes = hpd_u32_le(sec, 0).unwrap_or(0) as usize;
        let edges = hpd_u32_le(sec, 4).unwrap_or(0) as usize;
        let mesh_off = 8usize
            .saturating_add(nodes.saturating_mul(HPD_NODE_LEN))
            .saturating_add(edges.saturating_mul(edge_len));
        let tail = sec.get(mesh_off..).unwrap_or_default();
        let format = if tail.starts_with(INPLACE_MESH_MARKER) || tail.windows(20).any(|w| w == INPLACE_MESH_MARKER) {
            KynogonMeshFormat::InPlaceMesh
        } else if tail.starts_with(b"KynogonRuntimeMesh")
            || tail.windows(18).any(|w| w == b"KynogonRuntimeMesh")
            || tail.windows(19).any(|w| w == b"Kynogon RuntimeMesh")
        {
            KynogonMeshFormat::RuntimeMesh
        } else {
            KynogonMeshFormat::Unknown
        };
        out.push(KynogonSectorMeshLayout {
            sector_index: i,
            nodes,
            edges,
            mesh_offset_in_sector: mesh_off,
            mesh_size: tail.len(),
            format,
        });
    }
    Ok(out)
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used)]
mod tests {
    use super::*;

    fn synthetic_inplace_mesh(mesh_sid: u32, neighbour_msid: u32) -> Vec<u8> {
        let mut m = Vec::new();
        m.extend_from_slice(INPLACE_MESH_MARKER); // 0x00..0x14
        push_u32(&mut m, 2); // 0x14: version
        push_u32(&mut m, mesh_sid); // 0x18: sector_id
        push_f32(&mut m, 50.0); // 0x1C: tile_size -> resolution 0.02
        push_f32(&mut m, 1.0); // 0x20: pitch
        for v in [-100.0f32, 0.0, -100.0, 0.0] {
            push_f32(&mut m, v); // 0x24..0x34: rect
        }
        push_u32(&mut m, 1); // 0x34: tiles_x = 1
        push_u32(&mut m, 1); // 0x38: tiles_z = 1
        push_f32(&mut m, -std::f32::consts::FRAC_1_SQRT_2); // 0x3C: slope_cos
        push_f32(&mut m, 2.5); // 0x40: radius
        debug_assert_eq!(m.len(), INPLACE_MESH_HDR_LEN);

        // 1x1 grid: ptrs[1], ptr_rows[1], cnts[1], cnt_rows[1]
        let ptr_slot = m.len();
        push_u32(&mut m, 0); // patched to area0_off
        push_u32(&mut m, ptr_slot as u32);
        let cnt_slot = m.len();
        push_u32(&mut m, 2); // 2 areas in tile (0,0)
        push_u32(&mut m, cnt_slot as u32);

        // Reserve 2 * 0x64 area headers
        let area0_off = m.len();
        m.resize(area0_off + 2 * INPLACE_AREA_LEN, 0);
        let area1_off = area0_off + INPLACE_AREA_LEN;

        // Area 0 tables: 1 B portal -> area1, 1 C border portal -> neighbour_msid, 1 D line, 1 E outline, 1 F cell
        let b_segs = m.len();
        push_vec3(&mut m, [0.0, 1.0, 0.0]);
        push_vec3(&mut m, [1.0, 1.0, 0.0]);
        let b_tgts = m.len();
        push_u32(&mut m, area1_off as u32);

        let c_segs = m.len();
        push_vec3(&mut m, [1.0, 1.0, 0.0]);
        push_vec3(&mut m, [1.0, 1.0, 1.0]);
        let c_info = m.len();
        push_u32(&mut m, neighbour_msid);
        push_u32(&mut m, 0);
        push_u32(&mut m, 1);
        push_u32(&mut m, 0);
        push_vec3(&mut m, [1.0, 0.0, 0.0]);

        let d_cnts = m.len();
        push_u32(&mut m, 2);
        let d_points = m.len();
        push_vec3(&mut m, [0.0, 1.0, 0.0]);
        push_vec3(&mut m, [0.5, 1.0, 0.5]);
        let d_ptrs = m.len();
        push_u32(&mut m, d_points as u32);

        let e_cnts = m.len();
        push_u32(&mut m, 2);
        let e_points = m.len();
        push_vec3(&mut m, [1.0, 1.0, 1.0]);
        push_vec3(&mut m, [0.0, 1.0, 0.0]);
        let e_ptrs = m.len();
        push_u32(&mut m, e_points as u32);

        let f_cnts = m.len();
        push_u32(&mut m, 4);
        let f_points = m.len();
        for pt in [[0.0, 1.0, 0.0], [1.0, 1.0, 0.0], [1.0, 1.0, 1.0], [0.0, 1.0, 0.0]] {
            push_vec3(&mut m, pt);
        }
        let f_ptrs = m.len();
        push_u32(&mut m, f_points as u32);
        let f_dirs = m.len();
        push_vec3(&mut m, [1.0, 0.0, 0.0]);

        // Fill Area 0 header
        patch_u32(&mut m, ptr_slot, area0_off as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x10, 5.0f32.to_bits()).unwrap(); // max_y
        patch_u32(&mut m, area0_off + 0x14, 1.0f32.to_bits()).unwrap(); // min_y
        patch_u32(&mut m, area0_off + 0x1C, NULL_OFFSET).unwrap();
        patch_u32(&mut m, area0_off + 0x20, NULL_OFFSET).unwrap();
        patch_u32(&mut m, area0_off + 0x24, 1).unwrap();
        patch_u32(&mut m, area0_off + 0x28, b_segs as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x2C, b_tgts as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x30, 1).unwrap();
        patch_u32(&mut m, area0_off + 0x34, c_segs as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x38, c_info as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x3C, 1).unwrap();
        patch_u32(&mut m, area0_off + 0x40, d_cnts as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x44, d_ptrs as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x48, 1).unwrap();
        patch_u32(&mut m, area0_off + 0x4C, e_cnts as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x50, e_ptrs as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x54, 1).unwrap();
        patch_u32(&mut m, area0_off + 0x58, f_cnts as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x5C, f_ptrs as u32).unwrap();
        patch_u32(&mut m, area0_off + 0x60, f_dirs as u32).unwrap();

        // Fill Area 1 header (layer 1, empty tables)
        patch_u32(&mut m, area1_off + 0x0C, 1).unwrap();
        patch_u32(&mut m, area1_off + 0x10, 4.0f32.to_bits()).unwrap();
        patch_u32(&mut m, area1_off + 0x14, 2.0f32.to_bits()).unwrap();

        let tail = m.len() as u32;
        push_u32(&mut m, tail);
        push_u32(&mut m, 0);
        m
    }

    fn synthetic_hpd_v1(mesh: &[u8]) -> Vec<u8> {
        let mut sector = Vec::new();
        sector.extend_from_slice(&1u32.to_le_bytes()); // 1 node
        sector.extend_from_slice(&1u32.to_le_bytes()); // 1 edge
        sector.extend_from_slice(&[0u8; HPD_NODE_LEN]);
        sector.extend_from_slice(&[0u8; HPD_V1_EDGE_LEN]);
        sector.extend_from_slice(mesh);

        let mut hdr = vec![0u8; HPD_V1_HDR_LEN];
        hdr[0..4].copy_from_slice(&HPD_V1_MAGIC.to_le_bytes());
        hdr[4..8].copy_from_slice(&1u32.to_le_bytes());
        hdr[0x7C..0x80].copy_from_slice(&(HPD_NODE_LEN as u32).to_le_bytes());
        hdr[0x80..0x84].copy_from_slice(&(HPD_V1_EDGE_LEN as u32).to_le_bytes());

        let mut entry = [0u8; HPD_SECTOR_ENTRY_LEN];
        entry[0..4].copy_from_slice(&0x0102u32.to_le_bytes());
        entry[0x20..0x24].copy_from_slice(&(sector.len() as u32).to_le_bytes());
        entry[0x24..0x28].copy_from_slice(&0u32.to_le_bytes());

        let mut out = hdr;
        out.extend_from_slice(&entry);
        out.extend_from_slice(&sector);
        out
    }

    #[test]
    fn cv8a_and_cv8b_upgrade_inplace_mesh_to_runtime_mesh() {
        let inplace = synthetic_inplace_mesh(0xFF00_FD00, 0xFF00_FC00);
        let v1 = synthetic_hpd_v1(&inplace);
        let layouts_v1 = inspect_hpd_mesh_layouts(&v1).unwrap();
        assert_eq!(layouts_v1.len(), 1);
        assert_eq!(layouts_v1[0].format, KynogonMeshFormat::InPlaceMesh);
        assert_eq!(layouts_v1[0].mesh_offset_in_sector, 8 + HPD_NODE_LEN + HPD_V1_EDGE_LEN);

        let (v2, report) = upgrade_kynogon_hpd(&v1).unwrap();
        assert_eq!(report.sectors, 1);
        assert_eq!(report.meshes_converted, 1);
        let layouts_v2 = inspect_hpd_mesh_layouts(&v2).unwrap();
        assert_eq!(layouts_v2.len(), 1);
        assert_eq!(layouts_v2[0].format, KynogonMeshFormat::RuntimeMesh);
        assert_eq!(layouts_v2[0].mesh_offset_in_sector, 8 + HPD_NODE_LEN + HPD_V2_EDGE_LEN);

        // Verify RuntimeMesh header, resolution, trailer, and idempotency
        let pay_base = HPD_V2_HDR_LEN + HPD_SECTOR_ENTRY_LEN;
        let mesh = &v2[pay_base + layouts_v2[0].mesh_offset_in_sector..];
        assert!(mesh.starts_with(RUNTIME_MESH_MARKER));
        assert_eq!(hpd_u32_le(mesh, 0x1C), Some(0x0102));
        assert!((hpd_f32_le(mesh, 0x20).unwrap() - 0.02).abs() < 1e-6);
        assert_eq!(hpd_u32_le(mesh, 0x44), Some(0x50));
        assert_eq!(hpd_u32_le(mesh, 0x48), Some(1)); // 1 neighbour link
        assert_eq!(hpd_u32_le(mesh, mesh.len() - 8), Some((mesh.len() - 8) as u32));
        assert_eq!(hpd_u32_le(mesh, mesh.len() - 4), Some(0));

        // Idempotent on second call
        let (v2_again, report2) = upgrade_kynogon_hpd(&v2).unwrap();
        assert_eq!(report2.meshes_converted, 0);
        assert_eq!(v2_again, v2);
    }
}
