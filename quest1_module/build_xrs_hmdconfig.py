#!/usr/bin/env python3
"""Extend Quest 1 /system/etc/xrs-hmdconfig.capnp.bin from [72] Hz to [72, 90, 104] Hz."""

import argparse
import os
import struct
import zipfile

BASE_DIR = os.path.dirname(os.path.abspath(__file__))
ORIG_PATH = os.path.join(BASE_DIR, "xrs-hmdconfig.capnp.bin.orig")
OUT_PATH = os.path.join(BASE_DIR, "xrs-hmdconfig.capnp.bin")
# Skeleton ZIP for the Magisk module. Any module ZIP works as long as it has
# META-INF/com/google/android/updater-script and update-binary; module.prop,
# customize.sh and the config file are written by this script.
DEFAULT_TEMPLATE = os.environ.get("Q1_MAGISK_TEMPLATE") or os.path.join(BASE_DIR, "magisk_template.zip")
OUT_ZIP = os.path.join(BASE_DIR, "q1_link_104hz.zip")


def parse_capnp_timings(blob: bytes) -> tuple[float, list[tuple[int, float, float, int]]]:
    seg_cnt_minus_1, seg0_words = struct.unpack_from("<II", blob, 0)
    assert seg_cnt_minus_1 == 0, f"Unexpected segment count: {seg_cnt_minus_1 + 1}"
    assert len(blob) == 8 + seg0_words * 8, f"Size mismatch: {len(blob)} vs {8 + seg0_words * 8}"
    seg = blob[8:]

    # Root struct pointer at word 0 -> points to Root (dataWords=0, ptrWords=7 at word 1..7)
    w0_lo, w0_hi = struct.unpack_from("<II", seg, 0)
    assert (w0_lo & 3) == 0
    root_word = 1 + (w0_lo >> 2)
    root_data_words = w0_hi & 0xFFFF
    root_ptr_words = w0_hi >> 16
    assert root_ptr_words >= 1

    # Root ptr[0] at root_word -> HmdDescription struct (word 8..20: 7 data + 6 ptr words)
    d_lo, d_hi = struct.unpack_from("<II", seg, root_word * 8)
    assert (d_lo & 3) == 0
    desc_word = root_word + 1 + (d_lo >> 2)
    desc_data_words = d_hi & 0xFFFF
    desc_ptr_words = d_hi >> 16

    # displayRefreshRate f32 at offset 0x004c inside segment (0x0054 in file)
    disp_hz = struct.unpack_from("<f", seg, 0x004C)[0]

    # timings list pointer is at file offset 0x00a8 -> segment offset 0x00a0 (word 20)
    list_ptr_word = 20
    assert desc_word + desc_data_words <= list_ptr_word < desc_word + desc_data_words + desc_ptr_words
    lp_lo, lp_hi = struct.unpack_from("<II", seg, list_ptr_word * 8)
    assert (lp_lo & 3) == 1, f"Expected list pointer, got type {lp_lo & 3}"
    lp_off = lp_lo >> 2
    if lp_off & (1 << 29):
        lp_off -= 1 << 30
    elem_sz = lp_hi & 7
    word_count = lp_hi >> 3
    assert elem_sz == 7, f"Expected composite list (7), got {elem_sz}"

    tag_word = list_ptr_word + 1 + lp_off
    assert 0 <= tag_word < seg0_words
    tag_lo, tag_hi = struct.unpack_from("<II", seg, tag_word * 8)
    assert (tag_lo & 3) == 0
    elem_count = tag_lo >> 2
    e_data_w = tag_hi & 0xFFFF
    e_ptr_w = tag_hi >> 16
    stride = e_data_w + e_ptr_w
    assert word_count == elem_count * stride, f"word_count={word_count} != {elem_count}*{stride}"

    results = []
    for idx in range(elem_count):
        ew = tag_word + 1 + idx * stride
        assert ew + stride <= seg0_words
        hz = struct.unpack_from("<I", seg, ew * 8)[0]

        # ptr0 -> double[2] timing ratios
        p0_lo, p0_hi = struct.unpack_from("<II", seg, (ew + 1) * 8)
        assert (p0_lo & 3) == 0
        t_word = (ew + 1) + 1 + (p0_lo >> 2)
        assert t_word + 2 <= seg0_words
        t0, t1 = struct.unpack_from("<dd", seg, t_word * 8)

        # ptr1 -> vsync_us uint32
        p1_lo, p1_hi = struct.unpack_from("<II", seg, (ew + 2) * 8)
        assert (p1_lo & 3) == 0
        v_word = (ew + 2) + 1 + (p1_lo >> 2)
        assert v_word + 1 <= seg0_words
        vsync_us = struct.unpack_from("<I", seg, v_word * 8)[0]

        results.append((hz, t0, t1, vsync_us))
    return disp_hz, results


