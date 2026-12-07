//! `bfbc2-console-convert/audio.py`'s whole-resource paths in Rust (round F4): `convert` (an Xbox 360 Wave, BFBC2's
//! or Battlefield 1943's, as BFBC2's PC Wave: every segment decoded from EA-XMA and encoded as EA-XAS v1 in DICE's
//! blocks) and `decode` (a Wave's segments as int16 samples), with `segment_stream`, `decode_xma`, `decode_xas`,
//! over the Rust readers and writers (`bc2_formats::wave`, F0; `bc2_formats::audioframe`, F3; [`crate::audio`]'s
//! codec, E3a).
//!
//! EA-XMA is decoded in process by `bc2_xma` (round PR1b-1c: FFmpeg's xma2 decoder ported, its C path's samples to
//! the bit), where the Python reference ran ffmpeg once per XMA stream (`-f wav -i pipe:0 -f s16le`). Every function
//! answers `None` where the Python raises (an `AudioError`, NumPy's or `struct`'s errors) and where a Rust reader
//! refuses what the Python reference may read: the caller then runs the Python, whose answer or error it is.

use crate::{audioframe, wave};

use crate::audio as xas;

/// A decoded stream (`audio.Stream`'s fields the conversion reads).
struct Stream {
    codec: u32,
    channels: u32,
    rate: u32,
    samples: u32,
    blocks: Vec<(u32, Vec<u8>)>,
}

fn stream_of(s: wave::Stream) -> Stream {
    Stream {
        codec: s.codec,
        channels: s.channels,
        rate: s.rate,
        samples: s.samples,
        blocks: s.blocks,
    }
}

fn in_memory(st: &Stream) -> u64 {
    st.blocks.iter().map(|(n, _)| u64::from(*n)).sum()
}

/// `audio.SOURCES`' names.
fn source_of(s: &str) -> Option<wave::Source> {
    Some(match s {
        "bfbc2-xbox" => wave::Source::Bfbc2Xbox,
        "bfbc2-pc" => wave::Source::Bfbc2Pc,
        "bf1943" | "bfbc1" => wave::Source::Bf1943,
        _ => return None,
    })
}

/// `segment_stream(w, i, streams)`.
fn segment_stream(w: &wave::Wave, src: wave::Source, i: usize, streams: &[Option<&[u8]>; 3]) -> Option<Stream> {
    let (data, info) = w.segments.get(i)?.as_ref()?;
    let sns = streams.get(i).copied().flatten();
    if src == wave::Source::Bf1943 {
        if !info.is_empty() && data.len() > 8 {
            let st = stream_of(wave::read_snr(data, None).ok()?);
            return (in_memory(&st) == u64::from(st.samples)).then_some(st);
        }
        return wave::read_snr(data, sns).ok().map(stream_of);
    }
    let st = if data.len() == 4 {
        stream_of(wave::read_sps(sns?).ok()?)
    } else {
        stream_of(wave::read_sps(data).ok()?)
    };
    (in_memory(&st) == u64::from(st.samples)).then_some(st)
}

/// One XMA stream's packets (one or two channels) decoded as ffmpeg's C path decodes the XMA2 RIFF
/// `audio.xma2_riff` makes of them (XMA-DEC-1): interleaved int16 samples. Damaged packets decode as ffmpeg decodes
/// them (its errors skipped, samples given); a stream that gives no samples is empty (the caller pads it with silence
/// to the header's count, as it pads a short one), where the ffmpeg run raised its `AudioError` for an empty output.
///
/// Returns `None` when built without the `xma` Cargo feature (MIT-only build).
#[must_use]
pub fn decode_xma_part(packets: &[u8], channels: usize, rate: u32) -> Option<Vec<i16>> {
    #[cfg(feature = "xma")]
    {
        // the RIFF's average bytes a second (rate * channels * 2) sets ffmpeg's demuxer packets
        let byte_rate = rate.saturating_mul(channels as u32).saturating_mul(2);
        let d = x360_xma::decode(packets, channels, rate, byte_rate).ok()?;
        Some(x360_xma::to_s16(&d.planar))
    }
    #[cfg(not(feature = "xma"))]
    {
        let _ = (packets, channels, rate);
        None
    }
}

