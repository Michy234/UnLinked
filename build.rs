use std::env;
use std::fs;
use std::path::PathBuf;

fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_i16(buf: &mut Vec<u8>, v: i16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_dir(buf: &mut Vec<u8>, id_count: u16) {
    push_u32(buf, 0); // Characteristics
    push_u32(buf, 0); // TimeDateStamp
    push_u16(buf, 0); // MajorVersion
    push_u16(buf, 0); // MinorVersion
    push_u16(buf, 0); // NumberOfNamedEntries
    push_u16(buf, id_count);
}

fn push_dir_entry(buf: &mut Vec<u8>, id: u32, offset_or_subdir: u32) {
    push_u32(buf, id);
    push_u32(buf, offset_or_subdir);
}

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=assets/icon.png");
    println!("cargo:rerun-if-changed=assets/icon_dark.png");
    println!("cargo:rerun-if-changed=assets/icon_light.png");
    println!("cargo:rerun-if-changed=assets/quest1.png");
    println!("cargo:rerun-if-changed=assets/questpro.png");
    println!("cargo:rerun-if-changed=assets/quest3.png");
    println!("cargo:rerun-if-changed=quest1_module/q1_link_104hz.zip");
    println!("cargo:rerun-if-changed=hook/Cargo.toml");
    println!("cargo:rerun-if-changed=hook/src/lib.rs");
    println!("cargo:rerun-if-changed=hook/src/detour.rs");
    println!("cargo:rerun-if-changed=hook/src/scanner.rs");
    println!("cargo:rerun-if-env-changed=UNLINKED_HOOK_DLL");
    println!("cargo:rerun-if-env-changed=LINKPRED_HOOK_DLL");
    println!("cargo:rerun-if-changed=linkpred/build/Release/LinkPredHook.dll");
    println!("cargo:rerun-if-changed=../build/Release/LinkPredHook.dll");

    let ico_bytes = fs::read("assets/icon.ico").expect("assets/icon.ico not found");
    assert!(ico_bytes.len() >= 6, "icon.ico too small");
    let res_type = u16::from_le_bytes([ico_bytes[2], ico_bytes[3]]);
    let count = u16::from_le_bytes([ico_bytes[4], ico_bytes[5]]) as usize;
    assert_eq!(res_type, 1, "icon.ico must be type 1");
    assert!(count > 0 && ico_bytes.len() >= 6 + count * 16, "invalid icon.ico directory");

    let mut group_icon = Vec::with_capacity(6 + count * 14);
    group_icon.extend_from_slice(&ico_bytes[0..6]);

    let mut payloads: Vec<(u32, u16, Vec<u8>)> = Vec::with_capacity(count + 1);
    for i in 0..count {
        let base = 6 + i * 16;
        let bytes_in_res = u32::from_le_bytes([
            ico_bytes[base + 8],
            ico_bytes[base + 9],
            ico_bytes[base + 10],
            ico_bytes[base + 11],
        ]) as usize;
        let img_offset = u32::from_le_bytes([
            ico_bytes[base + 12],
            ico_bytes[base + 13],
            ico_bytes[base + 14],
            ico_bytes[base + 15],
        ]) as usize;
        let img_data = ico_bytes[img_offset..img_offset + bytes_in_res].to_vec();
        let icon_id = (i + 1) as u16;
        group_icon.extend_from_slice(&ico_bytes[base..base + 12]);
        push_u16(&mut group_icon, icon_id);
        payloads.push((3, icon_id, img_data)); // RT_ICON = 3
    }
    payloads.push((14, 1, group_icon)); // RT_GROUP_ICON = 14

    // Layout .rsrc section:
    // Root dir: 16 + 2 * 8 = 32 bytes (types 3 and 14)
    // Type 3 dir (RT_ICON): 16 + count * 8 bytes
    // Type 14 dir (RT_GROUP_ICON): 16 + 1 * 8 = 24 bytes
    // Lang dirs: (count + 1) * (16 + 8) = (count + 1) * 24 bytes
    // Data entries: (count + 1) * 16 bytes
    // Raw data blobs (4-byte aligned)
    let root_off = 0usize;
    let type3_off = root_off + 16 + 2 * 8;
    let type14_off = type3_off + 16 + count * 8;
    let lang_base_off = type14_off + 16 + 8;
    let data_entry_base_off = lang_base_off + (count + 1) * 24;
    let blob_base_off = data_entry_base_off + (count + 1) * 16;

    let mut rsrc = Vec::new();
    // 1. Root dir (types sorted ascending: 3, 14)
    push_dir(&mut rsrc, 2);
    push_dir_entry(&mut rsrc, 3, 0x8000_0000 | (type3_off as u32));
    push_dir_entry(&mut rsrc, 14, 0x8000_0000 | (type14_off as u32));

    // 2. RT_ICON dir (IDs 1..=count)
    push_dir(&mut rsrc, count as u16);
    for i in 0..count {
        let lang_off = lang_base_off + i * 24;
        push_dir_entry(&mut rsrc, (i + 1) as u32, 0x8000_0000 | (lang_off as u32));
    }

    // 3. RT_GROUP_ICON dir (ID 1)
    push_dir(&mut rsrc, 1);
    let grp_lang_off = lang_base_off + count * 24;
    push_dir_entry(&mut rsrc, 1, 0x8000_0000 | (grp_lang_off as u32));

    // 4. Language directories (0x0409 = en-US)
    for idx in 0..=count {
        let entry_off = data_entry_base_off + idx * 16;
        push_dir(&mut rsrc, 1);
        push_dir_entry(&mut rsrc, 0x0409, entry_off as u32);
    }

    // 5. Data entries + compute blob offsets
    assert_eq!(rsrc.len(), data_entry_base_off);
    let mut cur_blob_off = blob_base_off;
    let mut blob_offsets = Vec::with_capacity(payloads.len());
    let mut reloc_offsets = Vec::with_capacity(payloads.len());
    for (idx, (_, _, data)) in payloads.iter().enumerate() {
        let reloc_off = data_entry_base_off + idx * 16;
        reloc_offsets.push(reloc_off as u32);
        blob_offsets.push(cur_blob_off as u32);
        push_u32(&mut rsrc, 0); // OffsetToData filled via IMAGE_REL_AMD64_ADDR32NB
        push_u32(&mut rsrc, data.len() as u32);
        push_u32(&mut rsrc, 0); // CodePage
        push_u32(&mut rsrc, 0); // Reserved
        let padded = (data.len() + 3) & !3;
        cur_blob_off += padded;
    }

    // 6. Data payloads (4-byte aligned)
    assert_eq!(rsrc.len(), blob_base_off);
    for (_, _, data) in &payloads {
        rsrc.extend_from_slice(data);
        while rsrc.len() % 4 != 0 {
            rsrc.push(0);
        }
    }

    let raw_off = 20u32 + 40u32;
    let reloc_ptr = raw_off + (rsrc.len() as u32);
    let sym_ptr = reloc_ptr + (reloc_offsets.len() as u32) * 10;

    let mut obj = Vec::new();
    // IMAGE_FILE_HEADER (x86_64)
    push_u16(&mut obj, 0x8664); // Machine: IMAGE_FILE_MACHINE_AMD64
    push_u16(&mut obj, 1);      // NumberOfSections
    push_u32(&mut obj, 0);      // TimeDateStamp
    push_u32(&mut obj, sym_ptr);
    push_u32(&mut obj, blob_offsets.len() as u32); // NumberOfSymbols
    push_u16(&mut obj, 0);      // SizeOfOptionalHeader
    push_u16(&mut obj, 0);      // Characteristics

    // IMAGE_SECTION_HEADER (.rsrc)
    obj.extend_from_slice(b".rsrc\0\0\0");
    push_u32(&mut obj, 0);                    // VirtualSize
    push_u32(&mut obj, 0);                    // VirtualAddress
    push_u32(&mut obj, rsrc.len() as u32);    // SizeOfRawData
    push_u32(&mut obj, raw_off);              // PointerToRawData
    push_u32(&mut obj, reloc_ptr);            // PointerToRelocations
    push_u32(&mut obj, 0);                    // PointerToLinenumbers
    push_u16(&mut obj, reloc_offsets.len() as u16); // NumberOfRelocations
    push_u16(&mut obj, 0);                    // NumberOfLinenumbers
    push_u32(&mut obj, 0x4000_0040);          // IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ

    // Section bytes
    assert_eq!(obj.len(), raw_off as usize);
    obj.extend_from_slice(&rsrc);

    // Relocations (IMAGE_REL_AMD64_ADDR32NB = 3)
    assert_eq!(obj.len(), reloc_ptr as usize);
    for (sym_idx, &va) in reloc_offsets.iter().enumerate() {
        push_u32(&mut obj, va);
        push_u32(&mut obj, sym_idx as u32);
        push_u16(&mut obj, 3); // IMAGE_REL_AMD64_ADDR32NB
    }

    // Symbol table (one static symbol per resource blob inside .rsrc)
    assert_eq!(obj.len(), sym_ptr as usize);
    for (idx, &blob_off) in blob_offsets.iter().enumerate() {
        let sym_name = format!("rs{:06}", idx);
        obj.extend_from_slice(&sym_name.as_bytes()[..8]);
        push_u32(&mut obj, blob_off); // Value = offset inside .rsrc
        push_i16(&mut obj, 1);        // SectionNumber = 1 (.rsrc)
        push_u16(&mut obj, 0);        // Type
        obj.push(3);                  // StorageClass = IMAGE_SYM_CLASS_STATIC
        obj.push(0);                  // NumberOfAuxSymbols
    }

    // Empty COFF string table
    push_u32(&mut obj, 4);

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let obj_path = out_dir.join("icon_res.o");
    fs::write(&obj_path, &obj).expect("failed to write icon_res.o");
    println!("cargo:rustc-link-arg={}", obj_path.display());

    // Embed Quest 3 in-memory timing hook DLL into the single UnLinked.exe binary.
    let hook_out = out_dir.join("ovr_timing_hook.dll");
    let mut hook_src: Option<PathBuf> = None;
    if let Ok(explicit) = env::var("UNLINKED_HOOK_DLL") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            hook_src = Some(p);
        } else {
            panic!("UNLINKED_HOOK_DLL points to missing file: {}", p.display());
        }
    }
    if hook_src.is_none() {
        let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
        let candidates = [
            manifest_dir.join("hook/target/x86_64-pc-windows-msvc/release/ovr_timing_hook.dll"),
            manifest_dir.join("hook/target/release/ovr_timing_hook.dll"),
        ];
        for c in candidates {
            if c.is_file() {
                hook_src = Some(c);
                break;
            }
        }
    }
    if let Some(src) = hook_src {
        fs::copy(&src, &hook_out).unwrap_or_else(|e| {
            panic!("Failed to copy {} to {}: {e}", src.display(), hook_out.display())
        });
    } else {
        let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
        let hook_manifest = manifest_dir.join("hook/Cargo.toml");
        let hook_target_dir = out_dir.join("hook-target");
        let cargo = env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
        let mut cmd = std::process::Command::new(cargo);
        cmd.args([
            "build",
            "--release",
            "--manifest-path",
            &hook_manifest.to_string_lossy(),
            "--target-dir",
            &hook_target_dir.to_string_lossy(),
        ]);
        if let Ok(target) = env::var("TARGET") {
            if target == "x86_64-pc-windows-msvc" || target == "x86_64-pc-windows-gnu" {
                cmd.args(["--target", &target]);
            }
        }
        let status = cmd
            .status()
            .expect("failed to invoke cargo build for hook/ovr_timing_hook.dll");
        assert!(status.success(), "building hook/ovr_timing_hook.dll failed");
        let built = env::var("TARGET")
            .ok()
            .map(|t| hook_target_dir.join(t).join("release/ovr_timing_hook.dll"))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| hook_target_dir.join("release/ovr_timing_hook.dll"));
        fs::copy(&built, &hook_out).unwrap_or_else(|e| {
            panic!("Failed to copy built hook DLL {} to {}: {e}", built.display(), hook_out.display())
        });
    }

    // Embed LinkPredHook.dll (in-memory controller prediction hook) into UnLinked.exe.
    let pred_out = out_dir.join("LinkPredHook.dll");
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let mut pred_src: Option<PathBuf> = None;
    if let Ok(explicit) = env::var("LINKPRED_HOOK_DLL") {
        let p = PathBuf::from(explicit);
        if p.is_file() {
            pred_src = Some(p);
        } else {
            panic!("LINKPRED_HOOK_DLL points to missing file: {}", p.display());
        }
    }
    if pred_src.is_none() {
        let candidates = [
            manifest_dir.join("linkpred/build/Release/LinkPredHook.dll"),
            manifest_dir.join("../build/Release/LinkPredHook.dll"),
            manifest_dir.join("assets/LinkPredHook.dll"),
        ];
        for c in candidates {
            if c.is_file() {
                pred_src = Some(c);
                break;
            }
        }
    }
    if let Some(src) = pred_src {
        fs::copy(&src, &pred_out).unwrap_or_else(|e| {
            panic!("Failed to copy {} to {}: {e}", src.display(), pred_out.display())
        });
    } else {
        // Fallback: automatically build LinkPredHook.dll via CMake when not prebuilt.
        let lp_src = manifest_dir.join("linkpred");
        let lp_build = out_dir.join("linkpred-build");
        let cfg_status = std::process::Command::new("cmake")
            .args([
                "-S",
                &lp_src.to_string_lossy(),
                "-B",
                &lp_build.to_string_lossy(),
                "-A",
                "x64",
            ])
            .status()
            .expect("LinkPredHook.dll not found and failed to invoke cmake; install CMake/MSVC or set LINKPRED_HOOK_DLL");
        assert!(cfg_status.success(), "cmake configure for linkpred/LinkPredHook.dll failed");

        let bld_status = std::process::Command::new("cmake")
            .args([
                "--build",
                &lp_build.to_string_lossy(),
                "--config",
                "Release",
                "--target",
                "LinkPredHook",
            ])
            .status()
            .expect("failed to invoke cmake --build for LinkPredHook.dll");
        assert!(bld_status.success(), "cmake build for linkpred/LinkPredHook.dll failed");

        let built = lp_build.join("Release/LinkPredHook.dll");
        fs::copy(&built, &pred_out).unwrap_or_else(|e| {
            panic!(
                "Failed to copy built LinkPredHook.dll {} to {}: {e}",
                built.display(),
                pred_out.display()
            )
        });
    }
}
