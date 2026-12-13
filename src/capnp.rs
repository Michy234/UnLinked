use std::collections::BTreeMap;

#[derive(Debug, Clone, PartialEq)]
pub struct TimingEntry {
    pub hz: u32,
    pub t0: f64,
    pub t1: f64,
    pub vsync_us: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ParsedHmdConfig {
    pub seg0_words: usize,
    pub list_ptr_word: usize,
    pub display_hz_offset: Option<usize>,
    pub display_hz: Option<f32>,
    pub timings: Vec<TimingEntry>,
}

fn read_u32(b: &[u8], off: usize) -> Result<u32, String> {
    let slice = b
        .get(off..off + 4)
        .ok_or_else(|| format!("Unexpected EOF reading u32 at {off}"))?;
    Ok(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f32(b: &[u8], off: usize) -> Result<f32, String> {
    let slice = b
        .get(off..off + 4)
        .ok_or_else(|| format!("Unexpected EOF reading f32 at {off}"))?;
    Ok(f32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

fn read_f64(b: &[u8], off: usize) -> Result<f64, String> {
    let slice = b
        .get(off..off + 8)
        .ok_or_else(|| format!("Unexpected EOF reading f64 at {off}"))?;
    Ok(f64::from_le_bytes([
        slice[0], slice[1], slice[2], slice[3], slice[4], slice[5], slice[6], slice[7],
    ]))
}

fn sign_extend_30(v: u32) -> isize {
    if (v & (1 << 29)) != 0 {
        ((v as i32) - (1 << 30)) as isize
    } else {
        v as isize
    }
}

fn try_parse_timing_list(seg: &[u8], seg0_words: usize, list_ptr_word: usize) -> Option<Vec<TimingEntry>> {
    let lp_lo = read_u32(seg, list_ptr_word * 8).ok()?;
    let lp_hi = read_u32(seg, list_ptr_word * 8 + 4).ok()?;
    if (lp_lo & 3) != 1 {
        return None;
    }
    let elem_sz = lp_hi & 7;
    if elem_sz != 7 {
        return None;
    }
    let word_count = (lp_hi >> 3) as usize;
    let lp_off = sign_extend_30(lp_lo >> 2);
    let tag_word_i = (list_ptr_word as isize) + 1 + lp_off;
    if tag_word_i < 0 || (tag_word_i as usize) >= seg0_words {
        return None;
    }
    let tag_word = tag_word_i as usize;
    let tag_lo = read_u32(seg, tag_word * 8).ok()?;
    let tag_hi = read_u32(seg, tag_word * 8 + 4).ok()?;
    if (tag_lo & 3) != 0 {
        return None;
    }
    let elem_count = (tag_lo >> 2) as usize;
    let e_data_w = (tag_hi & 0xFFFF) as usize;
    let e_ptr_w = (tag_hi >> 16) as usize;
    if elem_count == 0 || e_data_w != 1 || e_ptr_w != 2 {
        return None;
    }
    let stride = e_data_w + e_ptr_w;
    if word_count != elem_count * stride {
        return None;
    }

    let mut entries = Vec::with_capacity(elem_count);
    for idx in 0..elem_count {
        let ew = tag_word + 1 + idx * stride;
        if ew + stride > seg0_words {
            return None;
        }
        let hz = read_u32(seg, ew * 8).ok()?;
        if !(45..=240).contains(&hz) {
            return None;
        }

        let p0_lo = read_u32(seg, (ew + 1) * 8).ok()?;
        let p0_hi = read_u32(seg, (ew + 1) * 8 + 4).ok()?;
        if (p0_lo & 3) != 0 || (p0_hi & 0xFFFF) < 2 {
            return None;
        }
        let t_word_i = ((ew + 1) as isize) + 1 + sign_extend_30(p0_lo >> 2);
        if t_word_i < 0 || (t_word_i as usize) + 2 > seg0_words {
            return None;
        }
        let t_word = t_word_i as usize;
        let t0 = read_f64(seg, t_word * 8).ok()?;
        let t1 = read_f64(seg, (t_word + 1) * 8).ok()?;
        if !t0.is_finite() || !t1.is_finite() || !(0.0..=2.0).contains(&t0) || !(0.0..=2.0).contains(&t1) {
            return None;
        }

        let p1_lo = read_u32(seg, (ew + 2) * 8).ok()?;
        let p1_hi = read_u32(seg, (ew + 2) * 8 + 4).ok()?;
        if (p1_lo & 3) != 0 || (p1_hi & 0xFFFF) < 1 {
            return None;
        }
        let v_word_i = ((ew + 2) as isize) + 1 + sign_extend_30(p1_lo >> 2);
        if v_word_i < 0 || (v_word_i as usize) + 1 > seg0_words {
            return None;
        }
        let v_word = v_word_i as usize;
        let vsync_us = read_u32(seg, v_word * 8).ok()?;

        let expected_us = 500_000.0 / (hz as f64);
        let ratio = (vsync_us as f64) / expected_us;
        if !(0.85..=1.15).contains(&ratio) {
            return None;
        }

        entries.push(TimingEntry {
            hz,
            t0,
            t1,
            vsync_us,
        });
    }

    Some(entries)
}

pub fn parse_xrs_hmdconfig(blob: &[u8]) -> Result<ParsedHmdConfig, String> {
    if blob.len() < 16 {
        return Err("xrs-hmdconfig buffer is too small".to_string());
    }
    let seg_cnt_minus_1 = read_u32(blob, 0)?;
    if seg_cnt_minus_1 != 0 {
        return Err(format!(
            "Unsupported multi-segment Cap'n Proto message (segments={})",
            seg_cnt_minus_1 + 1
        ));
    }
    let seg0_words = read_u32(blob, 4)? as usize;
    let expected_len = 8 + seg0_words * 8;
    if blob.len() != expected_len {
        return Err(format!(
            "xrs-hmdconfig size mismatch: {} vs expected {}",
            blob.len(),
            expected_len
        ));
    }

    let seg = &blob[8..];
    let w0_lo = read_u32(seg, 0)?;
    let w0_hi = read_u32(seg, 4)?;
    if (w0_lo & 3) != 0 {
        return Err("Invalid Cap'n Proto root pointer".to_string());
    }
    let root_word = ((1isize) + sign_extend_30(w0_lo >> 2)) as usize;
    let root_ptr_words = (w0_hi >> 16) as usize;
    let root_data_words = (w0_hi & 0xFFFF) as usize;
    let root_ptr0 = root_word + root_data_words;
    if root_ptr_words < 1 || root_ptr0 >= seg0_words {
        return Err("Missing HmdDescription root pointer".to_string());
    }

    let d_lo = read_u32(seg, root_ptr0 * 8)?;
    let d_hi = read_u32(seg, root_ptr0 * 8 + 4)?;
    if (d_lo & 3) != 0 {
        return Err("Invalid HmdDescription struct pointer".to_string());
    }
    let desc_word = ((root_ptr0 as isize) + 1 + sign_extend_30(d_lo >> 2)) as usize;
    let desc_data_words = (d_hi & 0xFFFF) as usize;
    let desc_ptr_words = (d_hi >> 16) as usize;
    let ptr_start = desc_word + desc_data_words;
    let ptr_end = (ptr_start + desc_ptr_words).min(seg0_words);

    let mut found: Option<(usize, Vec<TimingEntry>)> = None;
    for candidate_word in ptr_start..ptr_end {
        if let Some(entries) = try_parse_timing_list(seg, seg0_words, candidate_word) {
            found = Some((candidate_word, entries));
            break;
        }
    }

    let (list_ptr_word, timings) =
        found.ok_or_else(|| "Could not locate timings composite list in xrs-hmdconfig".to_string())?;

    let (display_hz_offset, display_hz) = if blob.len() >= 0x0058 {
        let val = read_f32(blob, 0x0054)?;
        let matches_timing = val.is_finite()
            && timings
                .iter()
                .any(|t| ((t.hz as f32) - val).abs() < 1.5);
        if matches_timing {
            (Some(0x0054), Some(val))
        } else {
            (None, None)
        }
    } else {
        (None, None)
    };

    Ok(ParsedHmdConfig {
        seg0_words,
        list_ptr_word,
        display_hz_offset,
        display_hz,
        timings,
    })
}

fn pack_struct_ptr(off_words: isize, data_w: u16, ptr_w: u16) -> [u8; 8] {
    let mut out = [0u8; 8];
    let lo = (((off_words as i32) & 0x3FFF_FFFF) as u32) << 2;
    out[0..4].copy_from_slice(&lo.to_le_bytes());
    out[4..6].copy_from_slice(&data_w.to_le_bytes());
    out[6..8].copy_from_slice(&ptr_w.to_le_bytes());
    out
}

pub fn extend_xrs_hmdconfig(orig: &[u8], target_rates: &[u32]) -> Result<Vec<u8>, String> {
    let parsed = parse_xrs_hmdconfig(orig)?;
    let fallback_ratios = parsed
        .timings
        .last()
        .map(|t| (t.t0, t.t1))
        .unwrap_or((0.7, 0.65));

    let mut by_hz: BTreeMap<u32, TimingEntry> = BTreeMap::new();
    for t in &parsed.timings {
        by_hz.insert(t.hz, t.clone());
    }
    for &hz in target_rates {
        if (45..=240).contains(&hz) {
            by_hz.entry(hz).or_insert_with(|| TimingEntry {
                hz,
                t0: fallback_ratios.0,
                t1: fallback_ratios.1,
                vsync_us: (500_000.0 / (hz as f64)).round() as u32,
            });
        }
    }

    let final_entries: Vec<TimingEntry> = by_hz.into_values().collect();
    let count = final_entries.len();
    let base_word = parsed.seg0_words;
    let extra_words = 1 + count * 6;
    let new_seg0_words = base_word + extra_words;

    let mut out = orig.to_vec();
    out.resize(8 + new_seg0_words * 8, 0);

    // Tag word at base_word: struct list element count + (dataWords=1, ptrWords=2)
    let tag_byte = 8 + base_word * 8;
    let tag_lo = ((count as u32) << 2) | 0;
    out[tag_byte..tag_byte + 4].copy_from_slice(&tag_lo.to_le_bytes());
    out[tag_byte + 4..tag_byte + 6].copy_from_slice(&1u16.to_le_bytes());
    out[tag_byte + 6..tag_byte + 8].copy_from_slice(&2u16.to_le_bytes());

    let elem_start_word = base_word + 1;
    let sub_start_word = elem_start_word + count * 3;
    for (i, entry) in final_entries.iter().enumerate() {
        let ew = elem_start_word + i * 3;
        let sub_base = sub_start_word + i * 3;

        let ew_byte = 8 + ew * 8;
        out[ew_byte..ew_byte + 4].copy_from_slice(&entry.hz.to_le_bytes());
        out[ew_byte + 4..ew_byte + 8].copy_from_slice(&0u32.to_le_bytes());

        let off0 = (sub_base as isize) - ((ew + 1) as isize) - 1;
        let p0 = pack_struct_ptr(off0, 2, 0);
        out[8 + (ew + 1) * 8..8 + (ew + 2) * 8].copy_from_slice(&p0);

        let off1 = ((sub_base + 2) as isize) - ((ew + 2) as isize) - 1;
        let p1 = pack_struct_ptr(off1, 1, 0);
        out[8 + (ew + 2) * 8..8 + (ew + 3) * 8].copy_from_slice(&p1);

        let sub_byte = 8 + sub_base * 8;
        out[sub_byte..sub_byte + 8].copy_from_slice(&entry.t0.to_le_bytes());
        out[sub_byte + 8..sub_byte + 16].copy_from_slice(&entry.t1.to_le_bytes());
        out[sub_byte + 16..sub_byte + 20].copy_from_slice(&entry.vsync_us.to_le_bytes());
        out[sub_byte + 20..sub_byte + 24].copy_from_slice(&0u32.to_le_bytes());
    }

    // Update segment 0 word count
    out[4..8].copy_from_slice(&(new_seg0_words as u32).to_le_bytes());

    // Update composite list pointer in HmdDescription
    let list_ptr_byte = 8 + parsed.list_ptr_word * 8;
    let lp_off = (base_word as isize) - (parsed.list_ptr_word as isize) - 1;
    let lp_lo = ((((lp_off as i32) & 0x3FFF_FFFF) as u32) << 2) | 1;
    let lp_hi = (((count * 3) as u32) << 3) | 7;
    out[list_ptr_byte..list_ptr_byte + 4].copy_from_slice(&lp_lo.to_le_bytes());
    out[list_ptr_byte + 4..list_ptr_byte + 8].copy_from_slice(&lp_hi.to_le_bytes());

    if let Some(off) = parsed.display_hz_offset {
        if let Some(max_hz) = final_entries.last().map(|e| e.hz as f32) {
            out[off..off + 4].copy_from_slice(&max_hz.to_le_bytes());
        }
    }

    // Re-parse to verify structural integrity before returning
    let reparsed = parse_xrs_hmdconfig(&out)?;
    if reparsed.timings.len() != final_entries.len() {
        return Err("Verification failed: extended timing count mismatch".to_string());
    }

    Ok(out)
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xFFFF_FFFF;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut archive = Vec::new();
    let mut central_dir = Vec::new();
    let dos_time: u16 = 0;
    let dos_date: u16 = (2026 - 1980) << 9 | (1 << 5) | 1;

    for &(name, data) in entries {
        let name_bytes = name.as_bytes();
        let crc = crc32_ieee(data);
        let size = data.len() as u32;
        let local_offset = archive.len() as u32;

        // Local file header (30 bytes + name)
        archive.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        archive.extend_from_slice(&20u16.to_le_bytes()); // version needed
        archive.extend_from_slice(&0u16.to_le_bytes());  // flags
        archive.extend_from_slice(&0u16.to_le_bytes());  // method 0 = store
        archive.extend_from_slice(&dos_time.to_le_bytes());
        archive.extend_from_slice(&dos_date.to_le_bytes());
        archive.extend_from_slice(&crc.to_le_bytes());
        archive.extend_from_slice(&size.to_le_bytes());
        archive.extend_from_slice(&size.to_le_bytes());
        archive.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        archive.extend_from_slice(&0u16.to_le_bytes()); // extra len
        archive.extend_from_slice(name_bytes);
        archive.extend_from_slice(data);

        // Central directory header (46 bytes + name)
        central_dir.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central_dir.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central_dir.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes());
        central_dir.extend_from_slice(&dos_time.to_le_bytes());
        central_dir.extend_from_slice(&dos_date.to_le_bytes());
        central_dir.extend_from_slice(&crc.to_le_bytes());
        central_dir.extend_from_slice(&size.to_le_bytes());
        central_dir.extend_from_slice(&size.to_le_bytes());
        central_dir.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central_dir.extend_from_slice(&0u16.to_le_bytes()); // internal attr
        let ext_attr: u32 = if name.ends_with('/') { 0x10 } else { 0 };
        central_dir.extend_from_slice(&ext_attr.to_le_bytes());
        central_dir.extend_from_slice(&local_offset.to_le_bytes());
        central_dir.extend_from_slice(name_bytes);
    }

    let cd_offset = archive.len() as u32;
    let cd_size = central_dir.len() as u32;
    let count = entries.len() as u16;
    archive.extend_from_slice(&central_dir);

    // End of central directory (22 bytes)
    archive.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive.extend_from_slice(&count.to_le_bytes());
    archive.extend_from_slice(&count.to_le_bytes());
    archive.extend_from_slice(&cd_size.to_le_bytes());
    archive.extend_from_slice(&cd_offset.to_le_bytes());
    archive.extend_from_slice(&0u16.to_le_bytes());
    archive
}

const MAGISK_UPDATER_SCRIPT: &[u8] = b"#MAGISK\n";
const MAGISK_UPDATE_BINARY: &[u8] = b"#!/sbin/sh\n\
# Magisk module installer stub.\n\
umask 022\n\
ui_print() { echo \"$1\"; }\n\
require_new_magisk() { ui_print \"Please install Magisk v20.4+\"; exit 1; }\n\
OUTFD=$2\n\
ZIPFILE=$3\n\
mount /data 2>/dev/null\n\
[ -f /data/adb/magisk/util_functions.sh ] || require_new_magisk\n\
. /data/adb/magisk/util_functions.sh\n\
[ $MAGISK_VER_CODE -lt 20400 ] && require_new_magisk\n\
install_module\n\
exit 0\n";

pub fn build_magisk_module_zip(
    id: &str,
    name: &str,
    version: &str,
    description: &str,
    device_code: &str,
    xrs_bytes: &[u8],
) -> Vec<u8> {
    let module_prop = format!(
        "id={id}\nname={name}\nversion={version}\nversionCode=1\nauthor=UnLinked\ndescription={description}\n"
    );
    let customize_sh = format!(
        "[ \"$(getprop ro.product.device)\" = \"{device_code}\" ] || abort \"  ! expected {device_code}, aborting\"\n\
ui_print \"  {name}: reboot to apply.\"\n"
    );
    let entries: [(&str, &[u8]); 7] = [
        ("META-INF/com/google/android/updater-script", MAGISK_UPDATER_SCRIPT),
        ("META-INF/com/google/android/update-binary", MAGISK_UPDATE_BINARY),
        ("module.prop", module_prop.as_bytes()),
        ("customize.sh", customize_sh.as_bytes()),
        ("system/", &[]),
        ("system/etc/", &[]),
        ("system/etc/xrs-hmdconfig.capnp.bin", xrs_bytes),
    ];
    build_stored_zip(&entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    const Q1_ORIG: &[u8] = include_bytes!("../quest1_module/xrs-hmdconfig.capnp.bin.orig");

    #[test]
    fn quest1_extension_matches_reference_layout() {
        let out = extend_xrs_hmdconfig(Q1_ORIG, &[72, 90, 104]).unwrap();
        assert_eq!(out.len(), 712);
        let parsed = parse_xrs_hmdconfig(&out).unwrap();
        assert_eq!(parsed.display_hz, Some(104.0));
        assert_eq!(
            parsed
                .timings
                .iter()
                .map(|t| (t.hz, t.vsync_us))
                .collect::<Vec<_>>(),
            vec![(72, 6944), (90, 5556), (104, 4808)]
        );
    }

    #[test]
    fn quest_pro_overclock_extension_adds_all_rates() {
        let out = extend_xrs_hmdconfig(
            Q1_ORIG,
            &[72, 80, 90, 100, 110, 120, 144, 165, 180],
        )
        .unwrap();
        let parsed = parse_xrs_hmdconfig(&out).unwrap();
        let got: Vec<(u32, u32)> = parsed.timings.iter().map(|t| (t.hz, t.vsync_us)).collect();
        assert_eq!(
            got,
            vec![
                (72, 6944),
                (80, 6250),
                (90, 5556),
                (100, 5000),
                (110, 4545),
                (120, 4167),
                (144, 3472),
                (165, 3030),
                (180, 2778),
            ]
        );
    }

    #[test]
    fn builds_valid_magisk_zip_archive() {
        let xrs = extend_xrs_hmdconfig(Q1_ORIG, &[72, 90, 120, 165, 180]).unwrap();
        let zip = build_magisk_module_zip(
            "qpro_link_oc",
            "Quest Pro Meta Link OC HMD Config",
            "v1.0",
            "Extends xrs-hmdconfig timings",
            "seacliff",
            &xrs,
        );
        assert!(zip.starts_with(b"PK\x03\x04"));
        let eocd = &zip[zip.len() - 22..];
        assert_eq!(&eocd[0..4], b"PK\x05\x06");
        let total_entries = u16::from_le_bytes([eocd[10], eocd[11]]);
        assert_eq!(total_entries, 7);
    }
}