/// `decode_xma(st)`: interleaved int16 samples, cut or padded with silence to the header's count.
fn decode_xma(st: &Stream) -> Option<Vec<i16>> {
    if st.codec != 3 {
        return None;
    }
    let views: Vec<&[u8]> = st.blocks.iter().map(|(_, d)| d.as_slice()).collect();
    let parts = audioframe::xma_parts(i64::from(st.channels), &views).ok()?;
    if parts.is_empty() {
        return None; // min() of nothing: ValueError
    }
    let ch_all = st.channels as usize;
    let mut cols: Vec<(usize, Vec<i16>)> = Vec::new();
    for (i, p) in parts.iter().enumerate() {
        let ch = 2.min(ch_all.checked_sub(2 * i)?);
        // the RIFF's own checks (a field past its width is the Python's struct.error)
        audioframe::xma2_riff(&[], ch as i64, i64::from(st.rate), i64::from(st.samples)).ok()?;
        cols.push((ch, decode_xma_part(p, ch, st.rate)?));
    }
    let n = cols.iter().map(|(ch, c)| c.len() / ch).min().unwrap_or(0);
    let want = st.samples as usize;
    let mut pcm = Vec::with_capacity(want * ch_all);
    for row in 0..want {
        if row < n {
            for (ch, c) in &cols {
                pcm.extend_from_slice(c.get(row * ch..(row + 1) * ch)?);
            }
        } else {
            pcm.extend(std::iter::repeat_n(0i16, ch_all));
        }
    }
    Some(pcm)
}

/// `decode_xas(st)`: interleaved int16 samples, cut to the header's count.
fn decode_xas(st: &Stream) -> Option<Vec<i16>> {
    let ch = st.channels as usize;
    let mut data: Vec<u8> = Vec::with_capacity(st.blocks.iter().map(|(_, b)| b.len()).sum());
    for (_, b) in &st.blocks {
        data.extend_from_slice(b);
    }
    if ch == 0 || !data.len().is_multiple_of(xas::FRAME * ch) {
        return None;
    }
    let dec = xas::decode_frames(&data).ok()?;
    let frames = data.len() / (xas::FRAME * ch);
    let per = xas::FRAME_SAMPLES;
    let total = (frames * per).min(st.samples as usize);
    if dec.len() < frames * ch * per {
        return None;
    }
    let mut out = vec![0i16; total * ch];
    for (c, chunk) in dec.chunks_exact(per).enumerate() {
        // frame f, channel k: its 128 samples go to rows f * 128 .. f * 128 + 127, column k
        let (f, k) = (c / ch, c % ch);
        for (s, &v) in chunk.iter().enumerate() {
            let row = f * per + s;
            if row < total
                && let Some(o) = out.get_mut(row * ch + k)
            {
                *o = v;
            }
        }
    }
    Some(out)
}

/// `audio.convert(b, source, streams, word14)`: the PC Wave's bytes. `streams`: each segment's `waveDataSns` bytes
/// (`streams.get(i)`).
#[must_use]
pub fn convert(b: &[u8], source: &str, streams: &[Option<&[u8]>; 3], word14: u32) -> Option<Vec<u8>> {
    convert_checked(b, source, streams, word14).ok()
}

/// The EA codec names (`audio.CODECS`).
fn codec_name(c: u32) -> &'static str {
    match c {
        2 => "PCM16BE",
        3 => "EA-XMA",
        4 => "EA-XAS",
        5 => "EALayer3 v1",
        6 => "EALayer3 v2 PCM",
        7 => "EALayer3 v2 Spike",
        _ => "?",
    }
}

/// [`convert`], or why the Wave does not convert (round OR8: the sound porter's report; the Python's `AudioError`
/// texts where they say the same).
///
/// # Errors
/// A Wave that does not read, a segment that is not EA-XMA, has another channel count than the Wave or does not
/// decode, a converted segment that does not fit the PC Wave.
pub fn convert_checked(b: &[u8], source: &str, streams: &[Option<&[u8]>; 3], word14: u32) -> Result<Vec<u8>, String> {
    let source = if source == "bfbc2" { "bfbc2-xbox" } else { source };
    let src = match source {
        "bfbc2-xbox" | "bf1943" | "bfbc1" => source_of(source).ok_or_else(|| format!("convert: source '{source}'"))?,
        _ => return Err(format!("convert: source '{source}' (bfbc2, bf1943 or bfbc1)")),
    };
    let w = wave::read_wave(b, src).map_err(|e| e.to_string())?;
    let mut segs: Vec<Option<Vec<u8>>> = Vec::new();
    for i in 0..3 {
        if w.segments
            .get(i)
            .ok_or("the Wave has fewer than three segments")?
            .is_none()
        {
            segs.push(None);
            continue;
        }
        let st = segment_stream(&w, src, i, streams)
            .ok_or_else(|| format!("segment {i}: its EA stream does not read (or its streamed part is missing)"))?;
        if st.codec != 3 {
            return Err(format!(
                "segment {i}: codec {} ({}), not EA-XMA",
                st.codec,
                codec_name(st.codec)
            ));
        }
        if st.channels != w.channels {
            return Err(format!(
                "segment {i}: {} channels, the Wave says {}",
                st.channels, w.channels
            ));
        }
        let pcm = decode_xma(&st).ok_or_else(|| format!("segment {i}: the EA-XMA stream does not decode"))?;
        let ch = st.channels as usize;
        let frames = xas::encode(&pcm, ch).map_err(|e| format!("segment {i}: {e}"))?;
        let blocks = audioframe::xas_blocks(&frames, u64::from(st.samples), ch as u64, st.rate)
            .map_err(|e| format!("segment {i}: {e}"))?;
        if st.rate >= 1 << 18 || st.channels == 0 || st.channels > 64 || st.samples >= 1 << 30 {
            return Err(format!(
                "segment {i}: {} channels at {} Hz, {} samples: not an EA-XAS header",
                st.channels, st.rate, st.samples
            ));
        }
        let header = (
            1u32 << 28 | 4 << 24 | (st.channels - 1) << 18 | st.rate,
            1u32 << 30 | st.samples,
        );
        let views: Vec<(u32, &[u8])> = blocks
            .iter()
            .map(|(k, d)| u32::try_from(*k).map(|k| (k, *d)))
            .collect::<Result<_, _>>()
            .map_err(|_| format!("segment {i}: a block past 4 GB"))?;
        segs.push(Some(
            wave::write_sps(header, &views).map_err(|e| format!("segment {i}: {e}"))?,
        ));
    }
    let word14 = if source == "bfbc2-xbox" { w.word14 } else { word14 };
    let outro = u32::try_from(w.outro).map_err(|_| "the Wave's outro does not fit".to_owned())?;
    let words = [w.flags_id, w.total, w.intro, w.channels, outro, word14];
    let view = |i: usize| segs.get(i).and_then(Option::as_ref).map(|s| (s.as_slice(), &[][..]));
    wave::write_wave_pc(&words, &[view(0), view(1), view(2)]).map_err(|e| e.to_string())
}