def build(template_zip: str | None = None) -> bytes:
    if not os.path.isfile(ORIG_PATH):
        raise SystemExit(f"Original config not found: {ORIG_PATH}")
    with open(ORIG_PATH, "rb") as f:
        orig = f.read()
    assert len(orig) == 560
    orig_hz, orig_timings = parse_capnp_timings(orig)
    print("Original xrs-hmdconfig:", orig_hz, orig_timings)
    assert orig_timings == [(72, 0.7, 0.65, 6944)]

    # Start from original 560 bytes; segment 0 currently has 69 words (file offset 8..560).
    buf = bytearray(orig)
    # Update displayRefreshRate float32 at 0x0054 -> 104.0f
    struct.pack_into("<f", buf, 0x0054, 104.0)

    # Append composite list at word 69 (file offset 0x0230):
    #   word 69: composite tag (count=3, dataWords=1, ptrWords=2)
    #   words 70..72: elem 0 (72 Hz)
    #   words 73..75: elem 1 (90 Hz)
    #   words 76..78: elem 2 (104 Hz)
    #   words 79..80: timing doubles for elem 0 (0.7, 0.65)
    #   word  81:     vsync_us for elem 0 (6944)
    #   words 82..83: timing doubles for elem 1 (0.7, 0.65)
    #   word  84:     vsync_us for elem 1 (5556)
    #   words 85..86: timing doubles for elem 2 (0.7, 0.65)
    #   word  87:     vsync_us for elem 2 (4808)
    # Total words = 88 -> file size = 8 + 88*8 = 712 bytes.
    extra = bytearray(19 * 8)

    def struct_ptr(off_words: int, data_w: int, ptr_w: int) -> bytes:
        return struct.pack("<IHH", (off_words << 2) | 0, data_w, ptr_w)

    # Word 69 (extra[0:8]): tag
    extra[0:8] = struct.pack("<IHH", (3 << 2) | 0, 1, 2)

    rates = [(72, 6944), (90, 5556), (104, 4808)]
    for i, (hz, vsync_us) in enumerate(rates):
        ew = 70 + i * 3
        sub_base = 79 + i * 3
        # Element data word
        struct.pack_into("<II", extra, (ew - 69) * 8, hz, 0)
        # ptr0 at ew+1 -> sub_base (2 data words, 0 ptrs)
        off0 = sub_base - (ew + 1) - 1
        extra[(ew + 1 - 69) * 8 : (ew + 2 - 69) * 8] = struct_ptr(off0, 2, 0)
        # ptr1 at ew+2 -> sub_base+2 (1 data word, 0 ptrs)
        off1 = (sub_base + 2) - (ew + 2) - 1
        extra[(ew + 2 - 69) * 8 : (ew + 3 - 69) * 8] = struct_ptr(off1, 1, 0)
        # Sub-structs
        struct.pack_into("<dd", extra, (sub_base - 69) * 8, 0.7, 0.65)
        struct.pack_into("<II", extra, (sub_base + 2 - 69) * 8, vsync_us, 0)

    out = bytes(buf) + bytes(extra)
    out = bytearray(out)
    assert len(out) == 712
    # Update segment 0 word count at file offset 0x0004 -> 88
    struct.pack_into("<I", out, 0x0004, 88)
    # Update timings list pointer at segment word 20 (file offset 0x00a8) -> points to word 69 (offset = 69 - 20 - 1 = 48), 9 words composite
    struct.pack_into("<II", out, 0x00A8, (48 << 2) | 1, (9 << 3) | 7)

    final_bytes = bytes(out)
    new_hz, new_timings = parse_capnp_timings(final_bytes)
    print("Extended xrs-hmdconfig:", new_hz, new_timings)
    assert new_hz == 104.0
    assert new_timings == [(72, 0.7, 0.65, 6944), (90, 0.7, 0.65, 5556), (104, 0.7, 0.65, 4808)]

    with open(OUT_PATH, "wb") as f:
        f.write(final_bytes)
    print("Wrote:", OUT_PATH, len(final_bytes), "bytes")

    # Build Magisk module zip q1_link_104hz.zip
    mod_prop = (
        "id=q1_link_104hz\n"
        "name=Quest 1 Meta Link 90Hz/104Hz HMD Config\n"
        "version=v1.0\n"
        "versionCode=1\n"
        "author=Custom\n"
        "description=Extends /system/etc/xrs-hmdconfig.capnp.bin on Quest 1 (monterey) to advertise 72, 90, and 104 Hz timings to Meta Horizon Link.\n"
    )
    customize_sh = (
        '[ "$(getprop ro.product.device)" = "monterey" ] || abort "  ! not a Quest 1 (monterey), aborting"\n'
        'ui_print "  Quest 1 Meta Link 90/104Hz HMD Config: reboot to apply."\n'
    )
    template = template_zip or DEFAULT_TEMPLATE
    if not os.path.isfile(template):
        print(f"Skipped the Magisk ZIP: template not found ({template}).")
        print("Set Q1_MAGISK_TEMPLATE or pass --template to a module ZIP that contains")
        print("META-INF/com/google/android/updater-script and update-binary.")
        print("The extended .capnp.bin was still written.")
        return final_bytes

    with zipfile.ZipFile(template, "r") as zin, zipfile.ZipFile(OUT_ZIP, "w") as zout:
        for info in zin.infolist():
            if info.filename in ("META-INF/", "META-INF/com/", "META-INF/com/google/", "META-INF/com/google/android/", "META-INF/com/google/android/updater-script", "META-INF/com/google/android/update-binary"):
                zout.writestr(info, zin.read(info.filename))
        zout.writestr("module.prop", mod_prop.encode("utf-8"))
        zout.writestr("customize.sh", customize_sh.encode("utf-8"))
        zout.writestr("system/etc/xrs-hmdconfig.capnp.bin", final_bytes)
    print("Built Magisk module:", OUT_ZIP, os.path.getsize(OUT_ZIP), "bytes")
    return final_bytes


if __name__ == "__main__":
    parser = argparse.ArgumentParser(
        description="Extend the Quest 1 xrs-hmdconfig.capnp.bin to 72/90/104 Hz and build the Magisk module."
    )
    parser.add_argument(
        "--template",
        help="Magisk module ZIP used as a skeleton (default: $Q1_MAGISK_TEMPLATE or ./magisk_template.zip)",
    )
    parsed = parser.parse_args()
    build(parsed.template)
