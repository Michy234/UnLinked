use std::slice;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CapnpTimingSite {
    pub find_fn_off: usize,
    pub je_crash_off: usize,
    pub build_fn_off: usize,
    pub hz_field_off: usize,
    pub has_hz_field_off: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextSection {
    pub offset: usize,
    pub size: usize,
}

/// Locate the PE `.text` section inside raw file bytes (offline inspection).
pub fn find_text_section_in_bytes(bytes: &[u8]) -> Result<TextSection, String> {
    if bytes.len() < 0x40 || &bytes[0..2] != b"MZ" {
        return Err("Not a valid MZ/PE image".to_string());
    }
    let pe_off = read_u32(bytes, 0x3C)? as usize;
    if pe_off + 24 > bytes.len() || &bytes[pe_off..pe_off + 4] != b"PE\0\0" {
        return Err("Missing PE signature".to_string());
    }
    let num_sec = read_u16(bytes, pe_off + 6)? as usize;
    let opt_size = read_u16(bytes, pe_off + 20)? as usize;
    let sec_base = pe_off + 24 + opt_size;
    for i in 0..num_sec {
        let o = sec_base + i * 40;
        if o + 40 > bytes.len() {
            break;
        }
        let name = &bytes[o..o + 8];
        if name.starts_with(b".text\0") || name == b".text\0\0\0" {
            let raw_size = read_u32(bytes, o + 16)? as usize;
            let raw_ptr = read_u32(bytes, o + 20)? as usize;
            if raw_ptr + raw_size > bytes.len() {
                return Err(".text raw range exceeds file size".to_string());
            }
            return Ok(TextSection {
                offset: raw_ptr,
                size: raw_size,
            });
        }
    }
    Err(".text section not found in PE file".to_string())
}

/// Locate the loaded `.text` section inside a live in-memory module (`HMODULE`).
///
/// # Safety
/// Caller must pass a valid loaded PE base address whose headers and `.text` section remain mapped.
pub unsafe fn find_text_section_in_module(base: *const u8) -> Result<TextSection, String> {
    if base.is_null() {
        return Err("Null module base".to_string());
    }
    let dos = slice::from_raw_parts(base, 0x40);
    if &dos[0..2] != b"MZ" {
        return Err("Invalid MZ header in module".to_string());
    }
    let pe_off = read_u32(dos, 0x3C)? as usize;
    let pe = slice::from_raw_parts(base.add(pe_off), 24);
    if &pe[0..4] != b"PE\0\0" {
        return Err("Invalid PE header in module".to_string());
    }
    let num_sec = read_u16(pe, 6)? as usize;
    let opt_size = read_u16(pe, 20)? as usize;
    let sec_base = base.add(pe_off + 24 + opt_size);
    for i in 0..num_sec {
        let sec = slice::from_raw_parts(sec_base.add(i * 40), 40);
        if sec[0..8].starts_with(b".text\0") {
            let vsize = read_u32(sec, 8)? as usize;
            let vaddr = read_u32(sec, 12)? as usize;
            return Ok(TextSection {
                offset: vaddr,
                size: vsize,
            });
        }
    }
    Err(".text section not found in loaded module".to_string())
}

pub fn scan_pattern(haystack: &[u8], pattern: &[Option<u8>]) -> Vec<usize> {
    if pattern.is_empty() || haystack.len() < pattern.len() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    let end = haystack.len() - pattern.len();
    for i in 0..=end {
        let mut ok = true;
        for (j, want) in pattern.iter().enumerate() {
            if let Some(b) = want {
                if haystack[i + j] != *b {
                    ok = false;
                    break;
                }
            }
        }
        if ok {
            hits.push(i);
        }
    }
    hits
}

pub fn find_scalability_init_display(text: &[u8]) -> Vec<usize> {
    const LOOP_SIG: &[u8] = &[
        0x48, 0x8B, 0x8E, 0xE0, 0x00, 0x00, 0x00, // mov rcx, [rsi+0xE0]
        0x48, 0x8B, 0x86, 0xE8, 0x00, 0x00, 0x00, // mov rax, [rsi+0xE8]
        0x48, 0x3B, 0xC8, // cmp rcx, rax
        0x74, 0x68, // je +0x68 (No timing info)
    ];
    const PROLOGUE: &[u8] = &[
        0x48, 0x89, 0x5C, 0x24, 0x08, // mov [rsp+8], rbx
        0x48, 0x89, 0x74, 0x24, 0x10, // mov [rsp+10h], rsi
        0x57, // push rdi
        0x48, 0x83, 0xEC, 0x50, // sub rsp, 50h
    ];

    let loop_pat: Vec<Option<u8>> = LOOP_SIG.iter().map(|&b| Some(b)).collect();
    let mut out = Vec::new();
    for hit in scan_pattern(text, &loop_pat) {
        let start = hit.saturating_sub(0x160);
        if let Some(rel) = text[start..hit]
            .windows(PROLOGUE.len())
            .rposition(|w| w == PROLOGUE)
        {
            let fn_off = start + rel;
            if !out.contains(&fn_off) {
                out.push(fn_off);
            }
        }
    }
    out
}

pub fn find_capnp_timing_sites(text: &[u8]) -> Vec<CapnpTimingSite> {
    const LOOP_SIG: &[u8] = &[
        0x83, 0x78, 0x20, 0x20, // cmp dword ptr [rax+20h], 20h
        0x0F, 0x10, 0x00, // movups xmm0, [rax]
        0x0F, 0x10, 0x48, 0x10, // movups xmm1, [rax+10h]
        0x72, 0x09, // jb +9
        0x66, 0x48, 0x0F, 0x7E, 0xC9, // movq rcx, xmm1
        0x8B, 0x11, // mov edx, [rcx]
        0xEB, 0x03, // jmp +3
        0x41, 0x8B, 0xD7, // mov edx, r15d
        0x3B, 0xD6, // cmp edx, esi
        0x74, 0x09, // je +9 (found)
        0xFF, 0xC3, // inc ebx
        0x41, 0x3B, 0xDE, // cmp ebx, r14d
        0x74, 0x10, // je +10h (No timing info abort) -> index 34
        0xEB, 0xCA, // jmp -36h
    ];
    const FIND_PROLOGUE: &[u8] = &[
        0x48, 0x89, 0x5C, 0x24, 0x08, // mov [rsp+8], rbx
        0x48, 0x89, 0x74, 0x24, 0x10, // mov [rsp+10h], rsi
        0x48, 0x89, 0x7C, 0x24, 0x18, // mov [rsp+18h], rdi
        0x4C, 0x89, 0x64, 0x24, 0x20, // mov [rsp+20h], r12
    ];
    const BUILD_PROLOGUE: &[u8] = &[
        0x48, 0x89, 0x5C, 0x24, 0x10, // mov [rsp+10h], rbx
        0x48, 0x89, 0x74, 0x24, 0x18, // mov [rsp+18h], rsi
        0x57, // push rdi
        0x48, 0x81, 0xEC, 0xC0, 0x00, 0x00, 0x00, // sub rsp, 0C0h
    ];

    let loop_pat: Vec<Option<u8>> = LOOP_SIG.iter().map(|&b| Some(b)).collect();
    let mut out = Vec::new();

    for hit in scan_pattern(text, &loop_pat) {
        let je_crash_off = hit + 34;
        if text.get(je_crash_off..je_crash_off + 2) != Some(&[0x74, 0x10]) {
            continue;
        }
        let fstart = hit.saturating_sub(0x300);
        let Some(frel) = text[fstart..hit]
            .windows(FIND_PROLOGUE.len())
            .rposition(|w| w == FIND_PROLOGUE)
        else {
            continue;
        };
        let find_fn_off = fstart + frel;

        // Match: 80 B9 <has_off:u32> 00 0F 84 <rel32> 8B B1 <hz_off:u32>
        let Some((hz_field_off, has_hz_field_off)) = find_hz_field_offsets(&text[find_fn_off..hit])
        else {
            continue;
        };

        // Locate caller buildRefreshRateParams via E8 rel32 call to find_fn_off.
        let Some(call_off) = find_rel32_call(text, find_fn_off) else {
            continue;
        };
        let bstart = call_off.saturating_sub(0xA0);
        let Some(brel) = text[bstart..call_off]
            .windows(BUILD_PROLOGUE.len())
            .rposition(|w| w == BUILD_PROLOGUE)
        else {
            continue;
        };
        let build_fn_off = bstart + brel;

        out.push(CapnpTimingSite {
            find_fn_off,
            je_crash_off,
            build_fn_off,
            hz_field_off,
            has_hz_field_off,
        });
    }

    out
}

fn find_hz_field_offsets(body: &[u8]) -> Option<(usize, usize)> {
    // 80 B9 [4] 00 0F 84 [4] 8B B1 [4]  (19 bytes total)
    if body.len() < 19 {
        return None;
    }
    for i in 0..=body.len() - 19 {
        if body[i] == 0x80
            && body[i + 1] == 0xB9
            && body[i + 6] == 0x00
            && body[i + 7] == 0x0F
            && body[i + 8] == 0x84
            && body[i + 13] == 0x8B
            && body[i + 14] == 0xB1
        {
            let has_off = read_u32(body, i + 2).ok()? as usize;
            let hz_off = read_u32(body, i + 15).ok()? as usize;
            if has_off == hz_off + 4 {
                return Some((hz_off, has_off));
            }
        }
    }
    None
}

fn find_rel32_call(text: &[u8], target_off: usize) -> Option<usize> {
    if text.len() < 5 {
        return None;
    }
    for i in 0..=text.len() - 5 {
        if text[i] == 0xE8 {
            let disp = i32::from_le_bytes([text[i + 1], text[i + 2], text[i + 3], text[i + 4]]);
            let next_ip = (i + 5) as isize;
            if next_ip.wrapping_add(disp as isize) == target_off as isize {
                return Some(i);
            }
        }
    }
    None
}

pub fn find_disco_send_invite_accepted(text: &[u8]) -> Vec<usize> {
    let pattern: &[Option<u8>] = &[
        Some(0x40), Some(0x55), Some(0x53), Some(0x56), Some(0x57), // push rbp, rbx, rsi, rdi
        Some(0x41), Some(0x54), Some(0x41), Some(0x55), // push r12, r13
        Some(0x41), Some(0x56), Some(0x41), Some(0x57), // push r14, r15
        Some(0x48), Some(0x8D), Some(0x6C), Some(0x24), Some(0xB8), // lea rbp, [rsp-0x48]
        Some(0x48), Some(0x81), Some(0xEC), Some(0x48), Some(0x01), Some(0x00), Some(0x00), // sub rsp, 0x148
        Some(0x48), Some(0x8B), Some(0x05), None, None, None, None, // mov rax, [rip+cookie]
        Some(0x48), Some(0x33), Some(0xC4), // xor rax, rsp
        Some(0x48), Some(0x89), Some(0x45), Some(0x30), // mov [rbp+0x30], rax
        Some(0x4D), Some(0x8B), Some(0xE1), // mov r12, r9
        Some(0x4D), Some(0x8B), Some(0xE8), // mov r13, r8
        Some(0x8B), Some(0xFA), // mov edi, edx
        Some(0x89), Some(0x54), Some(0x24), Some(0x54), // mov [rsp+0x54], edx
        Some(0x4C), Some(0x8B), Some(0xF1), // mov r14, rcx
    ];
    scan_pattern(text, pattern)
}

pub fn find_disco_session_did_start_hz_assert(text: &[u8]) -> Vec<usize> {
    const SIG: &[u8] = &[
        0x48, 0x8B, 0x9C, 0x24, 0xE8, 0x01, 0x00, 0x00, // mov rbx, [rsp+0x1E8]
        0x80, 0x7B, 0x20, 0x00, // cmp byte ptr [rbx+0x20], 0
        0x0F, 0x84, 0x8F, 0x00, 0x00, 0x00, // je +0x8F
        0x48, 0x8B, 0xBC, 0x24, 0xE8, 0x00, 0x00, 0x00, // mov rdi, [rsp+0xE8]
        0x48, 0x8B, 0x0F, // mov rcx, [rdi]
        0x48, 0x8B, 0x01, // mov rax, [rcx]
        0x48, 0x8D, 0x94, 0x24, 0x78, 0x04, 0x00, 0x00, // lea rdx, [rsp+0x478]
        0xFF, 0x90, 0x98, 0x00, 0x00, 0x00, // call [rax+0x98]
        0x8B, 0x08, // mov ecx, [rax]
        0x39, 0x0B, // cmp [rbx], ecx
        0x0F, 0x85, // jne rel32 (6 bytes at +50..+56)
    ];
    let pat: Vec<Option<u8>> = SIG.iter().map(|&b| Some(b)).collect();
    scan_pattern(text, &pat)
        .into_iter()
        .filter(|&hit| hit + 56 <= text.len())
        .map(|hit| hit + 50)
        .collect()
}

pub fn find_disco_highwind_fps_cap(text: &[u8]) -> Vec<usize> {
    let pattern: &[Option<u8>] = &[
        Some(0xC3),                         // ret
        Some(0x8B), Some(0x4A), Some(0x1C), // mov ecx, [rdx+0x1C]
        Some(0x8D), Some(0x41), Some(0xFF), // lea eax, [rcx-1]
        Some(0x83), Some(0xF8), Some(0x77), // cmp eax, 0x77 (119 -> [1, 120])
        Some(0x76), Some(0x5C),             // jbe +0x5C (index +10..+12)
        Some(0x48), Some(0x8D), Some(0x05), None, None, None, None, // lea rax, [rip+...]
        Some(0x48), Some(0x89), Some(0x44), Some(0x24), Some(0x28), // mov [rsp+0x28], rax
    ];
    scan_pattern(text, pattern)
        .into_iter()
        .map(|hit| hit + 10)
        .collect()
}

pub fn find_disco_serialize_encoder_params(text: &[u8]) -> Vec<usize> {
    let pattern: &[Option<u8>] = &[
        Some(0x48), Some(0x89), Some(0x5C), Some(0x24), Some(0x08), // mov [rsp+8], rbx
        Some(0x55), Some(0x56), Some(0x57),                         // push rbp, rsi, rdi
        Some(0x41), Some(0x56), Some(0x41), Some(0x57),             // push r14, r15
        Some(0x48), Some(0x8D), Some(0x6C), Some(0x24), Some(0xA0), // lea rbp, [rsp-0x60]
        Some(0x48), Some(0x81), Some(0xEC), Some(0x60), Some(0x01), Some(0x00), Some(0x00), // sub rsp, 0x160
        Some(0x48), Some(0x8B), Some(0x05), None, None, None, None, // mov rax, [rip+cookie]
        Some(0x48), Some(0x33), Some(0xC4),                         // xor rax, rsp
        Some(0x48), Some(0x89), Some(0x45), Some(0x50),             // mov [rbp+0x50], rax
        Some(0x49), Some(0x8B), Some(0xF8),                         // mov rdi, r8
        Some(0x48), Some(0x8B), Some(0xF2),                         // mov rsi, rdx
        Some(0x48), Some(0x89), Some(0x54), Some(0x24), Some(0x28), // mov [rsp+0x28], rdx
    ];
    scan_pattern(text, pattern)
}

/// Locate `XrsTransportServer::sendGpuStreamChannelDidCreate` via the unique
/// call site inside `XrsTransportServer::setupGpuBufferStreamChannel`.
pub fn find_disco_send_gpu_stream_channel_did_create(text: &[u8]) -> Vec<usize> {
    let call_site_pat: &[Option<u8>] = &[
        Some(0x8B), Some(0x47), Some(0x10),                         // mov eax, [rdi+0x10]
        Some(0x89), Some(0x44), Some(0x24), Some(0x70),             // mov [rsp+0x70], eax
        Some(0x0F), Some(0xB6), Some(0x47), Some(0x70),             // movzx eax, byte ptr [rdi+0x70]
        Some(0x88), Some(0x44), Some(0x24), Some(0x74),             // mov [rsp+0x74], al
        Some(0x0F), Some(0xB6), Some(0x47), Some(0x72),             // movzx eax, byte ptr [rdi+0x72]
        Some(0x88), Some(0x44), Some(0x24), Some(0x75),             // mov [rsp+0x75], al
        Some(0x0F), Some(0x57), Some(0xC0),                         // xorps xmm0, xmm0
        Some(0xF3), Some(0x0F), Some(0x7F), Some(0x45), Some(0x80), // movdqu [rbp-0x80], xmm0
        Some(0x48), Some(0x8B), Some(0x86), Some(0x98), Some(0x02), Some(0x00), Some(0x00),
        Some(0x48), Some(0x85), Some(0xC0),
        Some(0x74), Some(0x04),
        Some(0xF0), Some(0xFF), Some(0x40), Some(0x08),
        Some(0x48), Some(0x8B), Some(0x86), Some(0x90), Some(0x02), Some(0x00), Some(0x00),
        Some(0x48), Some(0x89), Some(0x45), Some(0x80),
        Some(0x48), Some(0x8B), Some(0x86), Some(0x98), Some(0x02), Some(0x00), Some(0x00),
        Some(0x48), Some(0x89), Some(0x45), Some(0x88),
        Some(0x4C), Some(0x8D), Some(0x4C), Some(0x24), Some(0x58), // lea r9, [rsp+0x58]
        Some(0x4C), Some(0x8D), Some(0x45), Some(0x80),             // lea r8, [rbp-0x80]
        Some(0x41), Some(0x8B), Some(0xD5),                         // mov edx, r13d
        Some(0x48), Some(0x8B), Some(0xCE),                         // mov rcx, rsi
        Some(0xE8), None, None, None, None,                         // call sendGpuStreamChannelDidCreate
    ];
    const EXPECT_PROLOGUE: [u8; 20] = [
        0x48, 0x89, 0x5C, 0x24, 0x08, // mov [rsp+8], rbx
        0x48, 0x89, 0x74, 0x24, 0x10, // mov [rsp+0x10], rsi
        0x48, 0x89, 0x7C, 0x24, 0x20, // mov [rsp+0x20], rdi
        0x4C, 0x89, 0x44, 0x24, 0x18, // mov [rsp+0x18], r8
    ];
    let mut out = Vec::new();
    for hit in scan_pattern(text, call_site_pat) {
        let call_off = hit + call_site_pat.len() - 5;
        let rel = i32::from_le_bytes([
            text[call_off + 1],
            text[call_off + 2],
            text[call_off + 3],
            text[call_off + 4],
        ]);
        let next = (call_off + 5) as isize;
        let target = next.checked_add(rel as isize).unwrap_or(-1);
        if target >= 0 && (target as usize) + EXPECT_PROLOGUE.len() <= text.len() {
            let t = target as usize;
            if text[t..t + EXPECT_PROLOGUE.len()] == EXPECT_PROLOGUE && !out.contains(&t) {
                out.push(t);
            }
        }
    }
    out
}

/// Locate `ActiveSessionControl::configureInviteOkAfterScalabilityInit`'s
/// `InviteOk.refreshRate` write (`mov ecx, [rax]; mov [rbx+2Ch], ecx; ...`)
/// inside `RemoteHeadset.dll` (V2). Returns offsets of the 21-byte sequence.
pub fn find_v2_configure_invite_ok_refresh_write(text: &[u8]) -> Vec<usize> {
    const SIG: &[u8] = &[
        0x8B, 0x08,                         // mov ecx, dword ptr [rax]
        0x89, 0x4B, 0x2C,                   // mov dword ptr [rbx+2Ch], ecx
        0x48, 0x8B, 0x85, 0xF8, 0x01, 0x00, 0x00, // mov rax, qword ptr [rbp+1F8h]
        0x8B, 0x88, 0xBC, 0x01, 0x00, 0x00, // mov ecx, dword ptr [rax+1BCh]
        0x89, 0x4B, 0x30,                   // mov dword ptr [rbx+30h], ecx
    ];
    let pat: Vec<Option<u8>> = SIG.iter().map(|&b| Some(b)).collect();
    scan_pattern(text, &pat)
}

/// Scale packed (high_us << 16 | low_us) vsync microseconds from `orig_hz` to `target_hz`.
pub fn scale_packed_vsync_us(orig_packed: u32, orig_hz: u32, target_hz: u32) -> u32 {
    if target_hz == 0 {
        return orig_packed;
    }
    let low = orig_packed & 0xFFFF;
    let high = (orig_packed >> 16) & 0xFFFF;
    if low == 0 && high == 0 {
        return ((500_000.0 / (target_hz as f64)).round() as u32).clamp(1, 0xFFFF);
    }
    let ratio = if orig_hz > 0 {
        ((orig_hz as f64) / (target_hz as f64)).clamp(0.1, 4.0)
    } else {
        1.0
    };
    let scale_part = |v: u32| -> u32 {
        if v == 0 {
            0
        } else {
            ((v as f64) * ratio).round().clamp(1.0, 65535.0) as u32
        }
    };
    (scale_part(high) << 16) | scale_part(low)
}

fn read_u16(b: &[u8], off: usize) -> Result<u16, String> {
    let s = b
        .get(off..off + 2)
        .ok_or_else(|| format!("Unexpected EOF reading u16 at {off:#x}"))?;
    Ok(u16::from_le_bytes([s[0], s[1]]))
}

fn read_u32(b: &[u8], off: usize) -> Result<u32, String> {
    let s = b
        .get(off..off + 4)
        .ok_or_else(|| format!("Unexpected EOF reading u32 at {off:#x}"))?;
    Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    #[test]
    fn scales_packed_vsync_proportionally() {
        // low=8333, high=4166 at 120 Hz -> scaled to 207 Hz
        let orig = (4166u32 << 16) | 8333u32;
        let scaled = scale_packed_vsync_us(orig, 120, 207);
        let low = scaled & 0xFFFF;
        let high = scaled >> 16;
        assert!((4825..=4836).contains(&low), "unexpected low={low}");
        assert!((2410..=2420).contains(&high), "unexpected high={high}");

        // zero falls back to half-period microseconds
        let fallback = scale_packed_vsync_us(0, 120, 207);
        assert!((2410..=2420).contains(&fallback), "unexpected fallback={fallback}");
    }

    #[test]
    fn offline_scan_matches_installed_oculus_dlls() {
        let v2_path = [
            Path::new(r"C:\Program Files\Oculus\Support\oculus-runtime\server-plugins\RemoteHeadset.dll"),
            Path::new(r"F:\Meta Horizon\Support\oculus-runtime\server-plugins\RemoteHeadset.dll"),
        ]
        .into_iter()
        .find(|p| p.is_file());
        let v3_path = [
            Path::new(r"C:\Program Files\Oculus\Support\oculus-runtime\server-plugins\RemoteHeadsetDisco.dll"),
            Path::new(r"F:\Meta Horizon\Support\oculus-runtime\server-plugins\RemoteHeadsetDisco.dll"),
        ]
        .into_iter()
        .find(|p| p.is_file());
        let (Some(v2_path), Some(v3_path)) = (v2_path, v3_path) else {
            return;
        };

        let v2_bytes = fs::read(v2_path).expect("read RemoteHeadset.dll");
        let v2_text_sec = find_text_section_in_bytes(&v2_bytes).expect("v2 .text");
        let v2_text = &v2_bytes[v2_text_sec.offset..v2_text_sec.offset + v2_text_sec.size];

        let scal_v2 = find_scalability_init_display(v2_text);
        assert_eq!(scal_v2.len(), 1, "expected 1 ScalabilityManager site in V2, got {scal_v2:?}");

        let capnp_sites = find_capnp_timing_sites(v2_text);
        assert_eq!(capnp_sites.len(), 2, "expected 2 CapnProto timing sites in V2, got {capnp_sites:?}");
        for s in &capnp_sites {
            assert_eq!(&v2_text[s.je_crash_off..s.je_crash_off + 2], &[0x74, 0x10]);
            assert_eq!(s.has_hz_field_off, s.hz_field_off + 4);
        }
        let mut hz_offs: Vec<usize> = capnp_sites.iter().map(|s| s.hz_field_off).collect();
        hz_offs.sort_unstable();
        assert_eq!(hz_offs, vec![0x170, 0x3F0]);

        let assert_v2 = find_disco_session_did_start_hz_assert(v2_text);
        assert_eq!(assert_v2.len(), 1, "expected 1 sessionDidStart Hz assert in V2, got {assert_v2:?}");
        assert_eq!(&v2_text[assert_v2[0]..assert_v2[0] + 2], &[0x0F, 0x85]);

        let invite_v2 = find_v2_configure_invite_ok_refresh_write(v2_text);
        assert_eq!(invite_v2.len(), 1, "expected 1 configureInviteOk refreshRate write in V2, got {invite_v2:?}");

        let v3_bytes = fs::read(v3_path).expect("read RemoteHeadsetDisco.dll");
        let v3_text_sec = find_text_section_in_bytes(&v3_bytes).expect("v3 .text");
        let v3_text = &v3_bytes[v3_text_sec.offset..v3_text_sec.offset + v3_text_sec.size];

        let scal_v3 = find_scalability_init_display(v3_text);
        assert_eq!(scal_v3.len(), 1, "expected 1 ScalabilityManager site in V3, got {scal_v3:?}");

        let send_invite_v3 = find_disco_send_invite_accepted(v3_text);
        assert_eq!(send_invite_v3.len(), 1, "expected 1 sendSessionInviteAccepted site in V3, got {send_invite_v3:?}");

        let assert_v3 = find_disco_session_did_start_hz_assert(v3_text);
        assert_eq!(assert_v3.len(), 1, "expected 1 sessionDidStart Hz assert in V3, got {assert_v3:?}");
        assert_eq!(&v3_text[assert_v3[0]..assert_v3[0] + 2], &[0x0F, 0x85]);

        let fps_cap_v3 = find_disco_highwind_fps_cap(v3_text);
        assert_eq!(fps_cap_v3.len(), 1, "expected 1 highwind.ripc fps cap in V3, got {fps_cap_v3:?}");
        assert_eq!(&v3_text[fps_cap_v3[0]..fps_cap_v3[0] + 2], &[0x76, 0x5C]);

        let ser_enc_v3 = find_disco_serialize_encoder_params(v3_text);
        assert_eq!(
            ser_enc_v3.len(),
            1,
            "expected 1 IpcEncoderParamsMemcopyParser::serialize site in V3, got {ser_enc_v3:?}"
        );

        let gpu_create_v3 = find_disco_send_gpu_stream_channel_did_create(v3_text);
        assert_eq!(
            gpu_create_v3.len(),
            1,
            "expected 1 sendGpuStreamChannelDidCreate site in V3, got {gpu_create_v3:?}"
        );
    }
}