/// Converts a streamed console `Wave` (whose streamed segments are 8-byte BF1943/BFBC1 SNR
/// headers, or 4-byte BFBC2 Xbox sample counts) into a PC streaming `Wave` (4-byte LE sample
/// count per streamed segment), while converting any in-memory companion segments to PC EA-XAS
/// SPS v1. Returns `None` if no segment is streamed (use [`convert`] for in-memory Waves).
#[must_use]
pub fn convert_streaming_stub(b: &[u8], source: &str, word14: u32) -> Option<Vec<u8>> {
    let source = if source == "bfbc2" { "bfbc2-xbox" } else { source };
    if !matches!(source, "bfbc2-xbox" | "bf1943" | "bfbc1") {
        return None;
    }
    let src = source_of(source)?;
    let w = wave::read_wave(b, src).ok()?;
    let mut has_streamed = false;
    let mut segs: Vec<Option<Vec<u8>>> = Vec::with_capacity(3);
    for i in 0..3 {
        let Some((data, _info)) = w.segments.get(i)?.as_ref() else {
            segs.push(None);
            continue;
        };
        let is_streamed = match src {
            wave::Source::Bf1943 => data.len() == 8,
            wave::Source::Bfbc2Xbox => data.len() == 4,
            wave::Source::Bfbc2Pc => false,
        };
        if is_streamed {
            has_streamed = true;
            let samples = match src {
                wave::Source::Bf1943 => {
                    let h2 = u32::from_be_bytes(data.get(4..8)?.try_into().ok()?);
                    h2 & 0x1FFF_FFFF
                }
                wave::Source::Bfbc2Xbox => u32::from_be_bytes(data.get(0..4)?.try_into().ok()?),
                wave::Source::Bfbc2Pc => return None,
            };
            segs.push(Some(samples.to_le_bytes().to_vec()));
        } else {
            let st = segment_stream(&w, src, i, &[None, None, None])?;
            if st.codec != 3 || st.channels != w.channels {
                return None;
            }
            let pcm = decode_xma(&st)?;
            let ch = st.channels as usize;
            let frames = xas::encode(&pcm, ch).ok()?;
            let blocks = audioframe::xas_blocks(&frames, u64::from(st.samples), ch as u64, st.rate).ok()?;
            if st.rate >= 1 << 18 || st.channels == 0 || st.channels > 64 || st.samples >= 1 << 30 {
                return None;
            }
            let header = (
                1u32 << 28 | 4 << 24 | (st.channels - 1) << 18 | st.rate,
                1u32 << 30 | st.samples,
            );
            let views: Vec<(u32, &[u8])> = blocks
                .iter()
                .map(|(k, d)| u32::try_from(*k).map(|k| (k, *d)))
                .collect::<Result<_, _>>()
                .ok()?;
            segs.push(Some(wave::write_sps(header, &views).ok()?));
        }
    }
    if !has_streamed {
        return None;
    }
    let word14 = if source == "bfbc2-xbox" { w.word14 } else { word14 };
    let outro = u32::try_from(w.outro).ok()?;
    let words = [w.flags_id, w.total, w.intro, w.channels, outro, word14];
    let view = |i: usize| segs.get(i).and_then(Option::as_ref).map(|s| (s.as_slice(), &[][..]));
    wave::write_wave_pc(&words, &[view(0), view(1), view(2)]).ok()
}

/// `audio.decode(b, source, streams)`: `(samples interleaved, channels, rate)`.
#[must_use]
pub fn decode(b: &[u8], source: &str, streams: &[Option<&[u8]>; 3]) -> Option<(Vec<i16>, usize, u32)> {
    let src = source_of(source)?;
    let w = wave::read_wave(b, src).ok()?;
    let mut out: Vec<i16> = Vec::new();
    let mut channels: Option<usize> = None;
    let mut rate = None;
    for i in 0..3 {
        if w.segments.get(i)?.is_none() {
            continue;
        }
        let st = segment_stream(&w, src, i, streams)?;
        rate = Some(st.rate);
        let pcm = match st.codec {
            3 => decode_xma(&st)?,
            4 => decode_xas(&st)?,
            _ => return None,
        };
        let ch = st.channels as usize;
        if channels.is_some_and(|c| c != ch) {
            return None; // np.vstack's ValueError
        }
        channels = Some(ch);
        out.extend(pcm);
    }
    Some((out, channels?, rate?))
}

/// Prefixes of BF1943's native soldier sound chains and waves in Xbox `levels-common-00.fbrb` (`CV12b`).
pub const BF1943_SOLDIER_SOUND_PREFIXES: &[&str] = &[
    "objects/soldiers/common/defaultsoldiersound",
    "sound/character/clothing/",
    "sound/character/fx/",
    "sound/character/death_screams/",
    "sound/character/equipment/parachute_activate",
    "sound/character/footsteps/ladder/climb_ladder",
    "sound/character/swim/swim_forward",
    "sound/maoism/bullet_impacts/bullet_impact_soldier_body",
    "sound/weapons/deploy/generic_deploy",
    "sound/weapons/deploy/generic_zoom_iron_sight",
];

/// Summary of a [`port_bf1943_soldier_sounds`] run (`CV12b`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SoldierSoundReport {
    /// Xbox `Wave` entries decoded from EA-XMA and re-encoded as PC EA-XAS.
    pub waves_converted: usize,
    /// Xbox `Wave` entries that failed conversion (skipped).
    pub waves_failed: usize,
    /// Soldier sound `.dbx` partitions copied/upgraded into the PC bundle.
    pub dbxs_copied: usize,
    /// Whether `Objects/Soldiers/Common/DefaultSoldierSound_Vietnam.dbx` was rewired to BF1943's chains.
    pub vietnam_rewired: bool,
    /// Wave partitions a ported chain references outside the prefixes, ported with it (BF43-FIX-14), by name.
    pub referenced_waves: Vec<String>,
    /// PC `.dbx` partitions whose references to a ported wave partition's lost instance were moved to its
    /// `WaveAsset` (BF43-FIX-14), by name.
    pub rewired_chains: Vec<String>,
}

/// A partition's primary instance GUID and all its instance GUIDs, lower-case (`None` if the `.dbx` does not read).
fn partition_instances(dbx: &[u8]) -> Option<(String, Vec<String>)> {
    let xml = crate::dbx::to_xml(dbx).ok()?.to_ascii_lowercase();
    let rest = &xml[xml.find("primaryinstance=\"")? + 17..];
    let primary = rest[..rest.find('"')?].to_owned();
    let mut all = Vec::new();
    let mut at = xml.as_str();
    while let Some(k) = at.find("<instance guid=\"") {
        at = &at[k + 16..];
        let Some(end) = at.find('"') else { break };
        all.push(at[..end].to_owned());
        at = &at[end..];
    }
    Some((primary, all))
}

/// Every `ref` in `xml` to an instance of `partition` that is not among `instances` moved to `primary` (case
/// ignored); the number moved.
fn retarget_refs(xml: &str, partition: &str, primary: &str, instances: &[String]) -> (String, usize) {
    let from = format!("{partition}/");
    let low = xml.to_ascii_lowercase();
    let mut out = String::with_capacity(xml.len());
    let mut at = 0usize;
    let mut moved = 0usize;
    while let Some(k) = low[at..].find(&from) {
        let g0 = at + k + from.len();
        let g1 = low[g0..].find('"').map_or(low.len(), |e| g0 + e);
        let guid = &low[g0..g1];
        out.push_str(&xml[at..g0]);
        if instances.iter().any(|i| i == guid) {
            out.push_str(&xml[g0..g1]);
        } else {
            out.push_str(primary);
            moved += 1;
        }
        at = g1;
    }
    out.push_str(&xml[at..]);
    (out, moved)
}

/// A ported wave partition: `(partition, primary instance, all instances)`, lower-case.
type PortedWave = (String, String, Vec<String>);

/// The partitions a `.dbx` references by path (`<partition>/<instance guid>`), lower-case, in first-seen order.
#[must_use]
pub fn referenced_partitions(dbx: &[u8]) -> Vec<String> {
    let Ok(xml) = crate::dbx::to_xml(dbx) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    let mut rest = xml.as_str();
    while let Some(i) = rest.find("ref=\"") {
        rest = &rest[i + 5..];
        let Some(end) = rest.find('"') else { break };
        if let Some((part, _guid)) = rest[..end].rsplit_once('/') {
            let p = part.to_ascii_lowercase();
            if !out.contains(&p) {
                out.push(p);
            }
        }
        rest = &rest[end..];
    }
    out
}

/// `name` lower-case with forward slashes, and the same without its extension (the partition).
fn key_and_partition(name: &str) -> (String, String) {
    let key = name.to_ascii_lowercase().replace('\\', "/");
    let part = key.rsplit_once('.').map_or_else(|| key.clone(), |(p, _)| p.to_owned());
    (key, part)
}

/// Returns `true` if `name` belongs to BF1943's native soldier sound chains (`CV12b`).
#[must_use]
pub fn is_bf1943_soldier_sound_entry(name: &str) -> bool {
    let low = name.to_ascii_lowercase().replace('\\', "/");
    BF1943_SOLDIER_SOUND_PREFIXES.iter().any(|p| low.starts_with(p))
}

/// Rewires `DefaultSoldierSound_Vietnam.dbx` XML so all soldier foley, sprint, freefall, and
/// bullet-impact chains point at BF1943's native ported sound partitions instead of Vietnam stand-ins.
#[must_use]
pub fn rewire_soldier_sound_xml(xml: &str) -> (String, usize) {
    const REPLACEMENTS: &[(&str, &str)] = &[
        (
            "sound/character/fx/free_fall_01/3b7aa1b0-ffca-4eb1-8f1e-f6866dff2c88",
            "sound/character/fx/freefall/a182dfcb-8d1e-48d3-a41c-77dc0045fd2f",
        ),
        (
            "sound/maoism/bullet_impacts/bullet_impact_soldier_body_vietnam/144db083-942f-47d2-8c7b-1bcc3ef65a4d",
            "sound/maoism/bullet_impacts/bullet_impact_soldier_body/4e448a56-a8d1-4135-a223-5bbc4d64e582",
        ),
    ];
    let mut out = xml.to_owned();
    let mut hits = 0usize;
    for &(old_ref, new_ref) in REPLACEMENTS {
        if out.contains(old_ref) {
            out = out.replace(old_ref, new_ref);
            hits += 1;
        }
    }
    // Ensure ClothesSound and SprintSound point at BF1943's native chains if they were null/empty
    for (field, target) in [
        (
            "ClothesSound",
            "sound/character/clothing/clothes_move/55232cad-302f-45f4-a794-ad8aec26fc45",
        ),
        (
            "SprintSound",
            "sound/character/clothing/clothes_sprint_common/49bfd43e-6f41-40d8-afa4-7601f26b5726",
        ),
    ] {
        let null_tag = format!("<ref name=\"{field}\" partitionGuid=\"null\" />");
        let empty_tag = format!("<ref name=\"{field}\" />");
        let filled = format!("<ref name=\"{field}\">{target}</ref>");
        if out.contains(&null_tag) {
            out = out.replace(&null_tag, &filled);
            hits += 1;
        } else if out.contains(&empty_tag) {
            out = out.replace(&empty_tag, &filled);
            hits += 1;
        }
    }
    (out, hits)
}

/// One Xbox entry into the PC bundle (a `Wave` converted to EA-XAS, a `.dbx` copied), replacing a same-named entry
/// (a *deleted* marker included); `false` when it is neither or its wave failed to convert.
fn port_entry(
    e: &crate::fbrb::BundleEntry,
    pc: &mut crate::fbrb::Bundle,
    existing: &mut std::collections::HashMap<String, usize>,
    rep: &mut SoldierSoundReport,
) -> bool {
    let key = key_and_partition(&e.name).0;
    let entry = if e.type_name == "Wave" {
        let Some(pc_wave) = convert(&e.data, "bf1943", &[None, None, None], 0) else {
            rep.waves_failed += 1;
            return false;
        };
        rep.waves_converted += 1;
        crate::fbrb::BundleEntry::new(e.name.clone(), "Wave", pc_wave)
    } else if std::path::Path::new(&key)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dbx"))
    {
        rep.dbxs_copied += 1;
        crate::fbrb::BundleEntry::new(e.name.clone(), e.type_name.clone(), e.data.clone())
    } else {
        return false;
    };
    if let Some(&idx) = existing.get(&key) {
        if let Some(slot) = pc.entries.get_mut(idx) {
            *slot = entry;
        }
    } else {
        existing.insert(key, pc.entries.len());
        pc.entries.push(entry);
    }
    true
}

/// Moves the references the PC partitions the port left in place make to a ported wave partition's instances that
/// the partition no longer holds onto its primary instance, the `WaveAsset` (BF43-FIX-14). Idempotent: it reads the
/// bundle as it is, so it also mends a bundle an earlier port left broken.
fn rewire_to_ported_waves(
    pc: &mut crate::fbrb::Bundle,
    ported: &std::collections::HashSet<String>,
    rep: &mut SoldierSoundReport,
) -> Result<(), String> {
    let is_dbx = |key: &str| {
        std::path::Path::new(key)
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dbx"))
    };
    let wave_parts: std::collections::HashSet<String> = pc
        .entries
        .iter()
        .filter(|e| e.type_name == "Wave" && !e.is_deleted())
        .map(|e| key_and_partition(&e.name).1)
        .filter(|p| ported.contains(p))
        .collect();
    let waves: Vec<PortedWave> = pc
        .entries
        .iter()
        .filter(|e| !e.is_deleted())
        .filter_map(|e| {
            let (key, part) = key_and_partition(&e.name);
            if !is_dbx(&key) || !wave_parts.contains(&part) {
                return None;
            }
            let (primary, all) = partition_instances(&e.data)?;
            Some((part, primary, all))
        })
        .collect();
    if waves.is_empty() {
        return Ok(());
    }
    for slot in &mut pc.entries {
        let (key, part) = key_and_partition(&slot.name);
        if slot.is_deleted() || ported.contains(&part) || !is_dbx(&key) {
            continue;
        }
        let low = slot.data.to_ascii_lowercase();
        if !waves.iter().any(|(p, _, _)| {
            low.windows(p.len() + 1)
                .any(|w| w.starts_with(p.as_bytes()) && w.ends_with(b"/"))
        }) {
            continue;
        }
        let Ok(mut xml) = crate::dbx::to_xml(&slot.data) else {
            continue;
        };
        let mut moved = 0usize;
        for (p, primary, all) in &waves {
            let (next, n) = retarget_refs(&xml, p, primary, all);
            xml = next;
            moved += n;
        }
        if moved > 0 {
            let (rebuilt, _) =
                crate::dbxedit::reimport(&xml, &slot.data).map_err(|err| format!("rewire {}: {err}", slot.name))?;
            slot.data = rebuilt;
            rep.rewired_chains.push(part);
        }
    }
    Ok(())
}

/// Ports BF1943's native soldier sound chains and EA-XMA waves from Xbox `levels-common-00.fbrb`
/// into a PC `ww2_common/level-00.fbrb` bundle, retiring the Vietnam soldier sound stand-in (`CV12b`), with every
/// wave partition those chains reference (BF43-FIX-14).
///
/// # Errors
/// Returns an error if XML reimport of `DefaultSoldierSound_Vietnam.dbx` fails.
pub fn port_bf1943_soldier_sounds(
    xbox_common: &crate::fbrb::Bundle,
    pc_ww2_common: &mut crate::fbrb::Bundle,
) -> Result<SoldierSoundReport, String> {
    let mut rep = SoldierSoundReport::default();
    let mut existing: std::collections::HashMap<String, usize> = pc_ww2_common
        .entries
        .iter()
        .enumerate()
        .map(|(i, e)| (e.name.to_ascii_lowercase().replace('\\', "/"), i))
        .collect();

    // the partitions the PC bundle holds live before the port (a *deleted* marker holds nothing)
    let pc_live: std::collections::HashSet<String> = pc_ww2_common
        .entries
        .iter()
        .filter(|e| !e.is_deleted())
        .map(|e| key_and_partition(&e.name).1)
        .collect();

    let mut ported: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut chains: Vec<&crate::fbrb::BundleEntry> = Vec::new();
    for e in &xbox_common.entries {
        if e.flags == 0 || !is_bf1943_soldier_sound_entry(&e.name) {
            continue;
        }
        if port_entry(e, pc_ww2_common, &mut existing, &mut rep) {
            let (key, part) = key_and_partition(&e.name);
            if std::path::Path::new(&key)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("dbx"))
            {
                chains.push(e);
            }
            ported.insert(part);
        }
    }

    // BF43-FIX-14: a ported chain's samplers name their waves by partition, and a wave outside the prefixes was left
    // behind (Parachute_Activate's loop and end waves: the engine read a null Wave and crashed when a soldier left a
    // vehicle in the air). Every wave partition a ported chain references, held by the Xbox bundle and not live in the
    // PC bundle, is ported with it.
    let mut xb_parts: std::collections::HashMap<String, Vec<&crate::fbrb::BundleEntry>> =
        std::collections::HashMap::new();
    for e in xbox_common.entries.iter().filter(|e| e.flags != 0) {
        xb_parts.entry(key_and_partition(&e.name).1).or_default().push(e);
    }
    for chain in chains {
        for part in referenced_partitions(&chain.data) {
            if ported.contains(&part) || pc_live.contains(&part) {
                continue;
            }
            let Some(entries) = xb_parts.get(&part) else {
                continue;
            };
            if !entries.iter().any(|e| e.type_name == "Wave") {
                continue;
            }
            for e in entries {
                port_entry(e, pc_ww2_common, &mut existing, &mut rep);
            }
            ported.insert(part.clone());
            rep.referenced_waves.push(part);
        }
    }

    // BF43-FIX-14: the PC partitions the port left in place still name a replaced partition's old instance (the PC
    // `Free_Fall_01` chain, which Wake's `DefaultSoldierSound_WW2` plays on a free fall, named the PC
    // `FreeFall_01_Wave`'s; BF1943's wave of that name has another instance, so the engine read a null Wave and
    // crashed when a soldier fell: off the LCVP on its carrier cradle, or dropped onto the carrier at spawn). Their
    // references move to the new instance, which is the same kind of asset under the same name.
    rewire_to_ported_waves(pc_ww2_common, &ported, &mut rep)?;

    // Rewire DefaultSoldierSound_Vietnam.dbx so all WW2 soldiers play BF1943's native soldier chains
    if let Some(&idx) = existing.get("objects/soldiers/common/defaultsoldiersound_vietnam.dbx")
        && let Some(slot) = pc_ww2_common.entries.get_mut(idx)
        && let Ok(xml) = crate::dbx::to_xml(&slot.data)
    {
        let (rewired, hits) = rewire_soldier_sound_xml(&xml);
        if hits > 0 {
            let (rebuilt, _) = crate::dbxedit::reimport(&rewired, &slot.data)
                .map_err(|err| format!("rewire DefaultSoldierSound_Vietnam.dbx: {err}"))?;
            slot.data = rebuilt;
            rep.vietnam_rewired = true;
        }
    }

    Ok(rep)
}

#[cfg(test)]
mod cv12b_tests {
    use super::*;
    use crate::dbx::{self, DbxFile, Element};
    use crate::fbrb::{Bundle, BundleEntry};

    /// A chain shaped like BF1943's `Parachute_Activate`: three wave map entries naming their waves by partition.
    fn parachute_chain() -> Result<Vec<u8>, dbx::DbxError> {
        let mut f = DbxFile::default();
        let mut items = Vec::new();
        for (guid, wave) in [
            (
                "19849C8E",
                "sound/character/equipment/parachute_activate_1_wave/b369f02a-7468-48e5-9449-f3fae3a2887e",
            ),
            (
                "A5508B0C",
                "sound/character/equipment/parachute_loop_1_wave/631d732c-f053-4203-aee0-7633eca0723a",
            ),
            (
                "81B788DC",
                "Sound/Character/Equipment/Parachute_End_1_Wave/7ea10408-9bc8-42a1-9e53-4c631ddb7a85",
            ),
        ] {
            let w = Element::text(&mut f, "field", &[("ref", wave), ("name", "Wave")], "");
            items.push(Element::container(
                &mut f,
                "instance",
                &[("guid", guid), ("type", "Audio.SamplerWaveMapEntry")],
                vec![w],
            ));
        }
        let local = Element::text(
            &mut f,
            "field",
            &[("ref", "07ac7e04-db62-46b6-a41b-bcd8699eb32c"), ("name", "G")],
            "",
        );
        items.push(Element::container(
            &mut f,
            "instance",
            &[("guid", "7E2CB8AB")],
            vec![local],
        ));
        let part = Element::container(&mut f, "partition", &[("guid", "4F2D7937")], items);
        f.roots.push(part);
        dbx::write(&f)
    }

    #[test]
    fn retarget_refs_moves_only_instances_the_partition_lacks() {
        let xml = r#"<field ref="Sound/Character/FX/FreeFall_01_Wave/51ED58B4-9AF4-4400-957D-FC39C3EE8F03" name="Wave" /><field ref="sound/character/fx/freefall_01_wave/18c876d4-ea77-4452-85e8-92c29b2c665e" name="Wave" /><field ref="sound/character/fx/freefall/a182dfcb-8d1e-48d3-a41c-77dc0045fd2f" name="X" />"#;
        let primary = "18c876d4-ea77-4452-85e8-92c29b2c665e";
        let (out, n) = retarget_refs(
            xml,
            "sound/character/fx/freefall_01_wave",
            primary,
            &[primary.to_owned()],
        );
        assert_eq!(n, 1);
        assert_eq!(out.matches(primary).count(), 2);
        assert!(out.contains("sound/character/fx/freefall/a182dfcb-8d1e-48d3-a41c-77dc0045fd2f"));
        // a second pass moves nothing
        assert_eq!(
            retarget_refs(
                &out,
                "sound/character/fx/freefall_01_wave",
                primary,
                &[primary.to_owned()]
            )
            .1,
            0
        );
    }

    #[test]
    fn referenced_partitions_names_each_external_partition_once() -> Result<(), dbx::DbxError> {
        assert_eq!(
            referenced_partitions(&parachute_chain()?),
            vec![
                "sound/character/equipment/parachute_activate_1_wave".to_owned(),
                "sound/character/equipment/parachute_loop_1_wave".to_owned(),
                "sound/character/equipment/parachute_end_1_wave".to_owned(),
            ]
        );
        assert_eq!(referenced_partitions(b"not a dbx"), Vec::<String>::new());
        Ok(())
    }

    /// BF43-FIX-14: the waves a ported chain references come with it, also outside the prefixes; a wave the PC bundle
    /// already holds live is kept, one behind a *deleted* marker is ported.
    #[test]
    fn port_brings_the_waves_a_chain_references() -> Result<(), Box<dyn std::error::Error>> {
        let wave_dbx =
            |n: &str| BundleEntry::new(format!("sound/character/equipment/{n}.dbx"), "<non-resource>", vec![1]);
        let xbox = Bundle {
            entries: vec![
                BundleEntry::new(
                    "sound/character/equipment/parachute_activate.dbx",
                    "<non-resource>",
                    parachute_chain()?,
                ),
                wave_dbx("parachute_activate_1_wave"),
                wave_dbx("parachute_loop_1_wave"),
                BundleEntry::new(
                    "Sound/Character/Equipment/Parachute_Loop_1_Wave.res",
                    "Wave",
                    vec![0; 8],
                ),
                wave_dbx("parachute_end_1_wave"),
                BundleEntry::new("Sound/Character/Equipment/Parachute_End_1_Wave.res", "Wave", vec![0; 8]),
            ],
            ..Bundle::default()
        };
        let mut pc = Bundle {
            entries: vec![
                BundleEntry::marker("sound/character/equipment/parachute_loop_1_wave.dbx"),
                BundleEntry::new(
                    "sound/character/equipment/parachute_end_1_wave.dbx",
                    "<non-resource>",
                    vec![2],
                ),
                BundleEntry::new("Sound/Character/Equipment/Parachute_End_1_Wave.res", "Wave", vec![3]),
            ],
            ..Bundle::default()
        };
        let rep = port_bf1943_soldier_sounds(&xbox, &mut pc)?;
        assert_eq!(
            rep.referenced_waves,
            vec!["sound/character/equipment/parachute_loop_1_wave".to_owned()]
        );
        let names: Vec<&str> = pc
            .entries
            .iter()
            .filter(|e| !e.is_deleted())
            .map(|e| e.name.as_str())
            .collect();
        assert!(names.contains(&"sound/character/equipment/parachute_loop_1_wave.dbx"));
        assert!(names.contains(&"sound/character/equipment/parachute_activate.dbx"));
        // the PC bundle's own end wave stays as it was
        let end = pc
            .entries
            .iter()
            .find(|e| e.name.ends_with("parachute_end_1_wave.dbx"))
            .ok_or("no end wave")?;
        assert_eq!(end.data, vec![2]);
        Ok(())
    }

    #[test]
    fn rewire_soldier_sound_replaces_vietnam_chains_with_bf1943() {
        let xml = concat!(
            "<ref name=\"FreeFallingSound\">sound/character/fx/free_fall_01/3b7aa1b0-ffca-4eb1-8f1e-f6866dff2c88</ref>\n",
            "<ref name=\"BulletImpactSound\">sound/maoism/bullet_impacts/bullet_impact_soldier_body_vietnam/144db083-942f-47d2-8c7b-1bcc3ef65a4d</ref>\n",
            "<ref name=\"ClothesSound\" />\n",
            "<ref name=\"SprintSound\" partitionGuid=\"null\" />\n",
        );
        let (out, hits) = rewire_soldier_sound_xml(xml);
        assert_eq!(hits, 4);
        assert!(out.contains("sound/character/fx/freefall/a182dfcb-8d1e-48d3-a41c-77dc0045fd2f"));
        assert!(
            out.contains("sound/maoism/bullet_impacts/bullet_impact_soldier_body/4e448a56-a8d1-4135-a223-5bbc4d64e582")
        );
        assert!(out.contains("sound/character/clothing/clothes_move/55232cad-302f-45f4-a794-ad8aec26fc45"));
        assert!(out.contains("sound/character/clothing/clothes_sprint_common/49bfd43e-6f41-40d8-afa4-7601f26b5726"));
        assert!(!out.contains("vietnam"));
    }

    #[test]
    fn bf1943_soldier_sound_entry_filter_matches_expected_chains() {
        assert!(is_bf1943_soldier_sound_entry(
            "Objects/Soldiers/Common/DefaultSoldierSound.dbx"
        ));
        assert!(is_bf1943_soldier_sound_entry(
            "Sound/Character/Clothing/Clothes_Movement_01_Wave.res"
        ));
        assert!(is_bf1943_soldier_sound_entry(
            "Sound/Character/FX/Sprint_Recovery_Breathing.dbx"
        ));
        assert!(!is_bf1943_soldier_sound_entry(
            "Sound/Weapons/Handheld/Vietnam/NAM_rif_M16A1.dbx"
        ));
    }
}
